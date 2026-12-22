//! Atomic file writer for saving files safely without risking truncation or loss of both the
//! original and updated versions on disk-full, power loss, antivirus locks, or unsupported
//! filesystems.
//!
//! Strategy:
//! 1. If `path` is a symbolic link, resolve it to the underlying target path so the symlink itself
//!    is preserved and updated in-place through its real target.
//! 2. Write the full payload to a unique sibling temporary file in the target's parent directory
//!    and `sync_all()` it to stable storage.
//! 3. On Windows, if the target already exists, atomically swap it via `ReplaceFileW` with a
//!    sibling `lpBackupFileName` (keeping the original copy safe during the swap and preserving
//!    NTFS ACLs/attributes), then remove the backup on success.
//! 4. On any `ReplaceFileW` error, **check whether the target still exists before touching the
//!    temporary or backup file**:
//!    - If the target disappeared (e.g. error 1176 or concurrent removal), retry renaming the
//!      temporary file into place; if that still fails, attempt to restore the backup and NEVER
//!      delete the temporary file so at least one complete copy always survives on disk.
//!    - If the target still exists, probe whether it can be opened for writing (without
//!      truncating):
//!      - If writable (e.g. opened by another process with READ|WRITE share but no DELETE share,
//!        or on FAT/SMB/OneDrive where `ReplaceFileW` is unsupported), fall back to synced direct
//!        write; only remove the temporary file after direct write + `sync_all()` succeeds (keep
//!        the temporary file if direct write fails mid-way).
//!      - If not writable (read-only `5` or locked `32`/`33`), remove the temporary file (original
//!        target is intact) and surface the canonical `(os error N)` code for `formatUserError`.
//! 5. Only if creating the temporary file in the target directory fails (and not due to disk full),
//!    fall back to direct synced writing.

use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(1);

#[cfg(windows)]
mod win32 {
    use std::ffi::c_void;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Component, Path, PathBuf};

    pub const INVALID_FILE_ATTRIBUTES: u32 = u32::MAX;
    pub const FILE_ATTRIBUTE_READONLY: u32 = 0x0000_0001;
    pub const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
    pub const REPLACEFILE_IGNORE_MERGE_ERRORS: u32 = 0x0000_0002;

    pub const ERROR_ACCESS_DENIED: i32 = 5;
    pub const ERROR_SHARING_VIOLATION: i32 = 32;
    pub const ERROR_LOCK_VIOLATION: i32 = 33;
    pub const ERROR_HANDLE_DISK_FULL: i32 = 39;
    pub const ERROR_DISK_FULL: i32 = 112;
    pub const ERROR_UNABLE_TO_REMOVE_REPLACED: i32 = 1175;
    pub const ERROR_UNABLE_TO_MOVE_REPLACEMENT: i32 = 1176;
    pub const ERROR_UNABLE_TO_MOVE_REPLACEMENT_2: i32 = 1177;

    unsafe extern "system" {
        pub fn GetFileAttributesW(lpFileName: *const u16) -> u32;
        pub fn ReplaceFileW(
            lpReplacedFileName: *const u16,
            lpReplacementFileName: *const u16,
            lpBackupFileName: *const u16,
            dwReplaceFlags: u32,
            lpExclude: *mut c_void,
            lpReserved: *mut c_void,
        ) -> i32;
    }

    pub fn to_wide_null(path: &Path) -> Vec<u16> {
        path.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    /// Lexically resolves `.` and `..` on an absolute path without requiring the target to exist.
    fn lexical_normalize(path: &Path) -> PathBuf {
        let mut out = PathBuf::new();
        for comp in path.components() {
            match comp {
                Component::CurDir => {}
                Component::ParentDir => {
                    let _ = out.pop();
                }
                other => out.push(other.as_os_str()),
            }
        }
        out
    }

    /// Converts `path` into an extended-length Win32 path (`\\?\...` or `\\?\UNC\...`) whenever it
    /// is near or exceeds `MAX_PATH` (260 UTF-16 code units), so both the target and its sibling
    /// temporary/backup files work transparently on deep paths (> 260 chars).
    pub fn prepare_win_path(path: &Path) -> io::Result<PathBuf> {
        let raw_wide_len = path.as_os_str().encode_wide().count();
        let raw_str = path.to_string_lossy();
        if raw_str.starts_with(r"\\?\") || raw_str.starts_with(r"\\.\") {
            return Ok(path.to_path_buf());
        }
        // Normalize Windows NT object-manager prefix `\??\` sometimes returned by `read_link`.
        if let Some(rest) = raw_str.strip_prefix(r"\??\") {
            return Ok(PathBuf::from(format!(r"\\?\{rest}")));
        }

        let abs = if path.is_absolute() {
            lexical_normalize(path)
        } else {
            lexical_normalize(&std::env::current_dir()?.join(path))
        };

        let abs_wide_len = abs.as_os_str().encode_wide().count();
        // Reserve ~40 chars of headroom for sibling temporary/backup filenames.
        if raw_wide_len >= 220 || abs_wide_len >= 220 {
            let abs_s = abs.to_string_lossy().replace('/', "\\");
            if let Some(unc_rest) = abs_s.strip_prefix(r"\\") {
                Ok(PathBuf::from(format!(r"\\?\UNC\{unc_rest}")))
            } else {
                Ok(PathBuf::from(format!(r"\\?\{abs_s}")))
            }
        } else {
            Ok(path.to_path_buf())
        }
    }

    /// Queries `GetFileAttributesW` on `path`.
    pub fn file_attributes(path: &Path) -> u32 {
        let wide = to_wide_null(path);
        unsafe { GetFileAttributesW(wide.as_ptr()) }
    }
}

