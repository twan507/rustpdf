//! Atomic file writer for saving PDFs safely without risking truncation or corruption of an
//! existing target file on disk-full, power loss, or mid-write I/O errors.
//!
//! Strategy:
//! 1. Write the full payload to a unique sibling temporary file in the target's parent directory
//!    and `sync_all()` it to stable storage.
//! 2. On Windows, if the target already exists, atomically swap it via `ReplaceFileW` (preserving
//!    existing NTFS permissions/ACLs and file attributes); if the target does not exist yet,
//!    publish the synced temporary file via `rename`.
//! 3. Only if creating the temporary file in the target directory is impossible (and not due to a
//!    full disk), fall back to direct writing.
//! 4. On any error after temp-file creation, delete the temporary file and leave the original
//!    target file untouched, preserving the raw Windows `(os error N)` code for `formatUserError`.

use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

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

    pub const ERROR_FILE_NOT_FOUND: i32 = 2;
    pub const ERROR_ACCESS_DENIED: i32 = 5;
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
    /// temporary file work transparently on deep paths (> 260 chars).
    pub fn prepare_win_path(path: &Path) -> io::Result<PathBuf> {
        let raw_wide_len = path.as_os_str().encode_wide().count();
        let raw_str = path.to_string_lossy();
        if raw_str.starts_with(r"\\?\") || raw_str.starts_with(r"\\.\") {
            return Ok(path.to_path_buf());
        }

        let abs = if path.is_absolute() {
            lexical_normalize(path)
        } else {
            lexical_normalize(&std::env::current_dir()?.join(path))
        };

        let abs_wide_len = abs.as_os_str().encode_wide().count();
        // Reserve ~40 chars of headroom for the sibling temporary filename.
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

/// Atomically writes `data` to `path` via a synced sibling temporary file and atomic replacement.
///
/// - Preserves existing permissions/attributes on Windows via `ReplaceFileW`.
/// - Falls back to direct write only when creating a temporary file in the target directory fails
///   (and the failure is not disk-full).
/// - Cleans up the temporary file on any error while keeping the original file intact and
///   preserving Windows `(os error N)` codes for user-facing error formatting.
pub fn atomic_write_file(path: impl AsRef<Path>, data: &[u8]) -> io::Result<()> {
    let orig_path = path.as_ref();

    #[cfg(windows)]
    let target_path = win32::prepare_win_path(orig_path)?;
    #[cfg(not(windows))]
    let target_path = orig_path.to_path_buf();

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
    let pid = std::process::id();
    let mut created: Option<(std::fs::File, PathBuf)> = None;
    let mut last_create_err: Option<io::Error> = None;

    for _ in 0..16 {
        let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp_name = format!(".rp-{pid:x}-{seq:x}.tmp");
        let candidate = parent_dir.join(&tmp_name);
        #[cfg(windows)]
        let candidate = win32::prepare_win_path(&candidate).unwrap_or(candidate);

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
            return direct_write_synced(&target_path, data);
        }
    };

    // 2. Write payload and flush to disk before replacing target.
    let write_res = tmp_file.write_all(data).and_then(|()| tmp_file.sync_all());
    drop(tmp_file);
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }

    // 3. Publish the temporary file atomically onto target_path.
    #[cfg(windows)]
    {
        let target_exists = win32::file_attributes(&target_path) != win32::INVALID_FILE_ATTRIBUTES;
        if target_exists {
            let target_wide = win32::to_wide_null(&target_path);
            let tmp_wide = win32::to_wide_null(&tmp_path);
            let ok = unsafe {
                win32::ReplaceFileW(
                    target_wide.as_ptr(),
                    tmp_wide.as_ptr(),
                    std::ptr::null(),
                    win32::REPLACEFILE_IGNORE_MERGE_ERRORS,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if ok != 0 {
                return Ok(());
            }

            let replace_err = io::Error::last_os_error();
            let raw_code = replace_err.raw_os_error();

            // Rare race: target was deleted right before ReplaceFileW -> fall back to rename.
            if raw_code == Some(win32::ERROR_FILE_NOT_FOUND) {
                match std::fs::rename(&tmp_path, &target_path) {
                    Ok(()) => return Ok(()),
                    Err(rename_err) => {
                        let _ = std::fs::remove_file(&tmp_path);
                        return Err(rename_err);
                    }
                }
            }

            let _ = std::fs::remove_file(&tmp_path);

            // ReplaceFileW sometimes wraps sharing/access errors in 1175/1176/1177.
            // Probe target with a non-truncating write open to surface the canonical Windows
            // error code (5 = Access Denied / read-only, 32 = Sharing Violation / open in another app)
            // so `formatUserError` classifies it accurately.
            if matches!(
                raw_code,
                Some(win32::ERROR_UNABLE_TO_REMOVE_REPLACED)
                    | Some(win32::ERROR_UNABLE_TO_MOVE_REPLACEMENT)
                    | Some(win32::ERROR_UNABLE_TO_MOVE_REPLACEMENT_2)
            ) {
                if let Err(probe_err) = OpenOptions::new().write(true).open(&target_path) {
                    return Err(probe_err);
                }
            }

            return Err(replace_err);
        } else {
            match std::fs::rename(&tmp_path, &target_path) {
                Ok(()) => return Ok(()),
                Err(rename_err) => {
                    let _ = std::fs::remove_file(&tmp_path);
                    return Err(rename_err);
                }
            }
        }
    }

    #[cfg(not(windows))]
    {
        if let Err(e) = std::fs::rename(&tmp_path, &target_path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(e);
        }
        Ok(())
    }
}
