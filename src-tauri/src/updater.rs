//! Automatic updates: read `status.json` from the download site, fetch the newer installer in the
//! background, verify size + SHA-256, and run it only after the user clicks "Update".
//!
//! The site address is embedded at build time through `RUSTPDF_UPDATE_URL`; a build without it
//! never touches the network. Requests are plain `GET`s that carry no identifying data.

use crate::commands::{self, AppState};
use crate::update_state::{
    clear_marker, has_marker, is_plain_file, is_trusted_dir, put_marker, read_state, MachineDirs,
    MachineState, Marker, SERVICE_TASK,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};
use tauri::{AppHandle, Emitter, Manager, State};

/// Folder address (trailing `/`) that serves `status.json` and the installer it points to.
pub(crate) const UPDATE_URL: Option<&str> = option_env!("RUSTPDF_UPDATE_URL");

const FIRST_CHECK_DELAY: Duration = Duration::from_secs(5);
const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
const STATUS_TIMEOUT: Duration = Duration::from_secs(20);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// Total budget (lock wait + status check + download) when a user is waiting for an install.
pub(crate) const INSTALL_CHECK_TIMEOUT: Duration = Duration::from_secs(2 * 60);
const SERVICE_CHECK_TIMEOUT: Duration = Duration::from_secs(60);
const SERVICE_INSTALL_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const SERVICE_POLL_INTERVAL: Duration = Duration::from_millis(500);
const SERVICE_WATCH_INTERVAL: Duration = Duration::from_secs(3);
const MAX_STATUS_BYTES: u64 = 64 * 1024;
const MAX_INSTALLER_BYTES: u64 = 500 * 1024 * 1024;
const RECORD_FILE: &str = "ready.json";
const LOCK_FILE: &str = "check.lock";
const NOTICE_FILE: &str = "update_notice.json";
pub const WINDOW_BUSY_MUTEX: &str = r"Local\RustPDF_WindowBusy";
pub const AUTO_INSTALL_MUTEX: &str = r"Local\RustPDF_AutoInstall";
pub const UPDATE_NOTICE_MUTEX: &str = r"Local\RustPDF_UpdateNotice";

pub(crate) fn deserialize_urgent_before<'de, D>(
    deserializer: D,
) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let val = serde_json::Value::deserialize(deserializer)?;
    match val {
        serde_json::Value::String(s) if parse_version(&s).is_some() => Ok(Some(s)),
        _ => Ok(None),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub version: String,
    pub file: String,
    pub sha256: String,
    pub size: u64,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_urgent_before"
    )]
    pub urgent_before: Option<String>,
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

/// True when `current` is strictly lower than `urgent_before`.
pub fn is_urgent(urgent_before: Option<&str>, current: &str) -> bool {
    urgent_before.is_some_and(|u| is_newer(u, current))
}

fn higher_version(a: Option<String>, b: Option<String>) -> Option<String> {
    match (a, b) {
        (Some(x), Some(y)) => {
            if is_newer(&y, &x) {
                Some(y)
            } else {
                Some(x)
            }
        }
        (Some(x), None) => Some(x),
        (None, Some(y)) => Some(y),
        (None, None) => None,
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

#[derive(Clone)]
pub struct Updater {
    base_url: reqwest::Url,
    dir: PathBuf,
    current: String,
    trial: bool,
}

fn remaining(deadline: Instant) -> Result<Duration, UpdateError> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or_else(|| UpdateError::Network("timed out".into()))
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
            trial: false,
        })
    }

    pub fn with_trial(mut self, trial: bool) -> Self {
        self.trial = trial;
        self
    }

    fn client(&self, connect_limit: Duration) -> Result<reqwest::blocking::Client, UpdateError> {
        reqwest::blocking::Client::builder()
            .https_only(!is_loopback(&self.base_url))
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(connect_limit)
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

    fn lock_until(&self, deadline: Instant) -> Result<File, UpdateError> {
        loop {
            if let Some(lock) = self.try_lock().map_err(disk)? {
                return Ok(lock);
            }
            let Some(rem) = deadline
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
            else {
                return Err(UpdateError::Disk("update folder is busy".into()));
            };
            std::thread::sleep(rem.min(Duration::from_millis(250)));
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
        self.check_within(DOWNLOAD_TIMEOUT)
    }

    fn fetch_status(
        &self,
        client: &reqwest::blocking::Client,
        file: &str,
        deadline: Instant,
    ) -> Result<Release, UpdateError> {
        let status_limit = STATUS_TIMEOUT.min(remaining(deadline)?);
        let mut res = self.get(client, file, status_limit)?;
        let mut body = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            if Instant::now() >= deadline {
                return Err(UpdateError::Network("timed out".into()));
            }
            let n = res.read(&mut buf).map_err(network)?;
            if n == 0 {
                break;
            }
            if Instant::now() >= deadline {
                return Err(UpdateError::Network("timed out".into()));
            }
            if (body.len() + n) as u64 > MAX_STATUS_BYTES {
                return Err(UpdateError::BadData(format!("{file} is too large")));
            }
            body.extend_from_slice(&buf[..n]);
        }
        parse_status(&body)
    }

    fn finish_release(
        &self,
        client: &reqwest::blocking::Client,
        release: &Release,
        deadline: Instant,
    ) -> Result<Release, UpdateError> {
        if self.open_verified(release).is_err() {
            self.download(client, release, deadline)?;
        }
        let record = serde_json::to_vec(release).map_err(disk)?;
        std::fs::write(self.dir.join(RECORD_FILE), record).map_err(disk)?;
        self.clean(Some(&release.file));
        Ok(release.clone())
    }

    /// Like `check`, bounded by a single wall-clock deadline across lock wait, status query, and download.
    pub fn check_within(&self, timeout: Duration) -> Result<Option<Release>, UpdateError> {
        let deadline = Instant::now() + timeout;
        let _lock = self.lock_until(deadline)?;
        let rem = remaining(deadline)?;
        let client = self.client(STATUS_TIMEOUT.min(rem))?;

        let mut prod = self.fetch_status(&client, "status.json", deadline)?;
        // The test channel never makes a check fail: a missing or bad file is skipped.
        let trial = self
            .trial
            .then(|| self.fetch_status(&client, "status-thu.json", deadline).ok())
            .flatten();
        if let Some(mut trial) = trial {
            let urgent = higher_version(prod.urgent_before.clone(), trial.urgent_before.clone());
            if is_newer(&trial.version, &prod.version) {
                trial.urgent_before = urgent;
                if is_newer(&trial.version, &self.current) {
                    if let Ok(done) = self.finish_release(&client, &trial, deadline) {
                        return Ok(Some(done));
                    }
                }
            } else {
                prod.urgent_before = urgent;
            }
        }

        if !is_newer(&prod.version, &self.current) {
            self.clean(None);
            return Ok(None);
        }
        self.finish_release(&client, &prod, deadline).map(Some)
    }

    fn download(
        &self,
        client: &reqwest::blocking::Client,
        release: &Release,
        deadline: Instant,
    ) -> Result<(), UpdateError> {
        let part = self.dir.join(format!("{}.part", release.file));
        let result = self.download_to(client, release, &part, deadline);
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
        deadline: Instant,
    ) -> Result<(), UpdateError> {
        let dl_limit = remaining(deadline)?;
        let mut res = self.get(client, &release.file, dl_limit)?;
        let mut out = File::create(part).map_err(disk)?;
        let mut hasher = Sha256::new();
        let mut written = 0u64;
        let mut buf = vec![0u8; 128 * 1024];
        loop {
            if Instant::now() >= deadline {
                return Err(UpdateError::Network("download timed out".into()));
            }
            let n = res.read(&mut buf).map_err(network)?;
            if n == 0 {
                break;
            }
            if Instant::now() >= deadline {
                return Err(UpdateError::Network("download timed out".into()));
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

    /// Removes downloaded installers, `.part` files, and the pending record.
    pub(crate) fn clear_pending(&self) {
        let _lock = self.try_lock().ok().flatten();
        self.clean(None);
    }
}

/// What the UI shows.
/// `mode`: `"service"` (SYSTEM scheduled task) or `"self"` (in-app updater from 1.0.0).
/// `state`: `idle`, `checking`, `up_to_date`, `ready`, `installing`, `installed` or `error`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UpdateInfo {
    pub enabled: bool,
    pub mode: &'static str,
    pub auto: bool,
    pub reminders: bool,
    pub current_version: String,
    pub state: &'static str,
    pub new_version: Option<String>,
    pub error: Option<&'static str>,
    pub due: bool,
    pub quiet: bool,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ServiceInfoOpts {
    pub enabled: bool,
    pub auto: bool,
    pub reminders: bool,
    pub checking: bool,
    pub installing: bool,
    pub installing_auto: bool,
    pub error: Option<&'static str>,
    pub ready_file_exists: bool,
    pub now: i64,
}

/// Pure mapping from machine update state + transient UI flags to `UpdateInfo` for `service` mode.
pub fn info_from(state: &MachineState, current: &str, opts: ServiceInfoOpts) -> UpdateInfo {
    if !opts.enabled {
        return UpdateInfo {
            enabled: false,
            mode: "self",
            auto: opts.auto,
            reminders: opts.reminders,
            current_version: current.to_string(),
            state: "idle",
            new_version: None,
            error: None,
            due: false,
            quiet: false,
        };
    }
    let installed_newer = state
        .installed
        .as_ref()
        .filter(|i| i.ok && is_newer(&i.version, current));
    let ready_rel = state
        .ready
        .as_ref()
        .filter(|r| is_newer(&r.version, current) && opts.ready_file_exists);
    let ready_newer = ready_rel.map(|r| r.version.clone());

    let waiting = crate::update_state::waiting_since(state.waiting.as_ref(), current);
    let due = installed_newer.is_none()
        && ready_rel.is_some_and(|r| {
            crate::update_prompt::is_base_due(
                current,
                r.urgent_before.as_deref(),
                waiting,
                opts.now,
            )
        });

    let (ui_state, new_version, error, quiet) = if let Some(inst) = installed_newer {
        ("installed", Some(inst.version.clone()), None, inst.auto)
    } else if opts.installing {
        ("installing", ready_newer, None, opts.installing_auto)
    } else if opts.checking {
        ("checking", ready_newer, None, false)
    } else if let Some(err) = opts.error {
        ("error", ready_newer, Some(err), false)
    } else if let Some(ver) = ready_newer {
        ("ready", Some(ver), None, false)
    } else {
        match (state.last_check, state.last_ok) {
            (None, _) => ("idle", None, None, false),
            (Some(check), Some(ok)) if ok >= check => ("up_to_date", None, None, false),
            (Some(_), _) => ("error", None, Some("network"), false),
        }
    };

    UpdateInfo {
        enabled: true,
        mode: "service",
        auto: opts.auto,
        reminders: opts.reminders,
        current_version: current.to_string(),
        state: ui_state,
        new_version,
        error,
        due,
        quiet,
    }
}

/// Computes `UpdateInfo.due` for `self` mode from the pending release and `waiting.json`.
pub fn self_mode_due(
    ready: Option<&Release>,
    waiting: Option<&crate::update_state::Waiting>,
    current: &str,
    now: i64,
) -> bool {
    let Some(rel) = ready.filter(|r| is_newer(&r.version, current)) else {
        return false;
    };
    let since = crate::update_state::waiting_since(waiting, current);
    crate::update_prompt::is_base_due(current, rel.urgent_before.as_deref(), since, now)
}

pub(crate) fn url_enabled() -> bool {
    UPDATE_URL
        .and_then(|u| Updater::new(u, PathBuf::from("."), env!("CARGO_PKG_VERSION")))
        .is_some()
}

fn hidden_cmd(mut cmd: Command) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

#[cfg(windows)]
fn system_directory() -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetSystemDirectoryW(lp_buffer: *mut u16, u_size: u32) -> u32;
    }

    let mut buf = vec![0u16; 260];
    loop {
        let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        if len == 0 {
            return None;
        }
        if len < buf.len() {
            buf.truncate(len);
            return Some(PathBuf::from(OsString::from_wide(&buf)));
        }
        buf.resize(len + 1, 0);
    }
}

fn schtasks_exe() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        Some(system_directory()?.join("schtasks.exe"))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

pub(crate) fn run_service_task() -> Result<(), &'static str> {
    let exe = schtasks_exe().ok_or("service")?;
    let status = hidden_cmd(Command::new(exe))
        .args(["/run", "/tn", SERVICE_TASK])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|_| "service")?;
    if status.success() {
        Ok(())
    } else {
        Err("service")
    }
}