/// Resolves `path` through any chain of file symbolic links (up to 16 hops) so writing updates
/// the underlying target file instead of replacing the symlink with a regular file.
fn resolve_symlink_target_with_ops(path: &Path, ops: &dyn ReplaceOps) -> io::Result<PathBuf> {
    #[cfg(windows)]
    let mut cur = win32::prepare_win_path(path)?;
    #[cfg(not(windows))]
    let mut cur = path.to_path_buf();

    for _ in 0..16 {
        let Some(raw_link) = ops.read_symlink_step(&cur)? else {
            return Ok(cur);
        };
        let next = if raw_link.is_absolute() {
            raw_link
        } else {
            let parent = cur.parent().unwrap_or_else(|| Path::new("."));
            parent.join(raw_link)
        };
        #[cfg(windows)]
        {
            cur = win32::prepare_win_path(&next)?;
        }
        #[cfg(not(windows))]
        {
            cur = next;
        }
    }

    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "Too many levels of symbolic links",
    ))
}

fn direct_write_synced(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)?;
    f.write_all(data)?;
    f.sync_all()?;
    Ok(())
}

/// OS operations abstracted for deterministic fault-injection testing of `ReplaceFileW` recovery.
trait ReplaceOps {
    fn read_symlink_step(&self, path: &Path) -> io::Result<Option<PathBuf>> {
        let meta = match std::fs::symlink_metadata(path) {
            Ok(m) => m,
            Err(_) => return Ok(None),
        };
        if !meta.file_type().is_symlink() {
            return Ok(None);
        }
        std::fs::read_link(path).map(Some)
    }
    fn path_exists(&self, path: &Path) -> bool;
    fn replace_file(&self, target: &Path, tmp: &Path, backup: Option<&Path>) -> io::Result<()>;
    fn rename_file(&self, from: &Path, to: &Path) -> io::Result<()>;
    fn remove_file(&self, path: &Path) -> io::Result<()>;
    fn probe_write_open(&self, path: &Path) -> io::Result<()>;
    fn direct_write_synced(&self, path: &Path, data: &[u8]) -> io::Result<()>;
    fn retry_delay(&self) -> Duration {
        Duration::from_millis(15)
    }
}

struct RealReplaceOps;

