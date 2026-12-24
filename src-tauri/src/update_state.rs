//! Machine-wide update state, marker files, and directory trust checks shared between
//! the SYSTEM update task and user sessions.

use crate::updater::Release;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[allow(dead_code)] // Used by the app UI commands in package 2.
pub const SERVICE_TASK: &str = "RustPDF Update";
pub const REMINDER_TASK: &str = "RustPDF Update Reminder";

const MAX_STATE_BYTES: u64 = 1024 * 1024;
const WAITING_FILE: &str = "waiting.json";
pub const AUTO_WINDOW_SECS: i64 = 24 * 60 * 60;

#[derive(Debug, Clone)]
pub struct MachineDirs {
    root: PathBuf,
}

impl MachineDirs {
    pub fn system() -> Option<Self> {
        let base = std::env::var_os("ProgramData").filter(|v| !v.is_empty())?;
        Some(Self {
            root: PathBuf::from(base).join("RustPDF"),
        })
    }

    #[allow(dead_code)] // Used by tests and future callers with custom roots.
    pub fn at(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn updates(&self) -> PathBuf {
        self.root.join("updates")
    }

    pub fn requests(&self) -> PathBuf {
        self.root.join("requests")
    }

    pub fn state_file(&self) -> PathBuf {
        self.root.join("update.json")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waiting {
    pub since: i64,
    pub from: String,
}

/// Observes that an update is waiting while `current` is running.
/// Keeps the existing timestamp when `from == current` and `since <= now`, otherwise resets.
pub fn observe_waiting(existing: Option<&Waiting>, current: &str, now: i64) -> Waiting {
    if let Some(w) = existing {
        if w.from == current && w.since <= now {
            return w.clone();
        }
    }
    Waiting {
        since: now,
        from: current.to_string(),
    }
}

/// Returns the waiting start timestamp if it was recorded for `current`.
pub fn waiting_since(waiting: Option<&Waiting>, current: &str) -> Option<i64> {
    waiting.filter(|w| w.from == current).map(|w| w.since)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineState {
    pub last_check: Option<i64>,
    pub last_ok: Option<i64>,
    pub ready: Option<Release>,
    pub installed: Option<InstallOutcome>,
    #[serde(default)]
    pub waiting: Option<Waiting>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallOutcome {
    pub at: i64,
    pub version: String,
    pub ok: bool,
    #[serde(default)]
    pub auto: bool,
}

/// True when `version` failed to install within the last 24 hours.
/// A future failure timestamp (clock moved backwards) does not block retries.
pub fn is_retry_blocked(installed: Option<&InstallOutcome>, version: &str, now: i64) -> bool {
    let Some(outcome) = installed else {
        return false;
    };
    !outcome.ok
        && outcome.version == version
        && outcome.at <= now
        && now.saturating_sub(outcome.at) < AUTO_WINDOW_SECS
}

/// True when the download site confirmed the release within the last 24 hours.
/// A future timestamp (clock moved backwards) counts as not confirmed.
pub fn is_confirmed_recently(last_ok: Option<i64>, now: i64) -> bool {
    let Some(ok_at) = last_ok else {
        return false;
    };
    ok_at <= now && now.saturating_sub(ok_at) <= AUTO_WINDOW_SECS
}

pub(crate) fn is_plain_file(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        let attrs = meta.file_attributes();
        meta.file_type().is_file()
            && (attrs & FILE_ATTRIBUTE_DIRECTORY) == 0
            && (attrs & FILE_ATTRIBUTE_REPARSE_POINT) == 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_file()
    }
}

fn is_real_dir(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        let attrs = meta.file_attributes();
        meta.file_type().is_dir()
            && (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0
            && (attrs & FILE_ATTRIBUTE_REPARSE_POINT) == 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_dir()
    }
}

#[cfg(windows)]
fn strip_trailing_seps(path: &Path) -> PathBuf {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    while wide.len() > 1
        && matches!(wide.last(), Some(&0x005C) | Some(&0x002F))
        && wide[wide.len() - 2] != b':' as u16
    {
        wide.pop();
    }
    PathBuf::from(std::ffi::OsString::from_wide(&wide))
}

pub fn read_state(dirs: &MachineDirs) -> MachineState {
    let path = dirs.state_file();
    let Ok(meta) = fs::symlink_metadata(&path) else {
        return MachineState::default();
    };
    if !is_plain_file(&meta) || meta.len() > MAX_STATE_BYTES {
        return MachineState::default();
    }
    let Ok(raw) = fs::read(&path) else {
        return MachineState::default();
    };
    serde_json::from_slice(&raw).unwrap_or_default()
}

pub fn write_state(dirs: &MachineDirs, s: &MachineState) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(s)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let tmp = dirs.root().join(format!(
        "update.json.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));

    let write_res = (|| -> io::Result<()> {
        let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }

    let dest = dirs.state_file();
    let mut last_err = None;
    for attempt in 0..5 {
        match fs::rename(&tmp, &dest) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = Some(e);
                if attempt < 4 {
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        }
    }
    let _ = fs::remove_file(&tmp);
    Err(last_err.unwrap_or_else(|| io::Error::other("rename failed")))
}

pub fn read_waiting_file(dir: &Path) -> Option<Waiting> {
    let path = dir.join(WAITING_FILE);
    let meta = fs::symlink_metadata(&path).ok()?;
    if !is_plain_file(&meta) || meta.len() > MAX_STATE_BYTES {
        return None;
    }
    let raw = fs::read(&path).ok()?;
    serde_json::from_slice(&raw).ok()
}

pub fn write_waiting_file(dir: &Path, waiting: &Waiting) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let bytes = serde_json::to_vec(waiting)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let dest = dir.join(WAITING_FILE);
    let tmp = dir.join(format!(
        "{WAITING_FILE}.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let write_res = (|| -> io::Result<()> {
        let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    if fs::rename(&tmp, &dest).is_ok() {
        return Ok(());
    }
    let _ = fs::remove_file(&tmp);
    fs::write(&dest, &bytes)
}

pub fn clear_waiting_file(dir: &Path) {
    let path = dir.join(WAITING_FILE);
    if fs::symlink_metadata(&path).is_ok_and(|meta| is_plain_file(&meta)) {
        let _ = fs::remove_file(&path);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Marker {
    Check,
    Install,
    InstallAuto,
    AutoOff,
}

impl Marker {
    pub(crate) fn file_name(self) -> &'static str {
        match self {
            Marker::Check => "check",
            Marker::Install => "install",
            Marker::InstallAuto => "install-auto",
            Marker::AutoOff => "auto-off",
        }
    }
}

fn marker_path(dirs: &MachineDirs, m: Marker) -> PathBuf {
    dirs.requests().join(m.file_name())
}

pub fn has_marker(dirs: &MachineDirs, m: Marker) -> bool {
    fs::symlink_metadata(marker_path(dirs, m)).is_ok_and(|meta| is_plain_file(&meta))
}

#[allow(dead_code)] // Used by app commands in package 2.
pub fn put_marker(dirs: &MachineDirs, m: Marker) -> io::Result<()> {
    let path = marker_path(dirs, m);
    match OpenOptions::new().write(true).create_new(true).open(&path) {
        Ok(_file) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            if fs::symlink_metadata(&path).is_ok_and(|meta| is_plain_file(&meta)) {
                Ok(())
            } else {
                Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "marker path is not a regular file",
                ))
            }
        }
        Err(e) => Err(e),
    }
}

pub fn clear_marker(dirs: &MachineDirs, m: Marker) {
    let path = marker_path(dirs, m);
    if fs::symlink_metadata(&path).is_ok_and(|meta| is_plain_file(&meta)) {
        let _ = fs::remove_file(&path);
    }
}

/// Real directory (not a junction/symlink/reparse point) owned by SYSTEM or Administrators.
#[cfg(windows)]
pub fn is_trusted_dir(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{ERROR_SUCCESS, HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
    use windows::Win32::Security::{
        IsWellKnownSid, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
        WinBuiltinAdministratorsSid, WinLocalSystemSid,
    };

    let clean = strip_trailing_seps(path);
    if !is_real_dir(&clean) {
        return false;
    }

    let wide: Vec<u16> = clean
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut owner_sid = PSID::default();
    let mut sd = PSECURITY_DESCRIPTOR::default();

    // SAFETY: `wide` is NUL-terminated for the duration of the call; `sd` is freed below with
    // `LocalFree` when `GetNamedSecurityInfoW` succeeds.
    let trusted_owner = unsafe {
        let err = GetNamedSecurityInfoW(
            PCWSTR(wide.as_ptr()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut owner_sid),
            None,
            None,
            None,
            &mut sd,
        );
        if err != ERROR_SUCCESS {
            return false;
        }
        let ok = !owner_sid.0.is_null()
            && (IsWellKnownSid(owner_sid, WinLocalSystemSid).as_bool()
                || IsWellKnownSid(owner_sid, WinBuiltinAdministratorsSid).as_bool());
        if !sd.0.is_null() {
            let _ = LocalFree(Some(HLOCAL(sd.0)));
        }
        ok
    };

    // Re-check after reading the owner to narrow any rename/reparse race window.
    trusted_owner && is_real_dir(&clean)
}

#[cfg(not(windows))]
#[allow(dead_code)]
pub fn is_trusted_dir(_path: &Path) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::Command;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("rustpdf-ustate-{name}-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct JunctionGuard(PathBuf);

    impl Drop for JunctionGuard {
        fn drop(&mut self) {
            // `remove_dir` removes the junction itself without touching its target.
            let _ = fs::remove_dir(&self.0);
        }
    }

    #[test]
    fn state_roundtrip_and_broken_file_is_default() {
        let tmp = TempDir::new("roundtrip");
        let dirs = MachineDirs::at(tmp.path().to_path_buf());

        // Missing file returns default.
        assert_eq!(read_state(&dirs), MachineState::default());

        let state = MachineState {
            last_check: Some(1_700_000_100),
            last_ok: Some(1_700_000_050),
            ready: Some(Release {
                version: "1.0.1".into(),
                file: "RustPDF_1.0.1_x64-setup.exe".into(),
                sha256: "a".repeat(64),
                size: 12345,
                urgent_before: None,
            }),
            installed: Some(InstallOutcome {
                at: 1_700_000_000,
                version: "1.0.0".into(),
                ok: true,
                auto: false,
            }),
            waiting: Some(Waiting {
                since: 1_700_000_050,
                from: "1.0.0".into(),
            }),
        };
        write_state(&dirs, &state).unwrap();
        assert_eq!(read_state(&dirs), state);

        // Overwrite works cleanly and leaves no temp files behind.
        let updated = MachineState {
            last_check: Some(1_700_000_200),
            ..state
        };
        write_state(&dirs, &updated).unwrap();
        assert_eq!(read_state(&dirs), updated);
        let names: Vec<String> = fs::read_dir(dirs.root())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["update.json"]);

        // Broken JSON returns default.
        fs::write(dirs.state_file(), br#"{"last"#).unwrap();
        assert_eq!(read_state(&dirs), MachineState::default());
    }

    #[test]
    fn markers_are_files_only() {
        let tmp = TempDir::new("markers");
        let dirs = MachineDirs::at(tmp.path().to_path_buf());
        fs::create_dir_all(dirs.requests()).unwrap();

        for (marker, name) in [
            (Marker::Check, "check"),
            (Marker::Install, "install"),
            (Marker::InstallAuto, "install-auto"),
            (Marker::AutoOff, "auto-off"),
        ] {
            assert!(!has_marker(&dirs, marker));
            put_marker(&dirs, marker).unwrap();
            let path = dirs.requests().join(name);
            let meta = fs::symlink_metadata(&path).unwrap();
            assert!(meta.is_file());
            assert_eq!(meta.len(), 0);
            assert!(has_marker(&dirs, marker));

            // Putting an already-present marker succeeds idempotently.
            put_marker(&dirs, marker).unwrap();
            assert!(has_marker(&dirs, marker));

            clear_marker(&dirs, marker);
            assert!(!has_marker(&dirs, marker));
            assert!(!path.exists());
        }

        // A directory named "install" is not treated as a marker.
        let dir_marker = dirs.requests().join("install");
        fs::create_dir(&dir_marker).unwrap();
        assert!(!has_marker(&dirs, Marker::Install));
        assert!(put_marker(&dirs, Marker::Install).is_err());
        clear_marker(&dirs, Marker::Install);
        assert!(dir_marker.is_dir());
    }

    #[cfg(windows)]
    #[test]
    fn junction_is_not_trusted() {
        let tmp = TempDir::new("junction");
        let target = tmp.path().join("target");
        fs::create_dir(&target).unwrap();

        let link = tmp.path().join("link");
        let out = Command::new("cmd")
            .args([
                "/c",
                "mklink",
                "/J",
                &link.to_string_lossy(),
                &target.to_string_lossy(),
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "mklink /J failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let _guard = JunctionGuard(link.clone());

        assert!(!is_trusted_dir(&link));
        assert!(!is_trusted_dir(Path::new(&format!("{}\\", link.display()))));

        // Even a junction pointing at %ProgramData% (owned by SYSTEM) must be rejected.
        let prog_data = std::env::var_os("ProgramData").expect("ProgramData env var");
        let link_pd = tmp.path().join("link_pd");
        let out_pd = Command::new("cmd")
            .args([
                "/c",
                "mklink",
                "/J",
                &link_pd.to_string_lossy(),
                &PathBuf::from(prog_data).to_string_lossy(),
            ])
            .output()
            .unwrap();
        assert!(
            out_pd.status.success(),
            "mklink /J to ProgramData failed: {}",
            String::from_utf8_lossy(&out_pd.stderr)
        );
        let _guard_pd = JunctionGuard(link_pd.clone());

        assert!(!is_trusted_dir(&link_pd));
        assert!(!is_trusted_dir(Path::new(&format!("{}\\", link_pd.display()))));
    }

    #[cfg(windows)]
    #[test]
    fn windows_program_data_is_trusted_but_missing_dir_is_not() {
        let prog_data = PathBuf::from(std::env::var_os("ProgramData").expect("ProgramData"));
        assert!(is_trusted_dir(&prog_data));
        assert_eq!(
            MachineDirs::system().unwrap().root(),
            prog_data.join("RustPDF").as_path()
        );

        let missing = std::env::temp_dir()
            .join(format!("rustpdf-missing-{}", uuid::Uuid::new_v4()));
        assert!(!is_trusted_dir(&missing));

        let tmp = TempDir::new("file-not-dir");
        let file = tmp.path().join("plain.txt");
        fs::write(&file, b"x").unwrap();
        assert!(!is_trusted_dir(&file));
    }

    #[test]
    fn reads_legacy_103_update_json() {
        let tmp = TempDir::new("legacy-103");
        let dirs = MachineDirs::at(tmp.path().to_path_buf());
        let h = "b".repeat(64);
        let raw = format!(
            r#"{{
                "last_check": 1700000100,
                "last_ok": 1700000050,
                "ready": {{
                    "version": "1.0.4",
                    "file": "RustPDF_1.0.4_x64-setup.exe",
                    "sha256": "{h}",
                    "size": 999
                }},
                "installed": {{
                    "at": 1700000000,
                    "version": "1.0.3",
                    "ok": true
                }}
            }}"#
        );
        fs::write(dirs.state_file(), raw).unwrap();

        let state = read_state(&dirs);
        assert_eq!(state.last_check, Some(1_700_000_100));
        assert_eq!(state.last_ok, Some(1_700_000_050));
        assert_eq!(state.waiting, None);
        let ready = state.ready.expect("ready release");
        assert_eq!(ready.version, "1.0.4");
        assert_eq!(ready.urgent_before, None);
        let inst = state.installed.expect("installed outcome");
        assert!(inst.ok);
        assert!(!inst.auto);
        assert_eq!(inst.version, "1.0.3");
    }

    #[test]
    fn waiting_observe_and_read_rules() {
        let first = observe_waiting(None, "1.0.3", 1_000);
        assert_eq!(
            first,
            Waiting {
                since: 1_000,
                from: "1.0.3".into()
            }
        );

        // Keeps original timestamp while running version matches and clock does not go backwards.
        assert_eq!(observe_waiting(Some(&first), "1.0.3", 1_000), first);
        assert_eq!(observe_waiting(Some(&first), "1.0.3", 5_000), first);

        // Running version changed -> reset.
        let new_cur = observe_waiting(Some(&first), "1.0.4", 5_000);
        assert_eq!(
            new_cur,
            Waiting {
                since: 5_000,
                from: "1.0.4".into()
            }
        );

        // Clock moved backwards (`since > now`) -> reset to `now`.
        let rewound = observe_waiting(Some(&first), "1.0.3", 999);
        assert_eq!(
            rewound,
            Waiting {
                since: 999,
                from: "1.0.3".into()
            }
        );

        // Reading waiting timestamp requires matching running version.
        assert_eq!(waiting_since(Some(&first), "1.0.3"), Some(1_000));
        assert_eq!(waiting_since(Some(&first), "1.0.4"), None);
        assert_eq!(waiting_since(None, "1.0.3"), None);
    }

    #[test]
    fn waiting_file_roundtrip_clear_and_corrupt() {
        let tmp = TempDir::new("waiting-file");
        assert_eq!(read_waiting_file(tmp.path()), None);

        let w = Waiting {
            since: 1_700_000_000,
            from: "1.0.3".into(),
        };
        write_waiting_file(tmp.path(), &w).unwrap();
        assert_eq!(read_waiting_file(tmp.path()), Some(w));

        clear_waiting_file(tmp.path());
        assert_eq!(read_waiting_file(tmp.path()), None);

        fs::write(tmp.path().join("waiting.json"), b"{bad").unwrap();
        assert_eq!(read_waiting_file(tmp.path()), None);
    }

    #[test]
    fn retry_blocked_and_confirmed_recently_rules() {
        const NOW: i64 = 1_700_100_000;
        const DAY: i64 = 24 * 60 * 60;

        // Retry backoff
        assert!(!is_retry_blocked(None, "1.0.1", NOW));
        let ok_outcome = InstallOutcome {
            at: NOW - 60,
            version: "1.0.1".into(),
            ok: true,
            auto: true,
        };
        assert!(!is_retry_blocked(Some(&ok_outcome), "1.0.1", NOW));

        let failed = InstallOutcome {
            at: NOW,
            version: "1.0.1".into(),
            ok: false,
            auto: true,
        };
        assert!(is_retry_blocked(Some(&failed), "1.0.1", NOW));
        assert!(is_retry_blocked(Some(&failed), "1.0.1", NOW + DAY - 1));
        assert!(!is_retry_blocked(Some(&failed), "1.0.1", NOW + DAY));
        assert!(!is_retry_blocked(Some(&failed), "1.0.2", NOW + 60));
        // Future timestamp (clock moved backwards) must not keep retrying blocked.
        assert!(!is_retry_blocked(Some(&failed), "1.0.1", NOW - 1));

        // 24h confirmation window
        assert!(!is_confirmed_recently(None, NOW));
        assert!(is_confirmed_recently(Some(NOW), NOW));
        assert!(is_confirmed_recently(Some(NOW - DAY), NOW));
        assert!(!is_confirmed_recently(Some(NOW - DAY - 1), NOW));
        // Future timestamp (clock moved backwards) counts as not confirmed.
        assert!(!is_confirmed_recently(Some(NOW + 1), NOW));
    }
}