fn decode_windows_text(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if bytes.len() >= 4 && bytes[1] == 0 && bytes[3] == 0 {
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn xml_unescape(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

fn extract_tag<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    Some(&xml[start..end])
}

pub(crate) fn normalize_dir_key(p: &Path) -> String {
    let s = p.to_string_lossy();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    s.trim_end_matches(['\\', '/']).to_ascii_lowercase()
}

fn probe_service_task(dirs: &MachineDirs) -> bool {
    if !is_trusted_dir(dirs.root())
        || !is_trusted_dir(&dirs.updates())
        || !is_trusted_dir(&dirs.requests())
    {
        return false;
    }
    let Some(schtasks) = schtasks_exe() else {
        return false;
    };
    let Ok(out) = hidden_cmd(Command::new(schtasks))
        .args(["/query", "/tn", SERVICE_TASK, "/xml"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let xml = decode_windows_text(&out.stdout);
    if let Some(settings) = extract_tag(&xml, "Settings") {
        if settings.contains("<Enabled>false</Enabled>") {
            return false;
        }
    }
    if let Some(cmd_raw) = extract_tag(&xml, "Command") {
        let cmd_clean = xml_unescape(cmd_raw.trim()).trim_matches('"').to_string();
        if let (Some(task_dir), Ok(cur_exe)) = (Path::new(&cmd_clean).parent(), std::env::current_exe())
        {
            if let Some(cur_dir) = cur_exe.parent() {
                let task_norm = std::fs::canonicalize(task_dir)
                    .map(|p| normalize_dir_key(&p))
                    .unwrap_or_else(|_| normalize_dir_key(task_dir));
                let cur_norm = std::fs::canonicalize(cur_dir)
                    .map(|p| normalize_dir_key(&p))
                    .unwrap_or_else(|_| normalize_dir_key(cur_dir));
                if task_norm != cur_norm {
                    return false;
                }
            }
        }
    }
    true
}

pub(crate) fn ready_file_present(dirs: &MachineDirs, state: &MachineState) -> bool {
    state.ready.as_ref().is_some_and(|rel| {
        let path = dirs.updates().join(&rel.file);
        std::fs::symlink_metadata(&path).is_ok_and(|m| is_plain_file(&m))
    })
}

fn download_in_progress(updates_dir: &Path) -> bool {
    std::fs::read_dir(updates_dir).is_ok_and(|entries| {
        entries
            .flatten()
            .any(|e| e.file_name().to_string_lossy().ends_with(".part"))
    })
}

fn state_file_mtime(dirs: &MachineDirs) -> Option<SystemTime> {
    std::fs::symlink_metadata(dirs.state_file())
        .ok()
        .and_then(|m| m.modified().ok())
}

fn wait_service_check(
    dirs: &MachineDirs,
    before_check: Option<i64>,
    before_mtime: Option<SystemTime>,
    check_timeout: Duration,
    download_timeout: Duration,
    poll: Duration,
    rerun: impl Fn() -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let started = Instant::now();
    let mut seen_check = before_check;
    let mut reran = false;
    let mut last_part_seen: Option<Instant> = None;
    loop {
        let s = read_state(dirs);
        let marker_still_set = has_marker(dirs, Marker::Check);
        let check_advanced = s.last_check != seen_check;
        let same_second_done = !marker_still_set && state_file_mtime(dirs) != before_mtime;
        if check_advanced {
            if marker_still_set && !reran {
                // An in-flight turn finished without seeing our Check marker; trigger one more run.
                seen_check = s.last_check;
                reran = true;
                if let Err(e) = rerun() {
                    clear_marker(dirs, Marker::Check);
                    return Err(e);
                }
            } else {
                return Ok(());
            }
        } else if same_second_done {
            return Ok(());
        }
        if download_in_progress(&dirs.updates()) {
            last_part_seen = Some(Instant::now());
        }
        let waited = started.elapsed();
        let part_grace_expired = last_part_seen.is_none_or(|t| t.elapsed() >= check_timeout);
        if waited >= download_timeout || (waited >= check_timeout && part_grace_expired) {
            clear_marker(dirs, Marker::Check);
            return Err(if marker_still_set { "service" } else { "network" });
        }
        std::thread::sleep(poll);
    }
}

#[cfg(test)]
pub(crate) fn wait_service_install(
    dirs: &MachineDirs,
    before: &MachineState,
    current: &str,
    marker: Marker,
    timeout: Duration,
    poll: Duration,
    rerun: impl Fn() -> Result<(), &'static str>,
) -> Result<String, &'static str> {
    wait_service_install_watching(dirs, before, current, marker, timeout, poll, rerun, |_| {})
}

#[allow(clippy::too_many_arguments)]
fn wait_service_install_watching(
    dirs: &MachineDirs,
    before: &MachineState,
    current: &str,
    marker: Marker,
    timeout: Duration,
    poll: Duration,
    rerun: impl Fn() -> Result<(), &'static str>,
    mut on_ready_change: impl FnMut(&MachineState),
) -> Result<String, &'static str> {
    let started = Instant::now();
    let mut seen_check = before.last_check;
    let mut seen_ready = before.ready.as_ref().map(|r| r.version.clone());
    let mut marker_gone_once = false;
    loop {
        let s = read_state(dirs);
        if s.installed != before.installed {
            clear_marker(dirs, marker);
            return match s.installed {
                Some(i) if i.ok && is_newer(&i.version, current) => Ok(i.version),
                _ => Err("install"),
            };
        }
        let cur_ready = s.ready.as_ref().map(|r| r.version.clone());
        if cur_ready != seen_ready {
            seen_ready = cur_ready;
            on_ready_change(&s);
        }
        let marker_present = has_marker(dirs, marker);
        if s.last_check != seen_check {
            if !marker_present {
                return Err("install");
            }
            seen_check = s.last_check;
            marker_gone_once = false;
            if let Err(e) = rerun() {
                clear_marker(dirs, marker);
                return Err(e);
            }
        } else if !marker_present {
            if marker_gone_once {
                return Err("install");
            }
            marker_gone_once = true;
        } else {
            marker_gone_once = false;
        }
        if started.elapsed() >= timeout {
            clear_marker(dirs, marker);
            return Err("install");
        }
        std::thread::sleep(poll);
    }
}

pub(crate) fn run_service_install_blocking(
    dirs: &MachineDirs,
    current: &str,
) -> Result<String, &'static str> {
    run_service_install_blocking_watching(dirs, current, Marker::Install, |_| {})
}

fn run_service_install_blocking_watching(
    dirs: &MachineDirs,
    current: &str,
    marker: Marker,
    on_ready_change: impl FnMut(&MachineState),
) -> Result<String, &'static str> {
    let before = read_state(dirs);
    if let Some(inst) = before
        .installed
        .as_ref()
        .filter(|i| i.ok && is_newer(&i.version, current))
    {
        return Ok(inst.version.clone());
    }
    let has_ready = before
        .ready
        .as_ref()
        .is_some_and(|r| is_newer(&r.version, current))
        && ready_file_present(dirs, &before);
    if !has_ready {
        return Err("install");
    }
    put_marker(dirs, marker).map_err(|_| "service")?;
    if let Err(e) = run_service_task() {
        clear_marker(dirs, marker);
        return Err(e);
    }
    let result = wait_service_install_watching(
        dirs,
        &before,
        current,
        marker,
        SERVICE_INSTALL_TIMEOUT,
        SERVICE_POLL_INTERVAL,
        run_service_task,
        on_ready_change,
    );
    if result.is_err() {
        clear_marker(dirs, marker);
    }
    result
}

/// Removes legacy `%LOCALAPPDATA%\RustPDF\updates` left behind by 1.0.0 without following junctions.
fn remove_legacy_local_updates() {
    let Some(base) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let dir = PathBuf::from(base).join("RustPDF").join("updates");
    let Ok(meta) = std::fs::symlink_metadata(&dir) else {
        return;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return;
        }
    }
    if !meta.file_type().is_dir() {
        return;
    }
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if std::fs::symlink_metadata(&p).is_ok_and(|m| is_plain_file(&m)) {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
    let _ = std::fs::remove_dir(&dir);
}

fn make_self_updater() -> Option<Updater> {
    let dir = std::env::var_os("LOCALAPPDATA")
        .map(|base| PathBuf::from(base).join("RustPDF").join("updates"));
    UPDATE_URL
        .zip(dir)
        .and_then(|(url, dir)| Updater::new(url, dir, env!("CARGO_PKG_VERSION")))
}

enum BackendMode {
    Disabled,
    SelfMode(Updater),
    Service { dirs: MachineDirs, verified: bool },
}

pub struct UpdateService {
    mode: Mutex<BackendMode>,
    checking: AtomicBool,
    installing: AtomicBool,
    installing_auto: AtomicBool,
    service_error: Mutex<Option<&'static str>>,
    window_busy: Mutex<Option<crate::single_instance::InstanceMutexGuard>>,
    /// Self-mode only: last known release and the outcome of the last finished check.
    last: Mutex<(Option<Release>, Option<Result<(), &'static str>>)>,
}

impl UpdateService {
    pub fn new() -> Self {
        let mode = if !url_enabled() {
            BackendMode::Disabled
        } else if let Some(dirs) = MachineDirs::system().filter(|d| {
            is_trusted_dir(d.root())
                && is_trusted_dir(&d.updates())
                && is_trusted_dir(&d.requests())
        }) {
            BackendMode::Service {
                dirs,
                verified: false,
            }
        } else if let Some(updater) = make_self_updater() {
            BackendMode::SelfMode(updater)
        } else {
            BackendMode::Disabled
        };
        Self {
            mode: Mutex::new(mode),
            checking: AtomicBool::new(false),
            installing: AtomicBool::new(false),
            installing_auto: AtomicBool::new(false),
            service_error: Mutex::new(None),
            window_busy: Mutex::new(None),
            last: Mutex::new((None, None)),
        }
    }