impl ReplaceOps for RealReplaceOps {
    fn path_exists(&self, path: &Path) -> bool {
        #[cfg(windows)]
        {
            win32::file_attributes(path) != win32::INVALID_FILE_ATTRIBUTES
        }
        #[cfg(not(windows))]
        {
            path.exists()
        }
    }

    fn replace_file(&self, target: &Path, tmp: &Path, backup: Option<&Path>) -> io::Result<()> {
        #[cfg(windows)]
        {
            let target_wide = win32::to_wide_null(target);
            let tmp_wide = win32::to_wide_null(tmp);
            let backup_wide = backup.map(win32::to_wide_null);
            let backup_ptr = backup_wide
                .as_ref()
                .map_or(std::ptr::null(), |v| v.as_ptr());
            let ok = unsafe {
                win32::ReplaceFileW(
                    target_wide.as_ptr(),
                    tmp_wide.as_ptr(),
                    backup_ptr,
                    win32::REPLACEFILE_IGNORE_MERGE_ERRORS,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if ok != 0 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            }
        }
        #[cfg(not(windows))]
        {
            let _ = backup;
            std::fs::rename(tmp, target)
        }
    }

    fn rename_file(&self, from: &Path, to: &Path) -> io::Result<()> {
        std::fs::rename(from, to)
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        std::fs::remove_file(path)
    }

    fn probe_write_open(&self, path: &Path) -> io::Result<()> {
        // Open for write WITHOUT truncate so a locked/read-only target is never modified.
        let _ = OpenOptions::new().write(true).open(path)?;
        Ok(())
    }

    fn direct_write_synced(&self, path: &Path, data: &[u8]) -> io::Result<()> {
        direct_write_synced(path, data)
    }
}

fn next_sibling_path(parent_dir: &Path, ext: &str) -> PathBuf {
    let pid = std::process::id();
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let candidate = parent_dir.join(format!(".rp-{pid:x}-{seq:x}.{ext}"));
    #[cfg(windows)]
    {
        win32::prepare_win_path(&candidate).unwrap_or(candidate)
    }
    #[cfg(not(windows))]
    {
        candidate
    }
}

/// Core atomic replacement flow parameterised over `ReplaceOps` so every Windows `ReplaceFileW`
/// failure mode (1175, 1176, 1177, 50, 87, 32, 5 — with target intact or missing) can be
/// unit-tested deterministically.
fn publish_temp_onto_existing(
    target_path: &Path,
    tmp_path: &Path,
    parent_dir: &Path,
    data: &[u8],
    ops: &dyn ReplaceOps,
) -> io::Result<()> {
    let backup_path = next_sibling_path(parent_dir, "bak");

    match ops.replace_file(target_path, tmp_path, Some(&backup_path)) {
        Ok(()) => {
            if ops.path_exists(&backup_path) {
                let _ = ops.remove_file(&backup_path);
            }
            return Ok(());
        }
        Err(replace_err) => {
            let raw_code = replace_err.raw_os_error();

            // CRITICAL: Check whether the target still exists BEFORE touching tmp_path or
            // backup_path. Under error 1176 (or a concurrent delete), target_path may already be
            // gone while tmp_path holds the only complete copy of the new file.
            if !ops.path_exists(target_path) {
                let mut last_rename_err = None;
                for attempt in 0..4 {
                    if attempt > 0 {
                        let d = ops.retry_delay();
                        if !d.is_zero() {
                            std::thread::sleep(d);
                        }
                    }
                    match ops.rename_file(tmp_path, target_path) {
                        Ok(()) => {
                            if ops.path_exists(&backup_path) {
                                let _ = ops.remove_file(&backup_path);
                            }
                            return Ok(());
                        }
                        Err(e) => {
                            last_rename_err = Some(e);
                        }
                    }
                }

                // Renaming tmp -> target failed repeatedly: try restoring backup -> target so the
                // old file comes back if possible, and NEVER delete tmp_path so the new data is
                // never lost.
                if ops.path_exists(&backup_path) {
                    let _ = ops.rename_file(&backup_path, target_path);
                }
                return Err(last_rename_err.unwrap_or(replace_err));
            }

            // Target still exists on disk. Probe whether it is actually writable (without
            // truncating it!). This cleanly distinguishes:
            //   - writable target where ReplaceFileW failed due to missing FILE_SHARE_DELETE
            //     (e.g. another app opened with READ|WRITE share) or unsupported FS (FAT/SMB/
            //     OneDrive returning 50/87/1175/32/5) -> fall back to synced direct write;
            //   - genuinely read-only (5) or exclusively/read-only locked (32/33) target ->
            //     preserve target untouched, remove tmp/backup, and surface the canonical error.
            match ops.probe_write_open(target_path) {
                Ok(()) => {
                    match ops.direct_write_synced(target_path, data) {
                        Ok(()) => {
                            let _ = ops.remove_file(tmp_path);
                            if ops.path_exists(&backup_path) {
                                let _ = ops.remove_file(&backup_path);
                            }
                            Ok(())
                        }
                        Err(write_err) => {
                            // Direct write failed mid-way (target may be partially truncated).
                            // Keep tmp_path (and backup_path if any) intact on disk so the user
                            // still has a complete copy!
                            Err(write_err)
                        }
                    }
                }
                Err(probe_err) => {
                    // Target was not touched and remains intact; clean up temp/backup files.
                    let _ = ops.remove_file(tmp_path);
                    if ops.path_exists(&backup_path) {
                        let _ = ops.remove_file(&backup_path);
                    }
                    #[cfg(windows)]
                    {
                        let probe_code = probe_err.raw_os_error();
                        let is_wrapper = matches!(
                            raw_code,
                            Some(win32::ERROR_UNABLE_TO_REMOVE_REPLACED)
                                | Some(win32::ERROR_UNABLE_TO_MOVE_REPLACEMENT)
                                | Some(win32::ERROR_UNABLE_TO_MOVE_REPLACEMENT_2)
                        );
                        let is_canonical_probe = matches!(
                            probe_code,
                            Some(win32::ERROR_ACCESS_DENIED)
                                | Some(win32::ERROR_SHARING_VIOLATION)
                                | Some(win32::ERROR_LOCK_VIOLATION)
                        );
                        if is_wrapper || is_canonical_probe {
                            return Err(probe_err);
                        }
                    }
                    #[cfg(not(windows))]
                    let _ = (raw_code, probe_err);
                    Err(replace_err)
                }
            }
        }
    }
}

fn atomic_write_file_with_ops(
    orig_path: &Path,
    data: &[u8],
    ops: &dyn ReplaceOps,
) -> io::Result<()> {
    let target_path = resolve_symlink_target_with_ops(orig_path, ops)?;

    #[cfg(windows)]
    {
        let attrs = win32::file_attributes(&target_path);
        if attrs != win32::INVALID_FILE_ATTRIBUTES {
            if (attrs & win32::FILE_ATTRIBUTE_DIRECTORY) != 0 {
                return Err(io::Error::from_raw_os_error(win32::ERROR_ACCESS_DENIED));
            }
            if (attrs & win32::FILE_ATTRIBUTE_READONLY) != 0 {
                return Err(io::Error::from_raw_os_error(win32::ERROR_ACCESS_DENIED));
            }
        }
    }

    let parent_dir: PathBuf = match target_path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };

