//! Automatic updates: read `status.json` from the download site, fetch the newer installer in the
//! background, verify size + SHA-256, and run it only after the user clicks "Update".
//!
//! The site address is embedded at build time through `RUSTPDF_UPDATE_URL`; a build without it
//! never touches the network. Requests are plain `GET`s that carry no identifying data.

use crate::commands::{self, AppState};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};
use tauri::{AppHandle, Emitter, Manager, State};

/// Folder address (trailing `/`) that serves `status.json` and the installer it points to.
const UPDATE_URL: Option<&str> = option_env!("RUSTPDF_UPDATE_URL");

const FIRST_CHECK_DELAY: Duration = Duration::from_secs(5);
const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
const STATUS_TIMEOUT: Duration = Duration::from_secs(20);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const MAX_STATUS_BYTES: u64 = 64 * 1024;
const MAX_INSTALLER_BYTES: u64 = 500 * 1024 * 1024;
const RECORD_FILE: &str = "ready.json";
const LOCK_FILE: &str = "check.lock";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub version: String,
    pub file: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateError {
    /// The site could not be reached or did not answer with the expected file.
    Network(String),
    /// The site answered, but the content failed validation.
    BadData(String),
    /// The local update folder could not be read or written.
    Disk(String),
}

impl UpdateError {
    fn code(&self) -> &'static str {
        match self {
            UpdateError::Network(_) => "network",
            UpdateError::BadData(_) => "bad_data",
            UpdateError::Disk(_) => "disk",
        }
    }
}

fn network(e: impl std::fmt::Display) -> UpdateError {
    UpdateError::Network(e.to_string())
}

fn disk(e: impl std::fmt::Display) -> UpdateError {
    UpdateError::Disk(e.to_string())
}