    fn ensure_mode_verified(&self) {
        let dirs_to_probe = {
            let guard = self.mode.lock().unwrap_or_else(|p| p.into_inner());
            match &*guard {
                BackendMode::Service { dirs, verified: false } => Some(dirs.clone()),
                _ => None,
            }
        };
        let Some(dirs) = dirs_to_probe else {
            return;
        };
        if probe_service_task(&dirs) {
            remove_legacy_local_updates();
            let mut guard = self.mode.lock().unwrap_or_else(|p| p.into_inner());
            if let BackendMode::Service { verified, .. } = &mut *guard {
                *verified = true;
            }
        } else {
            let mut guard = self.mode.lock().unwrap_or_else(|p| p.into_inner());
            *guard = match make_self_updater() {
                Some(updater) => BackendMode::SelfMode(updater),
                None => BackendMode::Disabled,
            };
        }
    }

    pub(crate) fn service_dirs(&self) -> Option<MachineDirs> {
        let guard = self.mode.lock().unwrap_or_else(|p| p.into_inner());
        match &*guard {
            BackendMode::Service { dirs, .. } => Some(dirs.clone()),
            _ => None,
        }
    }

    pub(crate) fn is_installing(&self) -> bool {
        self.installing.load(Ordering::SeqCst)
    }

    fn self_updates_dir(&self) -> Option<PathBuf> {
        let guard = self.mode.lock().unwrap_or_else(|p| p.into_inner());
        match &*guard {
            BackendMode::SelfMode(u) => Some(u.dir.clone()),
            _ => None,
        }
    }

    /// Returns `(ready_version, urgent_before, waiting_since)` for the currently pending release.
    pub(crate) fn ready_meta(&self) -> (Option<String>, Option<String>, Option<i64>) {
        let current = env!("CARGO_PKG_VERSION");
        if let Some(dirs) = self.service_dirs() {
            let state = read_state(&dirs);
            if state
                .installed
                .as_ref()
                .is_some_and(|i| i.ok && is_newer(&i.version, current))
            {
                return (None, None, None);
            }
            let ready = state
                .ready
                .as_ref()
                .filter(|r| is_newer(&r.version, current) && ready_file_present(&dirs, &state));
            let since = crate::update_state::waiting_since(state.waiting.as_ref(), current);
            return (
                ready.map(|r| r.version.clone()),
                ready.and_then(|r| r.urgent_before.clone()),
                since,
            );
        }
        let dir = self.self_updates_dir();
        let last = self.last.lock().unwrap_or_else(|p| p.into_inner());
        let ready = last.0.as_ref().filter(|r| is_newer(&r.version, current));
        let waiting = dir.as_deref().and_then(crate::update_state::read_waiting_file);
        let since = crate::update_state::waiting_since(waiting.as_ref(), current);
        (
            ready.map(|r| r.version.clone()),
            ready.and_then(|r| r.urgent_before.clone()),
            since,
        )
    }