    // 1. Create a unique sibling temporary file in the same directory.
    let mut created: Option<(std::fs::File, PathBuf)> = None;
    let mut last_create_err: Option<io::Error> = None;

    for _ in 0..16 {
        let candidate = next_sibling_path(&parent_dir, "tmp");
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => {
                created = Some((file, candidate));
                break;
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                last_create_err = Some(e);
                continue;
            }
            Err(e) => {
                last_create_err = Some(e);
                break;
            }
        }
    }

    let (mut tmp_file, tmp_path) = match created {
        Some(pair) => pair,
        None => {
            let err = last_create_err
                .unwrap_or_else(|| io::Error::other("Failed to create temporary file"));
            #[cfg(windows)]
            if matches!(
                err.raw_os_error(),
                Some(win32::ERROR_DISK_FULL) | Some(win32::ERROR_HANDLE_DISK_FULL)
            ) {
                return Err(err);
            }
            // Directory does not allow creating a temporary file: fall back to direct write as
            // before so an existing writable file in a restricted directory can still be saved,
            // while any OS error (missing dir, permission denied, locked) surfaces verbatim.
            return ops.direct_write_synced(&target_path, data);
        }
    };

    // 2. Write payload and flush to disk before touching target.
    let write_res = tmp_file.write_all(data).and_then(|()| tmp_file.sync_all());
    drop(tmp_file);
    if let Err(e) = write_res {
        let _ = ops.remove_file(&tmp_path);
        return Err(e);
    }

    // 3. Publish the temporary file atomically onto target_path.
    #[cfg(windows)]
    {
        if ops.path_exists(&target_path) {
            publish_temp_onto_existing(&target_path, &tmp_path, &parent_dir, data, ops)
        } else {
            match ops.rename_file(&tmp_path, &target_path) {
                Ok(()) => Ok(()),
                Err(rename_err) => {
                    // Only remove tmp_path if target still does not need it (target didn't exist
                    // before us, or rename failed cleanly without removing any prior file).
                    let _ = ops.remove_file(&tmp_path);
                    Err(rename_err)
                }
            }
        }
    }

    #[cfg(not(windows))]
    {
        if let Err(e) = ops.rename_file(&tmp_path, &target_path) {
            let _ = ops.remove_file(&tmp_path);
            return Err(e);
        }
        Ok(())
    }
}