pub fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let mut parts = s.split('.').map(|p| {
        let digits = !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
        digits.then(|| p.parse::<u64>().ok()).flatten()
    });
    let version = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(version)
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// A plain `.exe` name that stays inside the update folder.
fn is_safe_installer_name(name: &str) -> bool {
    name.len() > 4
        && name.len() <= 128
        && name.ends_with(".exe")
        && !name.starts_with('.')
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

impl Release {
    fn is_valid(&self) -> bool {
        parse_version(&self.version).is_some()
            && is_safe_installer_name(&self.file)
            && self.sha256.len() == 64
            && self
                .sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            && (1..=MAX_INSTALLER_BYTES).contains(&self.size)
    }
}

pub fn parse_status(body: &[u8]) -> Result<Release, UpdateError> {
    #[derive(Deserialize)]
    struct Status {
        app: Release,
    }
    let status: Status =
        serde_json::from_slice(body).map_err(|e| UpdateError::BadData(format!("status.json: {e}")))?;
    if !status.app.is_valid() {
        return Err(UpdateError::BadData("status.json: invalid app entry".into()));
    }
    Ok(status.app)
}

fn is_loopback(url: &reqwest::Url) -> bool {
    url.scheme() == "http" && url.host_str() == Some("127.0.0.1")
}

/// Hashes everything readable from `file` and compares it with the release entry.
fn matches_release(file: &mut File, release: &Release) -> std::io::Result<bool> {
    if file.metadata()?.len() != release.size {
        return Ok(false);
    }
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 128 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(to_hex(&hasher.finalize()) == release.sha256)
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Opens for reading while Windows refuses writes, renames and deletes by anyone else.
fn open_exclusive_read(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        options.share_mode(FILE_SHARE_READ);
    }
    options.open(path)
}

pub struct Updater {
    base_url: reqwest::Url,
    dir: PathBuf,
    current: String,
}

impl Updater {
    /// `None` unless the address is an `https://` folder (or `http://127.0.0.1` for tests).
    pub fn new(base_url: &str, dir: PathBuf, current: &str) -> Option<Self> {
        let url = reqwest::Url::parse(base_url).ok()?;
        let allowed = url.scheme() == "https" || is_loopback(&url);
        (allowed && url.path().ends_with('/') && base_url.ends_with('/')).then(|| Self {
            base_url: url,
            dir,
            current: current.to_string(),
        })
    }

    fn client(&self) -> Result<reqwest::blocking::Client, UpdateError> {
        reqwest::blocking::Client::builder()
            .https_only(!is_loopback(&self.base_url))
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(STATUS_TIMEOUT)
            .user_agent("RustPDF")
            .build()
            .map_err(network)
    }

    fn get(
        &self,
        client: &reqwest::blocking::Client,
        file: &str,
        timeout: Duration,
    ) -> Result<reqwest::blocking::Response, UpdateError> {
        let url = self.base_url.join(file).map_err(network)?;
        let res = client.get(url).timeout(timeout).send().map_err(network)?;
        if res.status() != reqwest::StatusCode::OK {
            return Err(UpdateError::Network(format!("{file}: HTTP {}", res.status().as_u16())));
        }
        Ok(res)
    }

    /// Only one window may change the update folder at a time; the handle releases on drop or exit.
    fn try_lock(&self) -> std::io::Result<Option<File>> {
        std::fs::create_dir_all(&self.dir)?;
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(false);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const ERROR_SHARING_VIOLATION: i32 = 32;
            options.share_mode(0);
            match options.open(self.dir.join(LOCK_FILE)) {
                Err(e) if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION) => Ok(None),
                other => other.map(Some),
            }
        }
        #[cfg(not(windows))]
        options.open(self.dir.join(LOCK_FILE)).map(Some)
    }

    fn lock(&self) -> Result<File, UpdateError> {
        let start = Instant::now();
        loop {
            if let Some(lock) = self.try_lock().map_err(disk)? {
                return Ok(lock);
            }
            if start.elapsed() > DOWNLOAD_TIMEOUT {
                return Err(UpdateError::Disk("update folder is busy".into()));
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    /// Deletes every downloaded installer except `keep`. The caller holds the lock.
    fn clean(&self, keep: Option<&str>) {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let ours = name.ends_with(".exe") || name.ends_with(".part");
            if ours && Some(name.as_str()) != keep {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        if keep.is_none() {
            let _ = std::fs::remove_file(self.dir.join(RECORD_FILE));
        }
    }

    fn recorded(&self) -> Option<Release> {
        let raw = std::fs::read(self.dir.join(RECORD_FILE)).ok()?;
        let release: Release = serde_json::from_slice(&raw).ok()?;
        (release.is_valid()
            && is_newer(&release.version, &self.current)
            && self.open_verified(&release).is_ok())
        .then_some(release)
    }

    /// Installer that was already downloaded and still verifies. Removes leftovers.
    pub fn pending(&self) -> Option<Release> {
        let lock = self.try_lock().ok().flatten();
        let release = self.recorded();
        if lock.is_some() {
            self.clean(release.as_ref().map(|r| r.file.as_str()));
        }
        release
    }

    /// Asks the site for the newest release and downloads it when it is newer than this build.
    pub fn check(&self) -> Result<Option<Release>, UpdateError> {
        let _lock = self.lock()?;
        let client = self.client()?;

        let mut body = Vec::new();
        self.get(&client, "status.json", STATUS_TIMEOUT)?
            .take(MAX_STATUS_BYTES + 1)
            .read_to_end(&mut body)
            .map_err(network)?;
        if body.len() as u64 > MAX_STATUS_BYTES {
            return Err(UpdateError::BadData("status.json is too large".into()));
        }
        let release = parse_status(&body)?;

        if !is_newer(&release.version, &self.current) {
            self.clean(None);
            return Ok(None);
        }
        if self.open_verified(&release).is_err() {
            self.download(&client, &release)?;
        }
        let record = serde_json::to_vec(&release).map_err(disk)?;
        std::fs::write(self.dir.join(RECORD_FILE), record).map_err(disk)?;
        self.clean(Some(&release.file));
        Ok(Some(release))
    }

    fn download(
        &self,
        client: &reqwest::blocking::Client,
        release: &Release,
    ) -> Result<(), UpdateError> {
        let part = self.dir.join(format!("{}.part", release.file));
        let result = self.download_to(client, release, &part);
        if result.is_err() {
            let _ = std::fs::remove_file(&part);
        }
        result
    }

    fn download_to(
        &self,
        client: &reqwest::blocking::Client,
        release: &Release,
        part: &Path,
    ) -> Result<(), UpdateError> {
        let mut res = self.get(client, &release.file, DOWNLOAD_TIMEOUT)?;
        let mut out = File::create(part).map_err(disk)?;
        let mut hasher = Sha256::new();
        let mut written = 0u64;
        let mut buf = vec![0u8; 128 * 1024];
        loop {
            let n = res.read(&mut buf).map_err(network)?;
            if n == 0 {
                break;
            }
            written += n as u64;
            if written > release.size {
                break;
            }
            hasher.update(&buf[..n]);
            out.write_all(&buf[..n]).map_err(disk)?;
        }
        out.sync_all().map_err(disk)?;
        drop(out);
        if written != release.size || to_hex(&hasher.finalize()) != release.sha256 {
            return Err(UpdateError::BadData(format!("{} does not match status.json", release.file)));
        }
        std::fs::rename(part, self.dir.join(&release.file)).map_err(disk)
    }

    /// Re-verifies the installer and returns it opened so that nobody can replace it meanwhile.
    pub fn open_verified(&self, release: &Release) -> Result<(PathBuf, File), UpdateError> {
        let path = self.dir.join(&release.file);
        let mut file = open_exclusive_read(&path).map_err(disk)?;
        if !matches_release(&mut file, release).map_err(disk)? {
            return Err(UpdateError::BadData(format!("{} was modified", release.file)));
        }
        Ok((path, file))
    }
}

/// What the UI shows. `state`: `idle`, `checking`, `up_to_date`, `ready` or `error`.
#[derive(Debug, Clone, Serialize)]
pub struct UpdateInfo {
    pub enabled: bool,
    pub auto: bool,
    pub current_version: String,
    pub state: &'static str,
    pub new_version: Option<String>,
    pub error: Option<&'static str>,
}

pub struct UpdateService {
    updater: Option<Updater>,
    checking: AtomicBool,
    /// Last known release and the outcome of the last finished check.
    last: Mutex<(Option<Release>, Option<Result<(), &'static str>>)>,
}

impl UpdateService {
    pub fn new() -> Self {
        let dir = std::env::var_os("LOCALAPPDATA")
            .map(|base| PathBuf::from(base).join("RustPDF").join("updates"));
        let updater = UPDATE_URL
            .zip(dir)
            .and_then(|(url, dir)| Updater::new(url, dir, env!("CARGO_PKG_VERSION")));
        Self {
            updater,
            checking: AtomicBool::new(false),
            last: Mutex::new((None, None)),
        }
    }

    pub fn info(&self) -> UpdateInfo {
        let last = self.last.lock().unwrap_or_else(|p| p.into_inner());
        let (state, error) = if self.checking.load(Ordering::SeqCst) {
            ("checking", None)
        } else if last.0.is_some() {
            ("ready", None)
        } else {
            match last.1 {
                None => ("idle", None),
                Some(Ok(())) => ("up_to_date", None),
                Some(Err(code)) => ("error", Some(code)),
            }
        };
        UpdateInfo {
            enabled: self.updater.is_some(),
            auto: commands::load_user_preferences().auto_update,
            current_version: env!("CARGO_PKG_VERSION").to_string(),
            state,
            new_version: last.0.as_ref().map(|r| r.version.clone()),
            error,
        }
    }

    fn check(&self, app: &AppHandle) {
        let Some(updater) = &self.updater else {
            return;
        };
        if self.checking.swap(true, Ordering::SeqCst) {
            return; // the check already running reports its result through the event
        }
        let _ = app.emit("update-info", self.info());
        let result = updater.check();
        {
            let mut last = self.last.lock().unwrap_or_else(|p| p.into_inner());
            match result {
                Ok(release) => *last = (release, Some(Ok(()))),
                Err(e) => {
                    eprintln!("update check failed: {e:?}");
                    last.1 = Some(Err(e.code())); // an installer already waiting stays usable
                }
            }
        }
        self.checking.store(false, Ordering::SeqCst);
        let _ = app.emit("update-info", self.info());
    }
}

/// Starts the background checks: shortly after launch, then every six hours while the app is open.
pub fn start(app: AppHandle) {
    let _ = std::thread::Builder::new()
        .name("update-check".into())
        .spawn(move || {
            let service = app.state::<UpdateService>();
            let Some(updater) = &service.updater else {
                return;
            };
            if let Some(release) = updater.pending() {
                service.last.lock().unwrap_or_else(|p| p.into_inner()).0 = Some(release);
                let _ = app.emit("update-info", service.info());
            }
            std::thread::sleep(FIRST_CHECK_DELAY);
            let mut checked_at: Option<SystemTime> = None;
            loop {
                // Wall-clock time, so hours spent asleep count towards the interval.
                let due = checked_at.is_none_or(|t| t.elapsed().map_or(true, |e| e >= CHECK_INTERVAL));
                if due && commands::load_user_preferences().auto_update {
                    service.check(&app);
                    checked_at = Some(SystemTime::now());
                }
                std::thread::sleep(Duration::from_secs(60));
            }
        });
}

#[tauri::command]
pub fn get_update_info(service: State<'_, UpdateService>) -> UpdateInfo {
    service.info()
}

#[tauri::command]
pub async fn check_for_update(app: AppHandle) -> Result<UpdateInfo, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let service = app.state::<UpdateService>();
        service.check(&app);
        service.info()
    })
    .await
    .map_err(|e| e.to_string())
}

/// Runs the verified installer and quits. Errors are codes the UI translates: `unsaved`,
/// `other_windows`, `cancelled`, `not_ready`, `bad_data`, `failed`.
#[tauri::command]
pub async fn install_update(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let (_, pdf_dirty) = state.manager.open_summary();
    let (_, md_dirty) = state.md_manager.open_summary();
    if pdf_dirty || md_dirty {
        return Err("unsaved".into());
    }
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        // The installer closes every running RustPDF, so other windows must be closed first.
        if other_instance_running() {
            return Err("other_windows");
        }
        let service = handle.state::<UpdateService>();
        let release = {
            let last = service.last.lock().unwrap_or_else(|p| p.into_inner());
            last.0.clone().ok_or("not_ready")?
        };
        let updater = service.updater.as_ref().ok_or("not_ready")?;
        let (path, _held) = updater.open_verified(&release).map_err(|e| {
            eprintln!("installer rejected: {e:?}");
            service.last.lock().unwrap_or_else(|p| p.into_inner()).0 = None;
            "bad_data"
        })?;
        launch_installer(&path)
    })
    .await
    .map_err(|e| e.to_string())??;
    app.exit(0);
    Ok(())
}