    pub fn info(&self) -> UpdateInfo {
        let prefs = commands::load_user_preferences();
        let current = env!("CARGO_PKG_VERSION");
        let now = crate::handoff::unix_now();
        let service_dirs = self.service_dirs();
        if let Some(dirs) = service_dirs {
            let state = read_state(&dirs);
            let auto = !has_marker(&dirs, Marker::AutoOff);
            let error = *self.service_error.lock().unwrap_or_else(|p| p.into_inner());
            let ready_ok = ready_file_present(&dirs, &state);
            return info_from(
                &state,
                current,
                ServiceInfoOpts {
                    enabled: true,
                    auto,
                    reminders: prefs.update_reminders,
                    checking: self.checking.load(Ordering::SeqCst),
                    installing: self.installing.load(Ordering::SeqCst),
                    installing_auto: self.installing_auto.load(Ordering::SeqCst),
                    error,
                    ready_file_exists: ready_ok,
                    now,
                },
            );
        }

        let (enabled, self_dir) = {
            let guard = self.mode.lock().unwrap_or_else(|p| p.into_inner());
            match &*guard {
                BackendMode::Disabled => (false, None),
                BackendMode::SelfMode(u) => (true, Some(u.dir.clone())),
                BackendMode::Service { .. } => (true, None),
            }
        };
        let last = self.last.lock().unwrap_or_else(|p| p.into_inner());
        let (state, error) = if self.installing.load(Ordering::SeqCst) {
            ("installing", None)
        } else if self.checking.load(Ordering::SeqCst) {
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
        let waiting = self_dir
            .as_deref()
            .and_then(crate::update_state::read_waiting_file);
        let due = self_mode_due(last.0.as_ref(), waiting.as_ref(), current, now);
        UpdateInfo {
            enabled,
            mode: "self",
            auto: prefs.auto_update,
            reminders: prefs.update_reminders,
            current_version: current.to_string(),
            state,
            new_version: last.0.as_ref().map(|r| r.version.clone()),
            error,
            due,
            quiet: false,
        }
    }

    fn check(&self, app: &AppHandle) {
        self.ensure_mode_verified();
        if let Some(dirs) = self.service_dirs() {
            if self.checking.swap(true, Ordering::SeqCst) {
                return;
            }
            *self.service_error.lock().unwrap_or_else(|p| p.into_inner()) = None;
            let _ = app.emit("update-info", self.info());

            let before = read_state(&dirs);
            let before_mtime = state_file_mtime(&dirs);
            let err = match put_marker(&dirs, Marker::Check) {
                Err(_) => Some("service"),
                Ok(()) => match run_service_task() {
                    Err(e) => {
                        clear_marker(&dirs, Marker::Check);
                        Some(e)
                    }
                    Ok(()) => wait_service_check(
                        &dirs,
                        before.last_check,
                        before_mtime,
                        SERVICE_CHECK_TIMEOUT,
                        DOWNLOAD_TIMEOUT,
                        SERVICE_POLL_INTERVAL,
                        run_service_task,
                    )
                    .err(),
                },
            };
            *self.service_error.lock().unwrap_or_else(|p| p.into_inner()) = err;
            self.checking.store(false, Ordering::SeqCst);
            let _ = app.emit("update-info", self.info());
            return;
        }

        let updater = {
            let guard = self.mode.lock().unwrap_or_else(|p| p.into_inner());
            match &*guard {
                BackendMode::SelfMode(u) => u.clone(),
                _ => return,
            }
        };
        if self.checking.swap(true, Ordering::SeqCst) {
            return; // the check already running reports its result through the event
        }
        let _ = app.emit("update-info", self.info());
        let result = updater.check();
        sync_self_waiting(
            &updater.dir,
            &result,
            &updater.current,
            crate::handoff::unix_now(),
        );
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

    pub(crate) fn start_service_install(
        &self,
        app: AppHandle,
        dirs: MachineDirs,
        auto: bool,
        auto_guard: Option<crate::single_instance::InstanceMutexGuard>,
    ) -> bool {
        if self.installing.swap(true, Ordering::SeqCst) {
            return false;
        }
        self.installing_auto.store(auto, Ordering::SeqCst);
        if !auto {
            *self.service_error.lock().unwrap_or_else(|p| p.into_inner()) = None;
        }
        let _ = app.emit("update-info", self.info());

        let marker = if auto {
            Marker::InstallAuto
        } else {
            Marker::Install
        };
        let spawned = std::thread::Builder::new()
            .name("update-install".into())
            .spawn(move || {
                let _held_auto = auto_guard;
                let err = run_service_install_blocking_watching(
                    &dirs,
                    env!("CARGO_PKG_VERSION"),
                    marker,
                    |_| {
                        let service = app.state::<UpdateService>();
                        let _ = app.emit("update-info", service.info());
                    },
                )
                .err();
                let service = app.state::<UpdateService>();
                if !auto {
                    *service.service_error.lock().unwrap_or_else(|p| p.into_inner()) = err;
                }
                service.installing_auto.store(false, Ordering::SeqCst);
                service.installing.store(false, Ordering::SeqCst);
                if !auto {
                    if let Some(ctx) = app.try_state::<crate::update_prompt::PromptCtx>() {
                        ctx.set_busy(false);
                        if err.is_some() {
                            crate::update_prompt::snooze_current(&app);
                        }
                    }
                }
                drop(_held_auto);
                let _ = app.emit("update-info", service.info());
            });
        if spawned.is_err() {
            self.installing_auto.store(false, Ordering::SeqCst);
            self.installing.store(false, Ordering::SeqCst);
            return false;
        }
        true
    }
}

/// Starts the background checks (self mode) or watches `update.json` for changes (service mode).
pub fn start(app: AppHandle) {
    let _ = std::thread::Builder::new()
        .name("update-check".into())
        .spawn(move || {
            let service = app.state::<UpdateService>();
            service.ensure_mode_verified();
            if service.service_dirs().is_some() {
                let mut prev = service.info();
                let _ = app.emit("update-info", prev.clone());
                loop {
                    std::thread::sleep(SERVICE_WATCH_INTERVAL);
                    let cur = service.info();
                    if cur != prev {
                        let _ = app.emit("update-info", cur.clone());
                        prev = cur;
                    }
                }
            }

            let updater = {
                let guard = service.mode.lock().unwrap_or_else(|p| p.into_inner());
                match &*guard {
                    BackendMode::SelfMode(u) => u.clone(),
                    _ => return,
                }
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
        let manual = crate::update_prompt::ManualCheck::begin(&app);
        let service = app.state::<UpdateService>();
        service.check(&app);
        let info = service.info();
        if service.checking.load(Ordering::SeqCst) {
            // An automatic check was already running and reports through events. The user is
            // waiting for that one now, so it counts as theirs until it ends.
            let app = app.clone();
            std::thread::spawn(move || {
                let started = Instant::now();
                while app.state::<UpdateService>().checking.load(Ordering::SeqCst)
                    && started.elapsed() < DOWNLOAD_TIMEOUT
                {
                    std::thread::sleep(SERVICE_POLL_INTERVAL);
                }
                drop(manual);
            });
        }
        info
    })
    .await
    .map_err(|e| e.to_string())
}

pub(crate) fn sync_self_waiting(
    dir: &Path,
    result: &Result<Option<Release>, UpdateError>,
    current: &str,
    now: i64,
) {
    match result {
        Ok(Some(_)) => {
            let existing = crate::update_state::read_waiting_file(dir);
            let next = crate::update_state::observe_waiting(existing.as_ref(), current, now);
            let _ = crate::update_state::write_waiting_file(dir, &next);
        }
        Ok(None) => {
            crate::update_state::clear_waiting_file(dir);
        }
        Err(_) => {}
    }
}

/// Refreshes against the download site within `timeout` before installing in `self` mode.
/// Falls back to the cached installer on network/download/timeout errors, and drops the cached
/// installer when the site withdrew the release (`Ok(None)`).
fn resolve_self_install_release(
    updater: &Updater,
    cached: Option<Release>,
    timeout: Duration,
) -> Option<Release> {
    let result = updater.check_within(timeout);
    sync_self_waiting(
        &updater.dir,
        &result,
        &updater.current,
        crate::handoff::unix_now(),
    );
    match result {
        Ok(found) => found,
        Err(e) => {
            eprintln!("update refresh before install failed: {e:?}");
            cached.or_else(|| updater.pending())
        }
    }
}

fn run_self_install_with<FUnsaved, FOther, FOnRelease, FLaunch>(
    updater: &Updater,
    cached: Option<Release>,
    timeout: Duration,
    has_unsaved: FUnsaved,
    has_other_windows: FOther,
    mut on_resolved: FOnRelease,
    launch: FLaunch,
) -> Result<Release, &'static str>
where
    FUnsaved: Fn() -> bool,
    FOther: Fn() -> bool,
    FOnRelease: FnMut(Option<&Release>),
    FLaunch: FnOnce(&Path) -> Result<(), &'static str>,
{
    if has_unsaved() {
        return Err("unsaved");
    }
    if has_other_windows() {
        return Err("other_windows");
    }
    let resolved = resolve_self_install_release(updater, cached, timeout);
    on_resolved(resolved.as_ref());
    let Some(release) = resolved else {
        return Err("not_ready");
    };
    let (path, _held) = updater.open_verified(&release).map_err(|e| {
        eprintln!("installer rejected: {e:?}");
        on_resolved(None);
        "bad_data"
    })?;
    // Re-check immediately before launching because refreshing/downloading can take up to 2 minutes
    // while the user may edit a document or open another window.
    if has_unsaved() {
        return Err("unsaved");
    }
    if has_other_windows() {
        return Err("other_windows");
    }
    launch(&path)?;
    Ok(release)
}

#[derive(Debug, Clone, Copy)]
pub struct AutoInstallDueCheck<'a> {
    pub service_mode: bool,
    pub auto_enabled: bool,
    pub state: &'a MachineState,
    pub current: &'a str,
    pub installer_verified: bool,
    pub checking: bool,
    pub installing: bool,
    pub auto_install_held: bool,
    pub manual_check: bool,
    pub machine_idle: bool,
    pub window_busy: bool,
    pub now: i64,
}

/// Pure decision function for whether an open window should trigger quiet auto-install.
pub fn is_auto_install_due(c: &AutoInstallDueCheck<'_>) -> bool {
    if !c.service_mode
        || !c.auto_enabled
        || c.checking
        || c.installing
        || c.auto_install_held
        || c.manual_check
        || !c.machine_idle
        || c.window_busy
    {
        return false;
    }
    if c.state
        .installed
        .as_ref()
        .is_some_and(|i| i.ok && is_newer(&i.version, c.current))
    {
        return false;
    }
    let Some(ready) = c.state.ready.as_ref() else {
        return false;
    };
    if !is_newer(&ready.version, c.current) || !c.installer_verified {
        return false;
    }
    crate::update_state::is_confirmed_recently(c.state.last_ok, c.now)
        && !crate::update_state::is_retry_blocked(
            c.state.installed.as_ref(),
            &ready.version,
            c.now,
        )
}

fn verify_ready_installer(dirs: &MachineDirs, release: &Release) -> bool {
    let path = dirs.updates().join(&release.file);
    let Ok(meta) = std::fs::symlink_metadata(&path) else {
        return false;
    };
    if !is_plain_file(&meta) {
        return false;
    }
    let Ok(mut file) = File::open(&path) else {
        return false;
    };
    matches_release(&mut file, release).unwrap_or(false)
}

fn check_auto_install_due(service: &UpdateService, ignore_auto_mutex: bool) -> Option<MachineDirs> {
    service.ensure_mode_verified();
    let dirs = service.service_dirs()?;
    if service
        .service_error
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .is_some()
    {
        return None;
    }
    let state = read_state(&dirs);
    let current = env!("CARGO_PKG_VERSION");
    let now = crate::handoff::unix_now();
    let cheap = AutoInstallDueCheck {
        service_mode: true,
        auto_enabled: !has_marker(&dirs, Marker::AutoOff),
        state: &state,
        current,
        installer_verified: true,
        checking: service.checking.load(Ordering::SeqCst),
        installing: service.is_installing(),
        auto_install_held: !ignore_auto_mutex
            && crate::single_instance::is_mutex_held(AUTO_INSTALL_MUTEX),
        manual_check: crate::single_instance::is_mutex_held(
            crate::update_prompt::MANUAL_CHECK_MUTEX,
        ),
        machine_idle: crate::idle::is_machine_idle(),
        window_busy: crate::single_instance::is_mutex_held(WINDOW_BUSY_MUTEX),
        now,
    };
    if !is_auto_install_due(&cheap) {
        return None;
    }
    let ready = state.ready.as_ref()?;
    verify_ready_installer(&dirs, ready).then_some(dirs)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct SeenNotice {
    version: String,
}

/// Returns `Some(current)` once per user account when `current` was auto-installed, recording
/// it in `update_notice.json` inside `app_data` under `mutex_name`. Returns `None` if the notice
/// file cannot be written.
pub fn take_update_notice_in(
    app_data: &Path,
    state: &MachineState,
    current: &str,
    mutex_name: &str,
) -> Option<String> {
    let inst = state.installed.as_ref()?;
    if !inst.ok || !inst.auto || inst.version != current {
        return None;
    }
    let _lock = crate::single_instance::lock_named_mutex(mutex_name, 5_000)?;
    let dest = app_data.join(NOTICE_FILE);
    if let Ok(meta) = std::fs::symlink_metadata(&dest) {
        if !is_plain_file(&meta) {
            return None;
        }
        if let Ok(raw) = std::fs::read(&dest) {
            if let Ok(seen) = serde_json::from_slice::<SeenNotice>(&raw) {
                if seen.version == current {
                    return None;
                }
            }
        }
    }
    std::fs::create_dir_all(app_data).ok()?;
    let bytes = serde_json::to_vec(&SeenNotice {
        version: current.to_string(),
    })
    .ok()?;
    let tmp = app_data.join(format!(
        "{NOTICE_FILE}.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let written = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .and_then(|mut f| {
            f.write_all(&bytes)?;
            f.sync_all()
        })
        .is_ok();
    if written && std::fs::rename(&tmp, &dest).is_ok() {
        return Some(current.to_string());
    }
    let _ = std::fs::remove_file(&tmp);
    std::fs::write(&dest, &bytes).ok()?;
    Some(current.to_string())
}

#[tauri::command]
pub fn set_window_busy(busy: bool, service: State<'_, UpdateService>) {
    let mut guard = service
        .window_busy
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if busy {
        if guard.is_none() {
            *guard = crate::single_instance::hold_shared_mutex(WINDOW_BUSY_MUTEX);
        }
    } else {
        *guard = None;
    }
}

#[tauri::command]
pub async fn get_auto_install_due(app: AppHandle) -> bool {
    tauri::async_runtime::spawn_blocking(move || {
        let service = app.state::<UpdateService>();
        check_auto_install_due(&service, false).is_some()
    })
    .await
    .unwrap_or(false)
}

#[tauri::command]
pub async fn take_update_notice(app: AppHandle) -> Option<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let service = app.state::<UpdateService>();
        let dirs = service.service_dirs()?;
        let app_data = commands::app_data_dir()?;
        let state = read_state(&dirs);
        take_update_notice_in(
            &app_data,
            &state,
            env!("CARGO_PKG_VERSION"),
            UPDATE_NOTICE_MUTEX,
        )
    })
    .await
    .ok()
    .flatten()
}

/// In `service` mode: starts the silent install in the background and returns immediately;
/// progress and result arrive through `update-info` events.
/// With `auto = Some(true)`: re-checks `get_auto_install_due`, closes any idle reminder window,
/// holds `Local\RustPDF_AutoInstall` for the whole turn, writes `InstallAuto`, and stays silent
/// on failure.
/// In `self` mode: refreshes to the latest release within 2 minutes, re-checks unsaved work and
/// other windows immediately before launching, runs the verified installer, and quits.
#[tauri::command]
pub async fn install_update(
    app: AppHandle,
    state: State<'_, AppState>,
    auto: Option<bool>,
) -> Result<(), String> {
    let is_auto = auto.unwrap_or(false);
    if is_auto {
        let handle = app.clone();
        return tauri::async_runtime::spawn_blocking(move || {
            let Some(auto_guard) = crate::single_instance::try_hold_mutex(AUTO_INSTALL_MUTEX)
            else {
                return Err("not_due".to_string());
            };
            let service = handle.state::<UpdateService>();
            let Some(dirs) = check_auto_install_due(&service, true) else {
                return Err("not_due".to_string());
            };
            crate::update_prompt::close_idle_reminder(&handle);
            if !service.start_service_install(handle.clone(), dirs, true, Some(auto_guard)) {
                return Err("not_due".to_string());
            }
            Ok(())
        })
        .await
        .map_err(|e| e.to_string())?;
    }

    let handle = app.clone();
    let mode_dirs = tauri::async_runtime::spawn_blocking(move || {
        let service = handle.state::<UpdateService>();
        service.ensure_mode_verified();
        service.service_dirs()
    })
    .await
    .map_err(|e| e.to_string())?;

    if let Some(dirs) = mode_dirs {
        let service = app.state::<UpdateService>();
        service.start_service_install(app.clone(), dirs, false, None);
        return Ok(());
    }

    // 1.0.0 self-update path
    let (_, pdf_dirty) = state.manager.open_summary();
    let (_, md_dirty) = state.md_manager.open_summary();
    if pdf_dirty || md_dirty {
        return Err("unsaved".into());
    }
    let service = app.state::<UpdateService>();
    if service.installing.swap(true, Ordering::SeqCst) {
        return Err("busy".into());
    }
    let _ = app.emit("update-info", service.info());

    let handle = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        struct ResetInstalling<'a>(&'a AppHandle);
        impl Drop for ResetInstalling<'_> {
            fn drop(&mut self) {
                let svc = self.0.state::<UpdateService>();
                svc.installing.store(false, Ordering::SeqCst);
                let _ = self.0.emit("update-info", svc.info());
            }
        }
        let _reset = ResetInstalling(&handle);

        let service = handle.state::<UpdateService>();
        let cached = {
            let last = service.last.lock().unwrap_or_else(|p| p.into_inner());
            last.0.clone()
        };
        let updater = {
            let guard = service.mode.lock().unwrap_or_else(|p| p.into_inner());
            match &*guard {
                BackendMode::SelfMode(u) => u.clone(),
                _ => return Err("not_ready"),
            }
        };
        let has_unsaved = || {
            let app_state = handle.state::<AppState>();
            let (_, pdf_dirty) = app_state.manager.open_summary();
            let (_, md_dirty) = app_state.md_manager.open_summary();
            pdf_dirty || md_dirty
        };
        let on_resolved = |rel: Option<&Release>| {
            let svc = handle.state::<UpdateService>();
            {
                let mut last = svc.last.lock().unwrap_or_else(|p| p.into_inner());
                last.0 = rel.cloned();
                if rel.is_some() {
                    last.1 = Some(Ok(()));
                }
            }
            let _ = handle.emit("update-info", svc.info());
        };
        run_self_install_with(
            &updater,
            cached,
            INSTALL_CHECK_TIMEOUT,
            has_unsaved,
            other_instance_running,
            on_resolved,
            launch_installer,
        )
        .map(|_| ())
    })
    .await;

    match result {
        Ok(Ok(())) => {
            app.exit(0);
            Ok(())
        }
        Ok(Err(code)) => Err(code.into()),
        Err(e) => {
            let service = app.state::<UpdateService>();
            service.installing.store(false, Ordering::SeqCst);
            let _ = app.emit("update-info", service.info());
            Err(e.to_string())
        }
    }
}