/// Creates directory `dir` (and any missing parents), normalizing extended-length Windows paths
/// (`\\?\...`) when near or above `MAX_PATH`.
pub(crate) fn ensure_dir_exists(dir: &Path) -> io::Result<()> {
    if dir.as_os_str().is_empty() {
        return Ok(());
    }
    #[cfg(windows)]
    let target = win32::prepare_win_path(dir)?;
    #[cfg(not(windows))]
    let target = dir.to_path_buf();
    std::fs::create_dir_all(&target)
}

/// Atomically writes `data` to `path` via a synced sibling temporary file and atomic replacement.
pub fn atomic_write_file(path: impl AsRef<Path>, data: &[u8]) -> io::Result<()> {
    atomic_write_file_with_ops(path.as_ref(), data, &RealReplaceOps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[derive(Clone, Copy)]
    enum ReplaceOutcome {
        /// Target stays intact on disk; ReplaceFileW returns `code`.
        FailTargetIntact(i32),
        /// Target is removed (simulating 1176 without backup); ReplaceFileW returns `code`.
        FailTargetGoneNoBackup(i32),
        /// Target is moved to backup (simulating 1176/1177 with backup); ReplaceFileW returns `code`.
        FailTargetMovedToBackup(i32),
    }

    struct FaultReplaceOps {
        replace_outcome: ReplaceOutcome,
        rename_fail_count: Cell<usize>,
        probe_err: Option<i32>,
        direct_write_fail_code: Option<i32>,
    }

    impl ReplaceOps for FaultReplaceOps {
        fn path_exists(&self, path: &Path) -> bool {
            RealReplaceOps.path_exists(path)
        }

        fn replace_file(
            &self,
            target: &Path,
            _tmp: &Path,
            backup: Option<&Path>,
        ) -> io::Result<()> {
            match self.replace_outcome {
                ReplaceOutcome::FailTargetIntact(code) => Err(io::Error::from_raw_os_error(code)),
                ReplaceOutcome::FailTargetGoneNoBackup(code) => {
                    let _ = std::fs::remove_file(target);
                    Err(io::Error::from_raw_os_error(code))
                }
                ReplaceOutcome::FailTargetMovedToBackup(code) => {
                    if let Some(bak) = backup {
                        let _ = std::fs::rename(target, bak);
                    } else {
                        let _ = std::fs::remove_file(target);
                    }
                    Err(io::Error::from_raw_os_error(code))
                }
            }
        }

        fn rename_file(&self, from: &Path, to: &Path) -> io::Result<()> {
            let rem = self.rename_fail_count.get();
            if rem > 0 {
                self.rename_fail_count.set(rem - 1);
                return Err(io::Error::from_raw_os_error(5));
            }
            RealReplaceOps.rename_file(from, to)
        }

        fn remove_file(&self, path: &Path) -> io::Result<()> {
            RealReplaceOps.remove_file(path)
        }

        fn probe_write_open(&self, path: &Path) -> io::Result<()> {
            if let Some(code) = self.probe_err {
                return Err(io::Error::from_raw_os_error(code));
            }
            RealReplaceOps.probe_write_open(path)
        }

        fn direct_write_synced(&self, path: &Path, data: &[u8]) -> io::Result<()> {
            if let Some(code) = self.direct_write_fail_code {
                // Simulate truncating target mid-write before failing (e.g. disk full)
                let _ = std::fs::write(path, &data[..data.len().min(4)]);
                return Err(io::Error::from_raw_os_error(code));
            }
            RealReplaceOps.direct_write_synced(path, data)
        }

        fn retry_delay(&self) -> Duration {
            Duration::ZERO
        }
    }

    /// Reads every file in `dir` and verifies that at least one file holds the exact `expected_a`
    /// or `expected_b` full payload (proving neither old nor new copy was ever jointly lost).
    fn collect_dir_files(dir: &Path) -> Vec<(String, Vec<u8>)> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            if entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
                let name = entry.file_name().to_string_lossy().to_string();
                let bytes = std::fs::read(entry.path()).unwrap_or_default();
                out.push((name, bytes));
            }
        }
        out
    }

    #[test]
    fn test_l3_1_fault_matrix_never_loses_both_old_and_new() {
        let codes = [1175i32, 1176, 1177, 50, 87, 32, 5];
        let old_data = b"OLD_COMPLETE_PDF_BYTES_11111111111111111111".to_vec();
        let new_data = b"NEW_COMPLETE_PDF_BYTES_2222222222222222222222222222".to_vec();
        let pid = std::process::id();
        let root = std::env::temp_dir().join(format!("rustpdf_l3_1_faults_{pid}"));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        for &code in &codes {
            // Case A: Target GONE (no backup), rename succeeds on retry -> Ok, target == new_data, 0 leftovers
            {
                let d = root.join(format!("c{code}_gone_rename_ok"));
                std::fs::create_dir_all(&d).unwrap();
                let target = d.join("doc.pdf");
                std::fs::write(&target, &old_data).unwrap();
                let ops = FaultReplaceOps {
                    replace_outcome: ReplaceOutcome::FailTargetGoneNoBackup(code),
                    rename_fail_count: Cell::new(2), // fail twice, succeed on 3rd attempt
                    probe_err: None,
                    direct_write_fail_code: None,
                };
                atomic_write_file_with_ops(&target, &new_data, &ops)
                    .unwrap_or_else(|e| panic!("code {code} gone+rename_ok failed: {e}"));
                let files = collect_dir_files(&d);
                assert_eq!(files.len(), 1, "code {code} gone+rename_ok leaked files: {files:?}");
                assert_eq!(files[0].1, new_data);
            }

            // Case B: Target GONE (no backup), rename ALWAYS fails -> Err, tmp MUST survive with new_data!
            {
                let d = root.join(format!("c{code}_gone_rename_fail"));
                std::fs::create_dir_all(&d).unwrap();
                let target = d.join("doc.pdf");
                std::fs::write(&target, &old_data).unwrap();
                let ops = FaultReplaceOps {
                    replace_outcome: ReplaceOutcome::FailTargetGoneNoBackup(code),
                    rename_fail_count: Cell::new(100),
                    probe_err: None,
                    direct_write_fail_code: None,
                };
                let res = atomic_write_file_with_ops(&target, &new_data, &ops);
                assert!(res.is_err(), "code {code} gone+rename_fail must return Err");
                let files = collect_dir_files(&d);
                assert!(
                    files.iter().any(|(_, b)| *b == new_data),
                    "code {code} gone+rename_fail LOST ALL DATA! Remaining files: {files:?}"
                );
            }

            // Case C: Target MOVED to backup, rename of tmp fails -> backup restores old_data OR stays, AND tmp keeps new_data!
            {
                let d = root.join(format!("c{code}_moved_bak_rename_fail"));
                std::fs::create_dir_all(&d).unwrap();
                let target = d.join("doc.pdf");
                std::fs::write(&target, &old_data).unwrap();
                let ops = FaultReplaceOps {
                    replace_outcome: ReplaceOutcome::FailTargetMovedToBackup(code),
                    rename_fail_count: Cell::new(4), // 4 tmp rename attempts fail, 5th (backup restore) succeeds!
                    probe_err: None,
                    direct_write_fail_code: None,
                };
                let res = atomic_write_file_with_ops(&target, &new_data, &ops);
                assert!(res.is_err(), "code {code} moved_bak+rename_fail must return Err");
                assert_eq!(
                    std::fs::read(&target).unwrap(),
                    old_data,
                    "code {code}: backup was not restored to target"
                );
                let files = collect_dir_files(&d);
                assert!(
                    files.iter().any(|(_, b)| *b == new_data),
                    "code {code}: tmp with new_data was deleted prematurely!"
                );
            }

            // Case D: Target INTACT, writable (FAT/SMB/OneDrive/share_rw) -> direct write fallback succeeds!
            {
                let d = root.join(format!("c{code}_intact_writable_ok"));
                std::fs::create_dir_all(&d).unwrap();
                let target = d.join("doc.pdf");
                std::fs::write(&target, &old_data).unwrap();
                let ops = FaultReplaceOps {
                    replace_outcome: ReplaceOutcome::FailTargetIntact(code),
                    rename_fail_count: Cell::new(0),
                    probe_err: None,
                    direct_write_fail_code: None,
                };
                atomic_write_file_with_ops(&target, &new_data, &ops)
                    .unwrap_or_else(|e| panic!("code {code} intact+writable fallback failed: {e}"));
                let files = collect_dir_files(&d);
                assert_eq!(files.len(), 1, "code {code} intact+writable leaked files");
                assert_eq!(files[0].1, new_data);
            }

            // Case E: Target INTACT, writable, direct write FAILS mid-write (disk full 112) -> tmp MUST survive with new_data!
            {
                let d = root.join(format!("c{code}_intact_direct_fail"));
                std::fs::create_dir_all(&d).unwrap();
                let target = d.join("doc.pdf");
                std::fs::write(&target, &old_data).unwrap();
                let ops = FaultReplaceOps {
                    replace_outcome: ReplaceOutcome::FailTargetIntact(code),
                    rename_fail_count: Cell::new(0),
                    probe_err: None,
                    direct_write_fail_code: Some(112),
                };
                let err = atomic_write_file_with_ops(&target, &new_data, &ops)
                    .expect_err("mid-write disk full must return Err");
                assert_eq!(err.raw_os_error(), Some(112));
                let files = collect_dir_files(&d);
                assert!(
                    files.iter().any(|(_, b)| *b == new_data),
                    "code {code}: tmp was deleted after mid-write direct failure! files={files:?}"
                );
            }

            // Case F: Target INTACT, NOT writable (probe returns 32 or 5) -> Err with canonical code, target == old_data, 0 leftovers!
            for probe_code in [5i32, 32] {
                let d = root.join(format!("c{code}_intact_locked_{probe_code}"));
                std::fs::create_dir_all(&d).unwrap();
                let target = d.join("doc.pdf");
                std::fs::write(&target, &old_data).unwrap();
                let ops = FaultReplaceOps {
                    replace_outcome: ReplaceOutcome::FailTargetIntact(code),
                    rename_fail_count: Cell::new(0),
                    probe_err: Some(probe_code),
                    direct_write_fail_code: None,
                };
                let err = atomic_write_file_with_ops(&target, &new_data, &ops)
                    .expect_err("non-writable target must return Err");
                assert!(
                    err.to_string().contains(&format!("(os error {probe_code})")),
                    "code {code} + probe {probe_code}: expected (os error {probe_code}), got {err}"
                );
                let files = collect_dir_files(&d);
                assert_eq!(files.len(), 1, "code {code} + probe {probe_code} leaked files");
                assert_eq!(files[0].1, old_data);
            }
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_l3_1_symlink_resolution_writes_real_target_and_detects_cycles() {
        use std::collections::HashMap;

        struct SymlinkMockOps {
            links: HashMap<PathBuf, PathBuf>,
        }
        impl ReplaceOps for SymlinkMockOps {
            fn read_symlink_step(&self, path: &Path) -> io::Result<Option<PathBuf>> {
                Ok(self.links.get(path).cloned())
            }
            fn path_exists(&self, path: &Path) -> bool {
                RealReplaceOps.path_exists(path)
            }
            fn replace_file(
                &self,
                target: &Path,
                tmp: &Path,
                backup: Option<&Path>,
            ) -> io::Result<()> {
                RealReplaceOps.replace_file(target, tmp, backup)
            }
            fn rename_file(&self, from: &Path, to: &Path) -> io::Result<()> {
                RealReplaceOps.rename_file(from, to)
            }
            fn remove_file(&self, path: &Path) -> io::Result<()> {
                RealReplaceOps.remove_file(path)
            }
            fn probe_write_open(&self, path: &Path) -> io::Result<()> {
                RealReplaceOps.probe_write_open(path)
            }
            fn direct_write_synced(&self, path: &Path, data: &[u8]) -> io::Result<()> {
                RealReplaceOps.direct_write_synced(path, data)
            }
        }

        let pid = std::process::id();
        let root = std::env::temp_dir().join(format!("rustpdf_l3_1_symlink_mock_{pid}"));
        let _ = std::fs::remove_dir_all(&root);
        let real_dir = root.join("real");
        let link_dir = root.join("links");
        std::fs::create_dir_all(&real_dir).unwrap();
        std::fs::create_dir_all(&link_dir).unwrap();

        let real_file = real_dir.join("target.pdf");
        let link1 = link_dir.join("link1.pdf");
        let link2 = link_dir.join("link2.pdf");
        std::fs::write(&real_file, b"OLD_REAL_TARGET").unwrap();
        // Put a sentinel at link1 so we can verify atomic_write_file NEVER overwrites link1 itself!
        std::fs::write(&link1, b"SYMLINK_PLACEHOLDER").unwrap();

        // Chained symlinks: link1 -> link2 (relative) -> real_file (absolute)
        let mut links = HashMap::new();
        links.insert(link1.clone(), PathBuf::from("link2.pdf"));
        links.insert(link2.clone(), real_file.clone());
        let ops = SymlinkMockOps { links };

        atomic_write_file_with_ops(&link1, b"NEW_REAL_TARGET", &ops)
            .expect("atomic write via chained symlink must update real target");
        assert_eq!(std::fs::read(&real_file).unwrap(), b"NEW_REAL_TARGET");
        assert_eq!(
            std::fs::read(&link1).unwrap(),
            b"SYMLINK_PLACEHOLDER",
            "symlink entry itself must not be replaced by a regular file"
        );
        assert_eq!(std::fs::read_dir(&real_dir).unwrap().count(), 1);
        assert_eq!(std::fs::read_dir(&link_dir).unwrap().count(), 1);

        // Symlink cycle must fail cleanly without infinite loop
        let cyc_a = link_dir.join("cyc_a.pdf");
        let cyc_b = link_dir.join("cyc_b.pdf");
        let mut cyc_links = HashMap::new();
        cyc_links.insert(cyc_a.clone(), cyc_b.clone());
        cyc_links.insert(cyc_b.clone(), cyc_a.clone());
        let cyc_ops = SymlinkMockOps { links: cyc_links };
        let err = atomic_write_file_with_ops(&cyc_a, b"DATA", &cyc_ops)
            .expect_err("symlink cycle must return Err");
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);

        let _ = std::fs::remove_dir_all(&root);
    }
}