/// Tauri NSIS flags: `/P` progress window only, `/R` reopen the app afterwards, `/UPDATE` keep
/// shortcuts and file associations as they are.
const INSTALLER_ARGS: &str = "/P /R /UPDATE";

#[cfg(windows)]
fn launch_installer(path: &Path) -> Result<(), &'static str> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::ERROR_CANCELLED;
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW};
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let file: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let args: Vec<u16> = INSTALLER_ARGS.encode_utf16().chain(Some(0)).collect();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC,
        lpVerb: w!("open"), // the installer manifest asks for administrator rights itself
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(args.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: every pointer in `info` outlives the call.
    let result = unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        ShellExecuteExW(&mut info)
    };
    result.map_err(|e| {
        if e.code() == ERROR_CANCELLED.to_hresult() {
            "cancelled"
        } else {
            eprintln!("installer did not start: {e}");
            "failed"
        }
    })
}

#[cfg(not(windows))]
fn launch_installer(_path: &Path) -> Result<(), &'static str> {
    Err("failed")
}

/// Every RustPDF window is its own process; compare by executable name across the machine.
#[cfg(windows)]
fn other_instance_running() -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };

    let Some(own_name) = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()))
    else {
        return false;
    };
    let own_pid = std::process::id();
    // SAFETY: the snapshot handle is valid until closed and `entry.dwSize` is set as required.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return false;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = false;
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more && !found {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(0);
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]).to_lowercase();
            found = name == own_name && entry.th32ProcessID != own_pid;
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
        found
    }
}