#[tauri::command]
pub async fn set_auto_update(app: AppHandle, on: bool) -> Result<UpdateInfo, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let service = app.state::<UpdateService>();
        service.ensure_mode_verified();
        if let Some(dirs) = service.service_dirs() {
            let res = if on {
                clear_marker(&dirs, Marker::AutoOff);
                if has_marker(&dirs, Marker::AutoOff) {
                    Err("service".to_string())
                } else {
                    Ok(())
                }
            } else {
                put_marker(&dirs, Marker::AutoOff).map_err(|_| "service".to_string())
            };
            if res.is_err() {
                *service.service_error.lock().unwrap_or_else(|p| p.into_inner()) = Some("service");
            }
            let info = service.info();
            let _ = app.emit("update-info", info.clone());
            res?;
            return Ok(info);
        }

        let mut prefs = commands::load_user_preferences();
        prefs.auto_update = on;
        if let Some(path) = commands::preferences_path() {
            commands::save_user_preferences_to_path(&path, &prefs)?;
        }
        let info = service.info();
        let _ = app.emit("update-info", info.clone());
        Ok(info)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn set_update_reminders(app: AppHandle, on: bool) -> Result<UpdateInfo, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut prefs = commands::load_user_preferences();
        prefs.update_reminders = on;
        if let Some(path) = commands::preferences_path() {
            commands::save_user_preferences_to_path(&path, &prefs)?;
        }
        let service = app.state::<UpdateService>();
        let info = service.info();
        let _ = app.emit("update-info", info.clone());
        Ok(info)
    })
    .await
    .map_err(|e| e.to_string())?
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

/// Iterates running processes on Windows, passing `(pid, exe_name)` to `f`.
/// Stops early when `f` returns `true`. Returns `false` if the process snapshot or its first
/// entry could not be read.
#[cfg(windows)]
pub(crate) fn for_each_process(mut f: impl FnMut(u32, &str) -> bool) -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };

    // SAFETY: the snapshot handle is valid until closed and `entry.dwSize` is set as required.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return false;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snapshot, &mut entry).is_err() {
            let _ = CloseHandle(snapshot);
            return false;
        }
        loop {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(0);
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            if f(entry.th32ProcessID, &name) {
                break;
            }
            if Process32NextW(snapshot, &mut entry).is_err() {
                break;
            }
        }
        let _ = CloseHandle(snapshot);
        true
    }
}

/// Every RustPDF window is its own process; compare by executable name across the machine.
#[cfg(windows)]
fn other_instance_running() -> bool {
    let Some(own_name) = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()))
    else {
        return false;
    };
    let own_pid = std::process::id();
    let mut found = false;
    for_each_process(|pid, name| {
        if pid != own_pid && name.to_lowercase() == own_name {
            found = true;
            return true;
        }
        false
    });
    found
}