#[cfg(not(windows))]
fn other_instance_running() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    type Routes = Arc<Mutex<HashMap<String, (u16, String, Vec<u8>)>>>;

    /// Minimal static HTTP server on 127.0.0.1: path -> (status, extra header line, body).
    struct Site {
        url: String,
        routes: Routes,
        hits: Arc<Mutex<Vec<String>>>,
    }

    impl Site {
        fn start() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/", listener.local_addr().unwrap());
            let routes: Routes = Arc::default();
            let hits: Arc<Mutex<Vec<String>>> = Arc::default();
            let (r, h) = (Arc::clone(&routes), Arc::clone(&hits));
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { break };
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut first = String::new();
                    let _ = reader.read_line(&mut first);
                    let mut line = String::new();
                    while reader.read_line(&mut line).unwrap_or(0) > 2 {
                        line.clear();
                    }
                    let path = first.split(' ').nth(1).unwrap_or("/").to_string();
                    h.lock().unwrap().push(path.clone());
                    let (code, extra, body) = r
                        .lock()
                        .unwrap()
                        .get(&path)
                        .cloned()
                        .unwrap_or((404, String::new(), Vec::new()));
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(&body);
                }
            });
            Site { url, routes, hits }
        }

        fn put(&self, path: &str, body: &[u8]) {
            self.routes
                .lock()
                .unwrap()
                .insert(path.into(), (200, String::new(), body.to_vec()));
        }

        /// Publishes an installer and points `status.json` at it.
        fn publish(&self, version: &str, body: &[u8]) -> String {
            let file = format!("RustPDF_{version}_x64-setup.exe");
            self.put(&format!("/{file}"), body);
            self.put("/status.json", &status_json(version, &file, &sha(body), body.len()));
            file
        }

        fn hits(&self) -> Vec<String> {
            self.hits.lock().unwrap().clone()
        }
    }

    fn sha(body: &[u8]) -> String {
        Sha256::digest(body).iter().map(|b| format!("{b:02x}")).collect()
    }

    fn status_json(version: &str, file: &str, sha256: &str, size: usize) -> Vec<u8> {
        format!(
            r#"{{"active": true, "app": {{"version": "{version}", "file": "{file}", "sha256": "{sha256}", "size": {size}}}}}"#
        )
        .into_bytes()
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rustpdf-upd-{name}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn installers(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .filter(|n| n.ends_with(".exe") || n.ends_with(".part"))
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    #[test]
    fn versions_compare_as_numbers() {
        assert!(is_newer("0.2.10", "0.2.9"));
        assert!(is_newer("1.0.0", "0.99.99"));
        assert!(!is_newer("0.2.3", "0.2.3"));
        assert!(!is_newer("0.2.2", "0.2.3"));
        for bad in ["", "1", "1.2", "1.2.3.4", "1.2.x", "v1.2.3", "1.2.3-beta", "+1.2.3", " 1.2.3"] {
            assert!(!is_newer(bad, "0.0.1"), "{bad:?} must not count as newer");
        }
    }

    #[test]
    fn status_is_read_and_ignores_the_switch_and_unknown_fields() {
        let h = "a".repeat(64);
        let body = format!(
            r#"{{"active": false, "extra": 1, "app": {{"version":"0.3.0","file":"RustPDF_0.3.0_x64-setup.exe","sha256":"{h}","size":10,"notes":"x"}}}}"#
        );
        let rel = parse_status(body.as_bytes()).unwrap();
        assert_eq!(rel.version, "0.3.0");
        assert_eq!(rel.file, "RustPDF_0.3.0_x64-setup.exe");
        assert_eq!(rel.size, 10);
    }

    #[test]
    fn status_with_unsafe_values_is_rejected() {
        let h = "a".repeat(64);
        let mut bad = vec![
            b"not json".to_vec(),
            b"{}".to_vec(),
            status_json("0.3", "a.exe", &h, 10),
            status_json("0.3.0", "a.exe", "abc", 10),
            status_json("0.3.0", "a.exe", &"A".repeat(64), 10),
            status_json("0.3.0", "a.exe", &h, 0),
            status_json("0.3.0", "a.exe", &h, 600 * 1024 * 1024),
        ];
        for name in ["../a.exe", "a/b.exe", "a\\\\b.exe", "..exe", ".exe", "a.msi", "C:a.exe", "a b.exe", ""] {
            bad.push(status_json("0.3.0", name, &h, 10));
        }
        for body in bad {
            assert!(
                matches!(parse_status(&body), Err(UpdateError::BadData(_))),
                "accepted {}",
                String::from_utf8_lossy(&body)
            );
        }
    }

    #[test]
    fn only_https_or_loopback_addresses_are_accepted() {
        let d = || PathBuf::from("x");
        assert!(Updater::new("https://rustpdf.twan.io.vn/", d(), "0.2.3").is_some());
        assert!(Updater::new("http://127.0.0.1:8080/", d(), "0.2.3").is_some());
        for bad in [
            "",
            "http://rustpdf.twan.io.vn/",
            "https://rustpdf.twan.io.vn",
            "http://127.0.0.1.evil.example/",
            "ftp://127.0.0.1/",
        ] {
            assert!(Updater::new(bad, d(), "0.2.3").is_none(), "accepted {bad:?}");
        }
    }

    #[test]
    fn newer_release_is_downloaded_verified_and_remembered() {
        let site = Site::start();
        let body = vec![7u8; 300_000];
        let file = site.publish("0.3.0", &body);
        let dir = temp_dir("new");
        let up = Updater::new(&site.url, dir.clone(), "0.2.3").unwrap();

        let rel = up.check().unwrap().expect("newer release");
        assert_eq!(rel.version, "0.3.0");
        assert_eq!(installers(&dir), vec![file.clone()]);
        assert_eq!(std::fs::read(dir.join(&file)).unwrap(), body);

        // The next start knows about it without the network, and a second check does not download again.
        assert_eq!(up.pending(), Some(rel.clone()));
        assert_eq!(up.check().unwrap(), Some(rel));
        let downloads = site.hits().iter().filter(|p| p.ends_with(".exe")).count();
        assert_eq!(downloads, 1);
    }

    #[test]
    fn same_or_older_release_downloads_nothing() {
        let site = Site::start();
        for v in ["0.2.3", "0.2.2"] {
            site.publish(v, b"setup");
            let dir = temp_dir("same");
            let up = Updater::new(&site.url, dir.clone(), "0.2.3").unwrap();
            assert_eq!(up.check().unwrap(), None);
            assert!(installers(&dir).is_empty());
        }
        assert!(site.hits().iter().all(|p| p == "/status.json"));
    }

    #[test]
    fn corrupt_or_truncated_download_is_deleted() {
        let site = Site::start();
        let file = site.publish("0.3.0", b"good installer");
        for served in [&b"evil installer"[..], &b"good"[..], &b"good installer and more"[..]] {
            site.put(&format!("/{file}"), served);
            let dir = temp_dir("bad");
            let up = Updater::new(&site.url, dir.clone(), "0.2.3").unwrap();
            assert!(matches!(up.check(), Err(UpdateError::BadData(_))));
            assert!(installers(&dir).is_empty(), "left {:?}", installers(&dir));
            assert_eq!(up.pending(), None);
        }
    }

    #[test]
    fn failure_keeps_the_installer_that_is_already_waiting() {
        let site = Site::start();
        let file = site.publish("0.3.0", b"setup three");
        let dir = temp_dir("keep");
        let up = Updater::new(&site.url, dir.clone(), "0.2.3").unwrap();
        up.check().unwrap().unwrap();

        site.routes.lock().unwrap().clear(); // every request now answers 404
        assert!(matches!(up.check(), Err(UpdateError::Network(_))));
        assert_eq!(installers(&dir), vec![file]);
        assert_eq!(up.pending().unwrap().version, "0.3.0");
    }

    #[test]
    fn only_the_newest_installer_is_kept() {
        let site = Site::start();
        let dir = temp_dir("newest");
        let up = Updater::new(&site.url, dir.clone(), "0.2.3").unwrap();
        site.publish("0.3.0", b"setup three");
        up.check().unwrap().unwrap();
        std::fs::write(dir.join("RustPDF_0.2.9_x64-setup.exe.part"), b"half").unwrap();
        let newest = site.publish("0.3.1", b"setup three one");
        assert_eq!(up.check().unwrap().unwrap().version, "0.3.1");
        assert_eq!(installers(&dir), vec![newest]);
    }

    #[test]
    fn installer_is_removed_once_that_version_is_running() {
        let site = Site::start();
        let dir = temp_dir("done");
        site.publish("0.3.0", b"setup three");
        Updater::new(&site.url, dir.clone(), "0.2.3").unwrap().check().unwrap().unwrap();

        let updated = Updater::new(&site.url, dir.clone(), "0.3.0").unwrap();
        assert_eq!(updated.pending(), None);
        assert!(installers(&dir).is_empty());
    }

    #[test]
    fn withdrawn_release_is_dropped() {
        let site = Site::start();
        let dir = temp_dir("pulled");
        let up = Updater::new(&site.url, dir.clone(), "0.2.3").unwrap();
        site.publish("0.3.0", b"setup three");
        up.check().unwrap().unwrap();
        site.publish("0.2.3", b"setup two");
        assert_eq!(up.check().unwrap(), None);
        assert!(installers(&dir).is_empty());
        assert_eq!(up.pending(), None);
    }

    #[test]
    fn redirects_are_not_followed() {
        let site = Site::start();
        let other = Site::start();
        other.publish("9.9.9", b"evil");
        site.routes.lock().unwrap().insert(
            "/status.json".into(),
            (302, format!("Location: {}status.json\r\n", other.url), Vec::new()),
        );
        let up = Updater::new(&site.url, temp_dir("redir"), "0.2.3").unwrap();
        assert!(matches!(up.check(), Err(UpdateError::Network(_))));
        assert!(other.hits().is_empty());
    }

    #[test]
    fn oversized_status_is_rejected() {
        let site = Site::start();
        site.put("/status.json", &vec![b' '; 200 * 1024]);
        let up = Updater::new(&site.url, temp_dir("huge"), "0.2.3").unwrap();
        assert!(matches!(up.check(), Err(UpdateError::BadData(_))));
    }

    #[cfg(windows)]
    #[test]
    fn verified_installer_cannot_be_swapped_before_it_runs() {
        let site = Site::start();
        let dir = temp_dir("swap");
        let file = site.publish("0.3.0", b"setup three");
        let up = Updater::new(&site.url, dir.clone(), "0.2.3").unwrap();
        let rel = up.check().unwrap().unwrap();

        let (path, held) = up.open_verified(&rel).unwrap();
        assert_eq!(path, dir.join(&file));
        assert!(std::fs::write(&path, b"evil").is_err());
        assert!(std::fs::rename(&path, dir.join("x.exe")).is_err());
        assert!(std::fs::remove_file(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"setup three"); // still readable, so it can run
        drop(held);

        std::fs::write(&path, b"evil three!").unwrap();
        assert!(matches!(up.open_verified(&rel), Err(UpdateError::BadData(_))));
    }

    #[test]
    fn two_windows_checking_at_once_download_once() {
        let site = Site::start();
        site.publish("0.3.0", &vec![3u8; 2_000_000]);
        let dir = temp_dir("race");
        let threads: Vec<_> = (0..4)
            .map(|_| {
                let up = Updater::new(&site.url, dir.clone(), "0.2.3").unwrap();
                std::thread::spawn(move || up.check().unwrap().unwrap().version)
            })
            .collect();
        for t in threads {
            assert_eq!(t.join().unwrap(), "0.3.0");
        }
        assert_eq!(site.hits().iter().filter(|p| p.ends_with(".exe")).count(), 1);
    }
}