#[cfg(not(windows))]
fn other_instance_running() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TempDir;
    use crate::test_site::{status_json, Site};
    use std::path::Path;

    fn temp_dir(name: &str) -> TempDir {
        TempDir::new(&format!("upd-{name}"))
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
        let dir = temp_dir("redir");
        let up = Updater::new(&site.url, dir.clone(), "0.2.3").unwrap();
        assert!(matches!(up.check(), Err(UpdateError::Network(_))));
        assert!(other.hits().is_empty());
    }

    #[test]
    fn oversized_status_is_rejected() {
        let site = Site::start();
        site.put("/status.json", &vec![b' '; 200 * 1024]);
        let dir = temp_dir("huge");
        let up = Updater::new(&site.url, dir.clone(), "0.2.3").unwrap();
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

    fn sample_release(ver: &str) -> Release {
        Release {
            version: ver.to_string(),
            file: format!("RustPDF_{ver}_x64-setup.exe"),
            sha256: "a".repeat(64),
            size: 1024,
            urgent_before: None,
        }
    }

    #[test]
    fn info_from_reports_every_service_state() {
        let base = ServiceInfoOpts {
            enabled: true,
            auto: true,
            reminders: true,
            checking: false,
            installing: false,
            installing_auto: false,
            error: None,
            ready_file_exists: false,
            now: 1_700_000_100,
        };

        // Disabled build
        let disabled = info_from(
            &MachineState::default(),
            "1.0.0",
            ServiceInfoOpts { enabled: false, ..base },
        );
        assert!(!disabled.enabled);
        assert_eq!(disabled.state, "idle");
        assert_eq!(disabled.new_version, None);
        assert_eq!(disabled.error, None);

        // Idle (never checked yet)
        let idle = info_from(&MachineState::default(), "1.0.0", base);
        assert!(idle.enabled);
        assert_eq!(idle.mode, "service");
        assert!(idle.auto);
        assert!(idle.reminders);
        assert_eq!(idle.state, "idle");
        assert_eq!(idle.new_version, None);
        assert_eq!(idle.error, None);

        // Checking
        let checking = info_from(
            &MachineState::default(),
            "1.0.0",
            ServiceInfoOpts { checking: true, ..base },
        );
        assert_eq!(checking.state, "checking");
        assert_eq!(checking.error, None);

        // Up to date
        let up_to_date_state = MachineState {
            last_check: Some(1_700_000_100),
            last_ok: Some(1_700_000_100),
            ready: None,
            installed: None,
            waiting: None,
        };
        let up_to_date = info_from(&up_to_date_state, "1.0.0", base);
        assert_eq!(up_to_date.state, "up_to_date");
        assert_eq!(up_to_date.new_version, None);
        assert_eq!(up_to_date.error, None);

        // Ready (newer release downloaded on disk)
        let ready_state = MachineState {
            last_check: Some(1_700_000_100),
            last_ok: Some(1_700_000_100),
            ready: Some(sample_release("1.0.1")),
            installed: None,
            waiting: None,
        };
        let ready = info_from(
            &ready_state,
            "1.0.0",
            ServiceInfoOpts { ready_file_exists: true, auto: false, reminders: false, ..base },
        );
        assert_eq!(ready.state, "ready");
        assert_eq!(ready.new_version.as_deref(), Some("1.0.1"));
        assert_eq!(ready.error, None);
        assert!(!ready.auto);
        assert!(!ready.reminders);

        // Installing
        let installing = info_from(
            &ready_state,
            "1.0.0",
            ServiceInfoOpts { installing: true, ready_file_exists: true, ..base },
        );
        assert_eq!(installing.state, "installing");
        assert_eq!(installing.new_version.as_deref(), Some("1.0.1"));
        assert_eq!(installing.error, None);

        // Installed (newer version ok)
        let installed_state = MachineState {
            last_check: Some(1_700_000_100),
            last_ok: Some(1_700_000_100),
            ready: None,
            installed: Some(crate::update_state::InstallOutcome {
                at: 1_700_000_200,
                version: "1.0.1".into(),
                ok: true,
                auto: false,
            }),
            waiting: None,
        };
        let installed = info_from(&installed_state, "1.0.0", base);
        assert_eq!(installed.state, "installed");
        assert_eq!(installed.new_version.as_deref(), Some("1.0.1"));
        assert_eq!(installed.error, None);

        // Installed with same or older version is NOT "installed"
        let already_on_new = info_from(&installed_state, "1.0.1", base);
        assert_eq!(already_on_new.state, "up_to_date");
        assert_eq!(already_on_new.new_version, None);

        // Failed install outcome does NOT report "installed"
        let mut failed_install_state = installed_state.clone();
        failed_install_state.installed.as_mut().unwrap().ok = false;
        let failed_no_override = info_from(&failed_install_state, "1.0.0", base);
        assert_ne!(failed_no_override.state, "installed");

        // Error overrides: service and install
        let svc_err = info_from(
            &ready_state,
            "1.0.0",
            ServiceInfoOpts { error: Some("service"), ready_file_exists: true, ..base },
        );
        assert_eq!(svc_err.state, "error");
        assert_eq!(svc_err.error, Some("service"));

        let inst_err = info_from(
            &ready_state,
            "1.0.0",
            ServiceInfoOpts { error: Some("install"), ready_file_exists: true, ..base },
        );
        assert_eq!(inst_err.state, "error");
        assert_eq!(inst_err.error, Some("install"));
        assert_eq!(inst_err.new_version.as_deref(), Some("1.0.1"));
    }

    #[test]
    fn info_from_offline_never_reports_up_to_date_and_keeps_ready_usable() {
        let base = ServiceInfoOpts {
            enabled: true,
            auto: true,
            reminders: true,
            checking: false,
            installing: false,
            installing_auto: false,
            error: None,
            ready_file_exists: false,
            now: 1_700_000_900,
        };

        // First check happened while offline (last_ok is None)
        let first_offline = MachineState {
            last_check: Some(1_700_000_100),
            last_ok: None,
            ready: None,
            installed: None,
            waiting: None,
        };
        let info1 = info_from(&first_offline, "1.0.0", base);
        assert_eq!(info1.state, "error");
        assert_eq!(info1.error, Some("network"));

        // Previous check succeeded, latest check failed offline (last_ok < last_check)
        let later_offline = MachineState {
            last_check: Some(1_700_000_900),
            last_ok: Some(1_700_000_100),
            ready: None,
            installed: None,
            waiting: None,
        };
        let info2 = info_from(&later_offline, "1.0.0", base);
        assert_eq!(info2.state, "error");
        assert_eq!(info2.error, Some("network"));

        // Offline, but an installer was already downloaded before losing network -> still ready!
        let offline_with_ready = MachineState {
            last_check: Some(1_700_000_900),
            last_ok: Some(1_700_000_100),
            ready: Some(sample_release("1.0.1")),
            installed: None,
            waiting: None,
        };
        let info3 = info_from(
            &offline_with_ready,
            "1.0.0",
            ServiceInfoOpts { ready_file_exists: true, ..base },
        );
        assert_eq!(info3.state, "ready");
        assert_eq!(info3.new_version.as_deref(), Some("1.0.1"));
        assert_eq!(info3.error, None);

        // Ready file disappeared from disk while offline -> network error, not up_to_date
        let info4 = info_from(
            &offline_with_ready,
            "1.0.0",
            ServiceInfoOpts { ready_file_exists: false, ..base },
        );
        assert_eq!(info4.state, "error");
        assert_eq!(info4.error, Some("network"));
    }

    #[test]
    fn wait_service_install_handles_success_failure_rerun_and_timeout() {
        use crate::update_state::{has_marker, put_marker, write_state, InstallOutcome, MachineDirs, Marker};
        use std::sync::atomic::{AtomicUsize, Ordering as AOrd};

        let dir = temp_dir("wait-install");
        let dirs = MachineDirs::at(dir.clone());
        std::fs::create_dir_all(dirs.requests()).unwrap();
        std::fs::create_dir_all(dirs.updates()).unwrap();

        let before = MachineState {
            last_check: Some(100),
            last_ok: Some(100),
            ready: Some(sample_release("1.0.1")),
            installed: None,
            waiting: None,
        };
        write_state(&dirs, &before).unwrap();

        // Case 1: first turn misses the marker, rerun triggers install and succeeds
        put_marker(&dirs, Marker::Install).unwrap();
        let dirs_bg = dirs.clone();
        let before_bg = before.clone();
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            // First turn finishes a check without removing Install marker
            let mut s1 = before_bg.clone();
            s1.last_check = Some(110);
            write_state(&dirs_bg, &s1).unwrap();

            std::thread::sleep(Duration::from_millis(120));
            // Second turn writes the ok outcome, then removes the marker (same order as `run_once`)
            let s2 = MachineState {
                last_check: Some(110),
                last_ok: Some(100),
                ready: None,
                installed: Some(InstallOutcome {
                    at: 120,
                    version: "1.0.1".into(),
                    ok: true,
                    auto: false,
                }),
                waiting: None,
            };
            write_state(&dirs_bg, &s2).unwrap();
            crate::update_state::clear_marker(&dirs_bg, Marker::Install);
        });

        let reruns = AtomicUsize::new(0);
        let res = wait_service_install(
            &dirs,
            &before,
            "1.0.0",
            Marker::Install,
            Duration::from_secs(3),
            Duration::from_millis(20),
            || {
                reruns.fetch_add(1, AOrd::SeqCst);
                Ok(())
            },
        );
        writer.join().unwrap();
        assert_eq!(res, Ok("1.0.1".to_string()));
        assert_eq!(reruns.load(AOrd::SeqCst), 1);

        // Case 2: timeout clears marker and returns Err("install")
        write_state(&dirs, &before).unwrap();
        put_marker(&dirs, Marker::Install).unwrap();
        let res_timeout = wait_service_install(
            &dirs,
            &before,
            "1.0.0",
            Marker::Install,
            Duration::from_millis(80),
            Duration::from_millis(20),
            || Ok(()),
        );
        assert_eq!(res_timeout, Err("install"));
        assert!(!has_marker(&dirs, Marker::Install));

        // Case 3: InstallAuto marker skipped by service (updates last_check + clears InstallAuto) exits quickly
        write_state(&dirs, &before).unwrap();
        put_marker(&dirs, Marker::InstallAuto).unwrap();
        let dirs_skip = dirs.clone();
        let before_skip = before.clone();
        let skipper = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            let mut skipped = before_skip;
            skipped.last_check = Some(200);
            write_state(&dirs_skip, &skipped).unwrap();
            crate::update_state::clear_marker(&dirs_skip, Marker::InstallAuto);
        });
        let started_skip = Instant::now();
        let res_skip = wait_service_install(
            &dirs,
            &before,
            "1.0.0",
            Marker::InstallAuto,
            Duration::from_secs(3),
            Duration::from_millis(20),
            || Ok(()),
        );
        skipper.join().unwrap();
        assert_eq!(res_skip, Err("install"));
        assert!(started_skip.elapsed() < Duration::from_secs(1));
        assert!(!has_marker(&dirs, Marker::InstallAuto));
    }

    #[test]
    fn wait_service_check_respects_part_file_and_clears_marker_on_timeout() {
        use crate::update_state::{has_marker, put_marker, write_state, MachineDirs, Marker};

        let dir = temp_dir("wait-check");
        let dirs = MachineDirs::at(dir.clone());
        std::fs::create_dir_all(dirs.requests()).unwrap();
        std::fs::create_dir_all(dirs.updates()).unwrap();

        let before = MachineState {
            last_check: Some(100),
            last_ok: Some(100),
            ready: None,
            installed: None,
            waiting: None,
        };
        write_state(&dirs, &before).unwrap();

        // While a .part file exists, wait extends past check_timeout until download finishes.
        let part = dirs.updates().join("RustPDF_1.0.1_x64-setup.exe.part");
        std::fs::write(&part, b"partial").unwrap();
        put_marker(&dirs, Marker::Check).unwrap();
        let dirs_bg = dirs.clone();
        let part_bg = part.clone();
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(450));
            crate::update_state::clear_marker(&dirs_bg, Marker::Check);
            let done = MachineState {
                last_check: Some(150),
                last_ok: Some(150),
                ready: Some(sample_release("1.0.1")),
                installed: None,
                waiting: None,
            };
            write_state(&dirs_bg, &done).unwrap();
            let _ = std::fs::remove_file(&part_bg);
        });
        let res = wait_service_check(
            &dirs,
            before.last_check,
            state_file_mtime(&dirs),
            Duration::from_millis(250),
            Duration::from_secs(5),
            Duration::from_millis(20),
            || Ok(()),
        );
        writer.join().unwrap();
        assert_eq!(res, Ok(()));

        // Without .part file, timeout clears Check marker and reports "service" if untouched.
        put_marker(&dirs, Marker::Check).unwrap();
        let timed_out = wait_service_check(
            &dirs,
            Some(150),
            state_file_mtime(&dirs),
            Duration::from_millis(120),
            Duration::from_secs(5),
            Duration::from_millis(20),
            || Ok(()),
        );
        assert_eq!(timed_out, Err("service"));
        assert!(!has_marker(&dirs, Marker::Check));
    }

    #[test]
    fn check_within_aborts_trickle_download_and_keeps_cached() {
        let site = Site::start();
        let dir = temp_dir("trickle-deadline");
        let up = Updater::new(&site.url, dir.clone(), "1.0.0").unwrap();
        let file_101 = site.publish("1.0.1", b"installer-1.0.1");
        assert_eq!(up.check().unwrap().unwrap().version, "1.0.1");

        let body_102 = vec![b'B'; 250];
        let file_102 = site.publish("1.0.2", &body_102);
        let body_clone = body_102.clone();
        site.put_handler(&format!("/{file_102}"), move |stream, stop| {
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body_clone.len()
            );
            let _ = stream.flush();
            for chunk in body_clone.chunks(10) {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                if stream.write_all(chunk).is_err() || stream.flush().is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(40));
            }
        });

        let started = Instant::now();
        let err = up
            .check_within(Duration::from_millis(200))
            .expect_err("trickle past total deadline must time out");
        assert!(matches!(err, UpdateError::Network(_)), "got {err:?}");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "took too long: {:?}",
            started.elapsed()
        );
        // Partial file must be cleaned and cached 1.0.1 must remain usable.
        assert_eq!(installers(&dir), vec![file_101]);
        assert_eq!(up.pending().unwrap().version, "1.0.1");
    }

    #[test]
    fn check_within_aborts_stalled_download_and_busy_lock_within_budget() {
        // 1. Stalled server (headers sent, then stalls with no bytes)
        let site = Site::start();
        let dir = temp_dir("stall-deadline");
        let up = Updater::new(&site.url, dir.clone(), "1.0.0").unwrap();
        let file_101 = site.publish("1.0.1", b"installer-1.0.1");
        assert_eq!(up.check().unwrap().unwrap().version, "1.0.1");

        let file_102 = site.publish("1.0.2", b"installer-1.0.2");
        site.put_handler(&format!("/{file_102}"), move |stream, stop| {
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: 15\r\nConnection: close\r\n\r\n"
            );
            let _ = stream.flush();
            let start = Instant::now();
            while !stop.load(Ordering::SeqCst) && start.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(25));
            }
        });

        let started = Instant::now();
        let err = up
            .check_within(Duration::from_millis(250))
            .expect_err("stalled download must time out");
        assert!(matches!(err, UpdateError::Network(_)), "got {err:?}");
        assert!(started.elapsed() < Duration::from_secs(2), "took {:?}", started.elapsed());
        assert_eq!(installers(&dir), vec![file_101.clone()]);
        assert_eq!(up.pending().unwrap().version, "1.0.1");

        // 2. Lock held past budget -> times out quickly without touching network
        #[cfg(windows)]
        {
            let _held_lock = up.try_lock().unwrap().expect("acquire check.lock");
            let hits_before = site.hits().len();
            let lock_start = Instant::now();
            let lock_err = up
                .check_within(Duration::from_millis(150))
                .expect_err("held lock must time out");
            assert!(matches!(lock_err, UpdateError::Disk(_)), "got {lock_err:?}");
            assert!(lock_start.elapsed() < Duration::from_secs(2));
            assert_eq!(site.hits().len(), hits_before);
        }
    }

    #[test]
    fn self_install_picks_latest_falls_back_on_error_and_drops_withdrawn() {
        // 1. Cached 1.0.1, site has 1.0.2 -> picks 1.0.2
        let site = Site::start();
        let dir = temp_dir("self-latest");
        let up = Updater::new(&site.url, dir.clone(), "1.0.0").unwrap();
        site.publish("1.0.1", b"installer-1.0.1");
        let rel_101 = up.check().unwrap().unwrap();

        site.publish("1.0.2", b"installer-1.0.2");
        let chosen = resolve_self_install_release(&up, Some(rel_101.clone()), Duration::from_secs(5));
        assert_eq!(chosen.as_ref().map(|r| r.version.as_str()), Some("1.0.2"));

        // 2. Cached 1.0.1, site fails (404 on installer) -> falls back to 1.0.1
        let dir2 = temp_dir("self-fallback");
        let up2 = Updater::new(&site.url, dir2.clone(), "1.0.0").unwrap();
        site.publish("1.0.1", b"installer-1.0.1");
        let cached = up2.check().unwrap().unwrap();
        let file_102 = site.publish("1.0.2", b"installer-1.0.2");
        site.routes.lock().unwrap().remove(&format!("/{file_102}"));
        let fallback = resolve_self_install_release(&up2, Some(cached.clone()), Duration::from_secs(5));
        assert_eq!(fallback.as_ref().map(|r| r.version.as_str()), Some("1.0.1"));

        // 3. Site withdraws release (publishes current version 1.0.0) -> returns None
        site.publish("1.0.0", b"same");
        let withdrawn = resolve_self_install_release(&up2, Some(cached), Duration::from_secs(5));
        assert_eq!(withdrawn, None);
        assert_eq!(up2.pending(), None);
    }

    #[test]
    fn self_install_rechecks_unsaved_and_other_windows_after_download() {
        let site = Site::start();
        let dir = temp_dir("self-recheck");
        let up = Updater::new(&site.url, dir.clone(), "1.0.0").unwrap();
        site.publish("1.0.1", b"installer-1.0.1");
        let cached = up.check().unwrap().unwrap();
        site.publish("1.0.2", b"installer-1.0.2");

        // Unsaved changes appear during download -> must return "unsaved" and NOT launch.
        let dirty = AtomicBool::new(false);
        let launched = AtomicBool::new(false);
        let mut resolved_ver = None;
        let err = run_self_install_with(
            &up,
            Some(cached.clone()),
            Duration::from_secs(5),
            || dirty.load(Ordering::SeqCst),
            || false,
            |rel| {
                resolved_ver = rel.map(|r| r.version.clone());
                dirty.store(true, Ordering::SeqCst);
            },
            |_path| {
                launched.store(true, Ordering::SeqCst);
                Ok(())
            },
        );
        assert_eq!(err, Err("unsaved"));
        assert!(!launched.load(Ordering::SeqCst));
        assert_eq!(resolved_ver.as_deref(), Some("1.0.2"));

        // Another window opens during download -> must return "other_windows" and NOT launch.
        let other = AtomicBool::new(false);
        let launched2 = AtomicBool::new(false);
        let err2 = run_self_install_with(
            &up,
            Some(cached.clone()),
            Duration::from_secs(5),
            || false,
            || other.load(Ordering::SeqCst),
            |_| other.store(true, Ordering::SeqCst),
            |_path| {
                launched2.store(true, Ordering::SeqCst);
                Ok(())
            },
        );
        assert_eq!(err2, Err("other_windows"));
        assert!(!launched2.load(Ordering::SeqCst));

        // Clean state -> launches verified 1.0.2 (held open during launch).
        let mut launched_path = None;
        let ok = run_self_install_with(
            &up,
            Some(cached),
            Duration::from_secs(5),
            || false,
            || false,
            |_| {},
            |path| {
                #[cfg(windows)]
                assert!(std::fs::write(path, b"tamper").is_err());
                launched_path = Some(path.to_path_buf());
                Ok(())
            },
        );
        assert_eq!(ok.unwrap().version, "1.0.2");
        assert_eq!(
            launched_path.as_deref().and_then(|p| p.file_name()).and_then(|n| n.to_str()),
            Some("RustPDF_1.0.2_x64-setup.exe")
        );
    }

    #[test]
    fn urgent_before_is_lenient_and_rewrites_ready_json() {
        let h = "a".repeat(64);
        // Missing -> None
        let missing = parse_status(&status_json("1.0.4", "RustPDF_1.0.4_x64-setup.exe", &h, 10)).unwrap();
        assert_eq!(missing.urgent_before, None);

        // Valid -> Some
        let valid_body = format!(
            r#"{{"app": {{"version":"1.0.4","file":"RustPDF_1.0.4_x64-setup.exe","sha256":"{h}","size":10,"urgent_before":"1.0.4"}}}}"#
        );
        let valid = parse_status(valid_body.as_bytes()).unwrap();
        assert_eq!(valid.urgent_before.as_deref(), Some("1.0.4"));

        // Wrong types or malformed versions -> None, without failing status.json
        for raw_val in ["null", "123", "true", "{}", "[]", r#""abc""#, r#""1.2""#, r#""""#, r#""v1.0.4""#] {
            let body = format!(
                r#"{{"app": {{"version":"1.0.4","file":"RustPDF_1.0.4_x64-setup.exe","sha256":"{h}","size":10,"urgent_before":{raw_val}}}}}"#
            );
            let rel = parse_status(body.as_bytes())
                .unwrap_or_else(|e| panic!("urgent_before={raw_val} broke status.json: {e:?}"));
            assert_eq!(rel.urgent_before, None, "raw_val={raw_val}");
        }

        // Pure comparison
        assert!(!is_urgent(None, "1.0.3"));
        assert!(is_urgent(Some("1.0.4"), "1.0.3"));
        assert!(!is_urgent(Some("1.0.3"), "1.0.3"));
        assert!(!is_urgent(Some("1.0.2"), "1.0.3"));
        assert!(!is_urgent(Some("bad"), "1.0.3"));
        assert!(!is_urgent(Some("1.0.4"), "bad"));

        // ready.json written by 1.0.3 (no urgent_before field) is still readable, and changing only
        // urgent_before rewrites ready.json without re-downloading the installer.
        let site = Site::start();
        let body = b"installer-1.0.4";
        let file = site.publish("1.0.4", body);
        let dir = temp_dir("urgent-ready");
        let up = Updater::new(&site.url, dir.clone(), "1.0.3").unwrap();
        let first = up.check().unwrap().unwrap();
        assert_eq!(first.urgent_before, None);

        // Simulate legacy ready.json without urgent_before key at all.
        let legacy_ready = format!(
            r#"{{"version":"1.0.4","file":"{file}","sha256":"{}","size":{}}}"#,
            first.sha256, first.size
        );
        std::fs::write(dir.join(RECORD_FILE), legacy_ready).unwrap();
        assert_eq!(up.pending().unwrap().urgent_before, None);

        // Now site adds urgent_before for the exact same version & installer bytes.
        site.publish_with_urgent("1.0.4", body, Some("1.0.4"));
        let second = up.check().unwrap().unwrap();
        assert_eq!(second.urgent_before.as_deref(), Some("1.0.4"));
        assert_eq!(up.pending().unwrap().urgent_before.as_deref(), Some("1.0.4"));
        assert_eq!(
            site.hits().iter().filter(|p| p.ends_with(".exe")).count(),
            1,
            "installer must not be downloaded a second time when only urgent_before changed"
        );
    }

    #[test]
    fn trial_off_never_requests_status_thu() {
        let site = Site::start();
        site.publish("1.0.4", b"prod-1.0.4");
        site.publish_trial("1.0.5", b"trial-1.0.5", Some("1.0.5"));
        let dir = temp_dir("trial-off");
        let up = Updater::new(&site.url, dir.clone(), "1.0.3").unwrap();

        let rel = up.check().unwrap().unwrap();
        assert_eq!(rel.version, "1.0.4");
        assert_eq!(rel.urgent_before, None);
        assert_eq!(
            site.hits().iter().filter(|p| p.as_str() == "/status-thu.json").count(),
            0
        );
    }

    #[test]
    fn trial_picks_higher_version_both_ways_and_higher_urgent_before() {
        // Trial higher than prod
        let site = Site::start();
        site.publish_with_urgent("1.0.4", b"prod-1.0.4", Some("1.0.4"));
        site.publish_trial("1.0.5", b"trial-1.0.5", Some("1.0.2"));
        let dir1 = temp_dir("trial-higher");
        let up1 = Updater::new(&site.url, dir1.clone(), "1.0.3").unwrap().with_trial(true);
        let rel1 = up1.check().unwrap().unwrap();
        assert_eq!(rel1.version, "1.0.5");
        assert_eq!(rel1.urgent_before.as_deref(), Some("1.0.4"));

        // Prod higher than trial, trial carries higher urgent_before
        site.publish_with_urgent("1.0.6", b"prod-1.0.6", Some("1.0.3"));
        site.publish_trial("1.0.5", b"trial-1.0.5", Some("1.0.5"));
        let dir2 = temp_dir("prod-higher");
        let up2 = Updater::new(&site.url, dir2.clone(), "1.0.3").unwrap().with_trial(true);
        let rel2 = up2.check().unwrap().unwrap();
        assert_eq!(rel2.version, "1.0.6");
        assert_eq!(rel2.urgent_before.as_deref(), Some("1.0.5"));
    }

    #[test]
    fn trial_errors_fall_back_to_prod_and_prod_error_fails_check() {
        // 1. status-thu.json 404 -> prod
        let site = Site::start();
        site.publish("1.0.4", b"prod-1.0.4");
        let dir = temp_dir("trial-404");
        let up = Updater::new(&site.url, dir.clone(), "1.0.3")
            .unwrap()
            .with_trial(true);
        assert_eq!(up.check().unwrap().unwrap().version, "1.0.4");

        // 2. status-thu.json corrupt JSON -> prod
        site.put("/status-thu.json", b"{not-json");
        let dir = temp_dir("trial-bad-json");
        let up2 = Updater::new(&site.url, dir.clone(), "1.0.3")
            .unwrap()
            .with_trial(true);
        assert_eq!(up2.check().unwrap().unwrap().version, "1.0.4");

        // 3. Trial installer bad SHA -> falls back to prod in the same turn
        let trial_file = site.publish_trial("1.0.5", b"trial-1.0.5", Some("1.0.5"));
        site.put(&format!("/{trial_file}"), b"tampered-trial");
        let dir3 = temp_dir("trial-bad-sha");
        let up3 = Updater::new(&site.url, dir3.clone(), "1.0.3")
            .unwrap()
            .with_trial(true);
        let fallback = up3.check().unwrap().unwrap();
        assert_eq!(fallback.version, "1.0.4");
        assert_eq!(fallback.urgent_before, None);
        assert_eq!(installers(&dir3), vec!["RustPDF_1.0.4_x64-setup.exe"]);

        // 4. Trial installer bad SHA when prod is up to date -> Ok(None)
        site.publish("1.0.3", b"prod-1.0.3");
        let dir4 = temp_dir("trial-bad-sha-prod-same");
        let up4 = Updater::new(&site.url, dir4.clone(), "1.0.3")
            .unwrap()
            .with_trial(true);
        assert_eq!(up4.check().unwrap(), None);
        assert!(installers(&dir4).is_empty());

        // 5. status.json fails -> whole check fails even if status-thu.json is good
        site.publish_trial("1.0.5", b"good-trial-1.0.5", None);
        site.routes.lock().unwrap().remove("/status.json");
        let dir = temp_dir("prod-404");
        let up5 = Updater::new(&site.url, dir.clone(), "1.0.3")
            .unwrap()
            .with_trial(true);
        assert!(matches!(up5.check(), Err(UpdateError::Network(_))));

        site.put("/status.json", b"{corrupt");
        assert!(matches!(up5.check(), Err(UpdateError::BadData(_))));
    }

    #[test]
    fn self_mode_waiting_file_follows_check_lifecycle() {
        use crate::update_state::{read_waiting_file, Waiting};

        let dir = temp_dir("self-waiting");
        let rel1 = sample_release("1.0.4");
        let rel2 = sample_release("1.0.5");

        // First successful check with a newer release sets waiting.
        sync_self_waiting(&dir, &Ok(Some(rel1)), "1.0.3", 1_000);
        assert_eq!(
            read_waiting_file(&dir),
            Some(Waiting { since: 1_000, from: "1.0.3".into() })
        );

        // Newer release keeps original timestamp.
        sync_self_waiting(&dir, &Ok(Some(rel2)), "1.0.3", 2_000);
        assert_eq!(
            read_waiting_file(&dir),
            Some(Waiting { since: 1_000, from: "1.0.3".into() })
        );

        // Network/disk error keeps waiting untouched.
        sync_self_waiting(&dir, &Err(UpdateError::Network("offline".into())), "1.0.3", 3_000);
        assert_eq!(
            read_waiting_file(&dir),
            Some(Waiting { since: 1_000, from: "1.0.3".into() })
        );

        // Clock rewind resets to now.
        sync_self_waiting(&dir, &Ok(Some(sample_release("1.0.5"))), "1.0.3", 500);
        assert_eq!(
            read_waiting_file(&dir),
            Some(Waiting { since: 500, from: "1.0.3".into() })
        );

        // Running version change resets to now & new current.
        sync_self_waiting(&dir, &Ok(Some(sample_release("1.0.5"))), "1.0.4", 4_000);
        assert_eq!(
            read_waiting_file(&dir),
            Some(Waiting { since: 4_000, from: "1.0.4".into() })
        );

        // Site withdraws release (Ok(None)) clears waiting.json.
        sync_self_waiting(&dir, &Ok(None), "1.0.4", 5_000);
        assert_eq!(read_waiting_file(&dir), None);
    }

    #[test]
    fn update_info_due_and_quiet_rules_in_service_and_self_mode() {
        use crate::update_state::{InstallOutcome, Waiting};
        const NOW: i64 = 1_700_700_000;
        const WEEK: i64 = 7 * 24 * 60 * 60;

        let base = ServiceInfoOpts {
            enabled: true,
            auto: true,
            reminders: false, // reminders off must NOT suppress `due`
            checking: false,
            installing: false,
            installing_auto: false,
            error: None,
            ready_file_exists: true,
            now: NOW,
        };

        // Ready waiting < 7 days -> due=false, quiet=false
        let early = MachineState {
            last_check: Some(NOW),
            last_ok: Some(NOW),
            ready: Some(sample_release("1.0.4")),
            installed: None,
            waiting: Some(Waiting {
                since: NOW - WEEK + 1,
                from: "1.0.3".into(),
            }),
        };
        let info_early = info_from(&early, "1.0.3", base);
        assert_eq!(info_early.state, "ready");
        assert!(!info_early.due);
        assert!(!info_early.quiet);

        // Ready waiting >= 7 days -> due=true even with reminders=false
        let due_state = MachineState {
            waiting: Some(Waiting {
                since: NOW - WEEK,
                from: "1.0.3".into(),
            }),
            ..early.clone()
        };
        let info_due = info_from(&due_state, "1.0.3", base);
        assert!(info_due.due);
        assert!(!info_due.quiet);

        // Urgent release -> due=true immediately without waiting
        let mut urgent_rel = sample_release("1.0.4");
        urgent_rel.urgent_before = Some("1.0.4".into());
        let urgent_state = MachineState {
            ready: Some(urgent_rel.clone()),
            waiting: None,
            ..early.clone()
        };
        assert!(info_from(&urgent_state, "1.0.3", base).due);

        // Installing: quiet follows installing_auto
        let inst_manual = info_from(
            &early,
            "1.0.3",
            ServiceInfoOpts {
                installing: true,
                installing_auto: false,
                ..base
            },
        );
        assert_eq!(inst_manual.state, "installing");
        assert!(!inst_manual.quiet);

        let inst_auto = info_from(
            &early,
            "1.0.3",
            ServiceInfoOpts {
                installing: true,
                installing_auto: true,
                ..base
            },
        );
        assert_eq!(inst_auto.state, "installing");
        assert!(inst_auto.quiet);

        // Installed: quiet follows outcome.auto
        let installed_auto = MachineState {
            last_check: Some(NOW),
            last_ok: Some(NOW),
            ready: None,
            installed: Some(InstallOutcome {
                at: NOW,
                version: "1.0.4".into(),
                ok: true,
                auto: true,
            }),
            waiting: None,
        };
        let info_inst_auto = info_from(&installed_auto, "1.0.3", base);
        assert_eq!(info_inst_auto.state, "installed");
        assert!(info_inst_auto.quiet);
        assert!(!info_inst_auto.due);

        let mut installed_manual = installed_auto.clone();
        installed_manual.installed.as_mut().unwrap().auto = false;
        assert!(!info_from(&installed_manual, "1.0.3", base).quiet);

        // Self-mode due calculation from waiting.json
        assert!(!self_mode_due(Some(&sample_release("1.0.4")), None, "1.0.3", NOW));
        assert!(self_mode_due(
            Some(&sample_release("1.0.4")),
            Some(&Waiting {
                since: NOW - WEEK,
                from: "1.0.3".into()
            }),
            "1.0.3",
            NOW
        ));
        assert!(self_mode_due(Some(&urgent_rel), None, "1.0.3", NOW));
    }

    #[test]
    fn is_auto_install_due_checks_all_conditions() {
        use crate::update_state::InstallOutcome;
        const NOW: i64 = 1_700_700_000;
        const DAY: i64 = 24 * 60 * 60;

        let ready_state = MachineState {
            last_check: Some(NOW),
            last_ok: Some(NOW - 60),
            ready: Some(sample_release("1.0.4")),
            installed: None,
            waiting: None,
        };
        let base = AutoInstallDueCheck {
            service_mode: true,
            auto_enabled: true,
            state: &ready_state,
            current: "1.0.3",
            installer_verified: true,
            checking: false,
            installing: false,
            auto_install_held: false,
            manual_check: false,
            machine_idle: true,
            window_busy: false,
            now: NOW,
        };
        assert!(is_auto_install_due(&base));

        assert!(!is_auto_install_due(&AutoInstallDueCheck { service_mode: false, ..base }));
        assert!(!is_auto_install_due(&AutoInstallDueCheck { auto_enabled: false, ..base }));
        assert!(!is_auto_install_due(&AutoInstallDueCheck { installer_verified: false, ..base }));
        assert!(!is_auto_install_due(&AutoInstallDueCheck { checking: true, ..base }));
        assert!(!is_auto_install_due(&AutoInstallDueCheck { installing: true, ..base }));
        assert!(!is_auto_install_due(&AutoInstallDueCheck { auto_install_held: true, ..base }));
        assert!(!is_auto_install_due(&AutoInstallDueCheck { manual_check: true, ..base }));
        assert!(!is_auto_install_due(&AutoInstallDueCheck { machine_idle: false, ..base }));
        assert!(!is_auto_install_due(&AutoInstallDueCheck { window_busy: true, ..base }));
        assert!(!is_auto_install_due(&AutoInstallDueCheck { current: "1.0.4", ..base }));

        // Stale last_ok (> 24h) -> false
        let stale_ok = MachineState {
            last_ok: Some(NOW - DAY - 1),
            ..ready_state.clone()
        };
        assert!(!is_auto_install_due(&AutoInstallDueCheck { state: &stale_ok, ..base }));

        // Failed install for same version within 24h -> false; different version -> true
        let recent_fail = MachineState {
            installed: Some(InstallOutcome {
                at: NOW - 60,
                version: "1.0.4".into(),
                ok: false,
                auto: true,
            }),
            ..ready_state.clone()
        };
        assert!(!is_auto_install_due(&AutoInstallDueCheck { state: &recent_fail, ..base }));
        let other_fail = MachineState {
            installed: Some(InstallOutcome {
                at: NOW - 60,
                version: "1.0.3".into(),
                ok: false,
                auto: true,
            }),
            ..ready_state.clone()
        };
        assert!(is_auto_install_due(&AutoInstallDueCheck { state: &other_fail, ..base }));

        // Already installed newer version -> false
        let already_installed = MachineState {
            installed: Some(InstallOutcome {
                at: NOW - 10,
                version: "1.0.4".into(),
                ok: true,
                auto: true,
            }),
            ..ready_state.clone()
        };
        assert!(!is_auto_install_due(&AutoInstallDueCheck { state: &already_installed, ..base }));
    }

    #[test]
    fn take_update_notice_in_returns_once_filters_and_handles_write_failure() {
        use crate::update_state::InstallOutcome;
        use std::sync::{Arc, Barrier};

        let dir = temp_dir("notice");
        let mutex = format!(r"Local\RustPDF_TestNotice_{}", uuid::Uuid::new_v4());
        let auto_ok = MachineState {
            installed: Some(InstallOutcome {
                at: 1_700_000_000,
                version: "1.0.4".into(),
                ok: true,
                auto: true,
            }),
            ..MachineState::default()
        };

        // Manual install (auto=false) -> None
        let mut manual = auto_ok.clone();
        manual.installed.as_mut().unwrap().auto = false;
        assert_eq!(take_update_notice_in(&dir, &manual, "1.0.4", &mutex), None);

        // Failed install (ok=false) -> None
        let mut failed = auto_ok.clone();
        failed.installed.as_mut().unwrap().ok = false;
        assert_eq!(take_update_notice_in(&dir, &failed, "1.0.4", &mutex), None);

        // Version mismatch -> None
        assert_eq!(take_update_notice_in(&dir, &auto_ok, "1.0.3", &mutex), None);

        // Two windows calling simultaneously: exactly one receives Some("1.0.4").
        let barrier = Arc::new(Barrier::new(2));
        let threads: Vec<_> = (0..2)
            .map(|_| {
                let d = dir.clone();
                let s = auto_ok.clone();
                let m = mutex.clone();
                let b = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    b.wait();
                    take_update_notice_in(&d, &s, "1.0.4", &m)
                })
            })
            .collect();
        let results: Vec<Option<String>> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(
            results.iter().filter(|r| r.as_deref() == Some("1.0.4")).count(),
            1,
            "expected exactly one winner, got {results:?}"
        );
        // Calling again returns None.
        assert_eq!(take_update_notice_in(&dir, &auto_ok, "1.0.4", &mutex), None);

        // Next auto-installed version returns once again.
        let next_auto = MachineState {
            installed: Some(InstallOutcome {
                at: 1_700_000_100,
                version: "1.0.5".into(),
                ok: true,
                auto: true,
            }),
            ..MachineState::default()
        };
        assert_eq!(
            take_update_notice_in(&dir, &next_auto, "1.0.5", &mutex),
            Some("1.0.5".to_string())
        );
        assert_eq!(take_update_notice_in(&dir, &next_auto, "1.0.5", &mutex), None);

        // Cannot write notice file (app_data path is an existing plain file) -> returns None.
        let blocked = temp_dir("notice-unwritable");
        let bad_dir = blocked.join("not-a-dir");
        std::fs::write(&bad_dir, b"blocker").unwrap();
        assert_eq!(take_update_notice_in(&bad_dir, &auto_ok, "1.0.4", &mutex), None);
    }

    #[cfg(windows)]
    #[test]
    fn for_each_process_sees_current_process() {
        let own_pid = std::process::id();
        let mut saw_self = false;
        let ok = for_each_process(|pid, _| {
            if pid == own_pid {
                saw_self = true;
                return true;
            }
            false
        });
        assert!(ok);
        assert!(saw_self);
    }
}
