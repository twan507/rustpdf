//! Machine-wide update service (`rustpdf.exe update-service`), run as SYSTEM by Task Scheduler.

use crate::update_state::{
    clear_marker, has_marker, is_confirmed_recently, is_plain_file as meta_is_plain_file,
    is_retry_blocked, is_trusted_dir, observe_waiting, read_state, write_state, InstallOutcome,
    MachineDirs, MachineState, Marker, REMINDER_TASK,
};
use crate::updater::{parse_version, Release, UpdateError, Updater, UPDATE_URL};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MAX_INSTALL_REQUEST_SKEW_SECS: u64 = 10 * 60;
const INSTALL_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const VERSION_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_LOG_BYTES: usize = 256 * 1024;
const MAX_VERSION_STDOUT_BYTES: u64 = 4096;

pub struct ServiceOpts {
    pub dirs: MachineDirs,
    pub base_url: String,
    pub install_dir: PathBuf,
    pub current: String,
    pub now: i64,
    pub trusted: fn(&Path) -> bool,
    pub app_open: fn(&Path) -> bool,
    pub install_check_timeout: Duration,
}

pub trait Installer {
    fn install(&self, setup: &Path, version: &str) -> bool;
    fn works(&self) -> bool;
}

pub struct NsisInstaller {
    pub install_dir: PathBuf,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Report {
    pub remind: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ServiceError {
    UntrustedDir(PathBuf),
    Disk(String),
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

fn wait_with_timeout(child: &mut Child, timeout: Duration) -> Option<ExitStatus> {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => return None,
        }
    }
}

impl NsisInstaller {
    fn query_version(&self) -> Option<String> {
        let exe = self.install_dir.join("rustpdf.exe");
        let mut ver_cmd = hidden_cmd(Command::new(exe));
        ver_cmd
            .arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut ver_child = ver_cmd.spawn().ok()?;
        let reader = ver_child.stdout.take().map(|stdout| {
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let _ = stdout.take(MAX_VERSION_STDOUT_BYTES).read_to_end(&mut buf);
                buf
            })
        });
        let ver_status = match wait_with_timeout(&mut ver_child, VERSION_TIMEOUT) {
            Some(status) => status,
            None => {
                if let Some(handle) = reader {
                    let _ = handle.join();
                }
                return None;
            }
        };
        let stdout = reader
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default();
        if !ver_status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&stdout);
        let ver = text.trim().strip_prefix("rustpdf ")?;
        parse_version(ver)?;
        Some(ver.to_string())
    }
}

impl Installer for NsisInstaller {
    fn install(&self, setup: &Path, version: &str) -> bool {
        let mut cmd = hidden_cmd(Command::new(setup));
        cmd.args(["/S", "/UPDATE"])
            .env("RUSTPDF_KEEP_RUNNING", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let Ok(mut child) = cmd.spawn() else {
            return false;
        };
        let Some(status) = wait_with_timeout(&mut child, INSTALL_TIMEOUT) else {
            return false;
        };
        status.success() && self.query_version().as_deref() == Some(version)
    }

    fn works(&self) -> bool {
        self.query_version().is_some()
    }
}

fn is_plain_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta_is_plain_file(&meta))
}

/// Removes `rustpdf.exe.old*` and `bin\*.dll.old*` once `rustpdf.exe` is in place;
/// files still held open by running processes are skipped until a later run.
pub fn clean_replaced(install_dir: &Path) {
    let exe_path = install_dir.join("rustpdf.exe");
    if !is_plain_file(&exe_path) {
        return;
    }

    if let Ok(entries) = fs::read_dir(install_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !is_plain_file(&path) {
                continue;
            }
            let lower = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if lower.starts_with("rustpdf.exe.old") {
                let _ = fs::remove_file(&path);
            }
        }
    }

    let bin_dir = install_dir.join("bin");
    if let Ok(entries) = fs::read_dir(&bin_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !is_plain_file(&path) {
                continue;
            }
            let lower = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if let Some(pos) = lower.find(".dll.old") {
                if pos > 0 {
                    let _ = fs::remove_file(&path);
                }
            }
        }
    }
}

fn backup_rank(path: &Path, suffix: &str) -> (SystemTime, u64, String) {
    let mtime = fs::symlink_metadata(path)
        .and_then(|m| m.modified())
        .unwrap_or(UNIX_EPOCH);
    let num = suffix.parse::<u64>().unwrap_or(0);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    (mtime, num, name)
}

fn replace_from_backup(backup: &Path, target: &Path, overwrite_existing: bool) -> bool {
    if fs::rename(backup, target).is_ok() {
        return true;
    }
    if overwrite_existing && target.exists() && fs::remove_file(target).is_ok() {
        return fs::rename(backup, target).is_ok();
    }
    false
}

fn restore_entries(install_dir: &Path, overwrite_existing: bool) {
    let exe_target = install_dir.join("rustpdf.exe");
    if overwrite_existing || !exe_target.exists() {
        if let Ok(entries) = fs::read_dir(install_dir) {
            let mut backups: Vec<((SystemTime, u64, String), PathBuf)> = entries
                .flatten()
                .filter_map(|entry| {
                    let path = entry.path();
                    if !is_plain_file(&path) {
                        return None;
                    }
                    let lower = entry.file_name().to_string_lossy().to_ascii_lowercase();
                    let suffix = lower.strip_prefix("rustpdf.exe.old")?;
                    Some((backup_rank(&path, suffix), path))
                })
                .collect();
            backups.sort_by(|a, b| b.0.cmp(&a.0));
            for (_, backup) in backups {
                if replace_from_backup(&backup, &exe_target, overwrite_existing) {
                    break;
                }
            }
        }
    }

    let bin_dir = install_dir.join("bin");
    if let Ok(entries) = fs::read_dir(&bin_dir) {
        let mut grouped: HashMap<String, (String, Vec<((SystemTime, u64, String), PathBuf)>)> =
            HashMap::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if !is_plain_file(&path) {
                continue;
            }
            let orig_name = entry.file_name().to_string_lossy().into_owned();
            let lower = orig_name.to_ascii_lowercase();
            let Some(pos) = lower.find(".dll.old") else {
                continue;
            };
            if pos == 0 {
                continue;
            }
            let base_len = pos + ".dll".len();
            let base_name = orig_name[..base_len].to_string();
            let key = lower[..base_len].to_string();
            let suffix = &lower[pos + ".dll.old".len()..];
            let rank = backup_rank(&path, suffix);
            grouped
                .entry(key)
                .or_insert_with(|| (base_name, Vec::new()))
                .1
                .push((rank, path));
        }

        for (_, (base_name, mut backups)) in grouped {
            let target = bin_dir.join(&base_name);
            if !overwrite_existing && target.exists() {
                continue;
            }
            backups.sort_by(|a, b| b.0.cmp(&a.0));
            for (_, backup) in backups {
                if replace_from_backup(&backup, &target, overwrite_existing) {
                    break;
                }
            }
        }
    }
}

/// Restores `rustpdf.exe` or any missing `bin\*.dll` from its newest `.old*` backup.
pub fn restore_missing(install_dir: &Path) {
    restore_entries(install_dir, false);
}

/// Replaces `rustpdf.exe` and every `bin\*.dll` that has a `.old*` backup with its newest backup,
/// removing the broken current file.
pub fn restore_all(install_dir: &Path) {
    restore_entries(install_dir, true);
}

fn error_kind_label(e: &UpdateError) -> &'static str {
    match e {
        UpdateError::Network(_) => "network",
        UpdateError::BadData(_) => "bad_data",
        UpdateError::Disk(_) => "disk",
    }
}

fn append_log(dirs: &MachineDirs, now: i64, event: &str) {
    let log_path = dirs.root().join("update.log");
    if fs::symlink_metadata(&log_path).is_ok() && !is_plain_file(&log_path) {
        return;
    }
    let clean: String = event
        .chars()
        .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
        .collect();
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&log_path) {
        let _ = writeln!(f, "[{now}] {clean}");
    }

    let Ok(meta) = fs::symlink_metadata(&log_path) else {
        return;
    };
    if (meta.len() as usize) <= MAX_LOG_BYTES {
        return;
    }
    let Ok(bytes) = fs::read(&log_path) else {
        return;
    };
    let half = bytes.len() / 2;
    let slice = &bytes[half..];
    let trimmed = match slice.iter().position(|&b| b == b'\n') {
        Some(pos) if pos + 1 < slice.len() => &slice[pos + 1..],
        _ => slice,
    };
    let tmp = dirs.root().join(format!(
        "update.log.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let write_ok = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .and_then(|mut f| f.write_all(trimmed))
        .is_ok();
    if write_ok {
        if fs::rename(&tmp, &log_path).is_err() {
            let _ = fs::remove_file(&tmp);
        }
    } else {
        let _ = fs::remove_file(&tmp);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProcessInfo {
    pid: u32,
    name: String,
    image_path: Option<PathBuf>,
}

/// Pure decision function for whether any other `rustpdf.exe*` process is running from
/// `install_dir`. Treats snapshot failure or an unreadable image path as open.
fn is_app_process_open(processes: Option<&[ProcessInfo]>, own_pid: u32, install_dir: &Path) -> bool {
    let Some(list) = processes else {
        return true;
    };
    let target_dir = crate::updater::normalize_dir_key(install_dir);
    for proc_info in list {
        if proc_info.pid == own_pid {
            continue;
        }
        if !proc_info
            .name
            .to_ascii_lowercase()
            .starts_with("rustpdf.exe")
        {
            continue;
        }
        let Some(ref path) = proc_info.image_path else {
            return true;
        };
        let Some(parent) = path.parent() else {
            return true;
        };
        if crate::updater::normalize_dir_key(parent) == target_dir {
            return true;
        }
    }
    false
}

#[cfg(windows)]
fn query_process_image_path(pid: u32) -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows::core::PWSTR;
    use windows::Win32::Foundation::{CloseHandle, ERROR_INSUFFICIENT_BUFFER};
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };

    // SAFETY: `handle` is closed before returning; `buf` holds at least `size` u16 elements.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut cap: usize = 1024;
        let result = loop {
            let mut buf = vec![0u16; cap];
            let mut size = buf.len() as u32;
            match QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut size,
            ) {
                Ok(()) if size > 0 => {
                    buf.truncate(size as usize);
                    break Some(PathBuf::from(OsString::from_wide(&buf)));
                }
                Err(e) if e.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult() && cap < 32_768 => {
                    cap *= 2;
                }
                _ => break None,
            }
        };
        let _ = CloseHandle(handle);
        result
    }
}

#[cfg(windows)]
fn app_running_in(install_dir: &Path) -> bool {
    let own_pid = std::process::id();
    let target_dir = fs::canonicalize(install_dir).unwrap_or_else(|_| install_dir.to_path_buf());
    let mut matches = Vec::new();
    let ok = crate::updater::for_each_process(|pid, name| {
        if pid != own_pid && name.to_ascii_lowercase().starts_with("rustpdf.exe") {
            let image_path = query_process_image_path(pid).map(|p| {
                p.parent()
                    .and_then(|parent| fs::canonicalize(parent).ok())
                    .map(|canon_parent| canon_parent.join(p.file_name().unwrap_or_default()))
                    .unwrap_or(p)
            });
            matches.push(ProcessInfo {
                pid,
                name: name.to_string(),
                image_path,
            });
        }
        false
    });
    if !ok {
        return is_app_process_open(None, own_pid, &target_dir);
    }
    is_app_process_open(Some(&matches), own_pid, &target_dir)
}

#[cfg(not(windows))]
fn app_running_in(_install_dir: &Path) -> bool {
    true
}

fn drop_stale_install_marker(dirs: &MachineDirs, marker: Marker, now: i64) {
    if !has_marker(dirs, marker) {
        return;
    }
    let name = marker.file_name();
    let path = dirs.requests().join(name);
    let mtime_secs = fs::symlink_metadata(&path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64);
    let stale = match mtime_secs {
        Some(ts) => now.abs_diff(ts) > MAX_INSTALL_REQUEST_SKEW_SECS,
        None => true,
    };
    if stale {
        clear_marker(dirs, marker);
        append_log(dirs, now, &format!("dropped stale {name} request"));
    }
}

#[allow(clippy::too_many_arguments)]
fn run_install(
    opts: &ServiceOpts,
    updater: &Updater,
    installer: &dyn Installer,
    state: &mut MachineState,
    ready: &mut Option<Release>,
    rel: &Release,
    auto: bool,
    update_last_check: bool,
    clear_markers: bool,
) -> Result<(), ServiceError> {
    match updater.open_verified(rel) {
        Ok((setup_path, held_file)) => {
            let ok = installer.install(&setup_path, &rel.version);
            drop(held_file);
            state.installed = Some(InstallOutcome {
                at: opts.now,
                version: rel.version.clone(),
                ok,
                auto,
            });
            if ok {
                *ready = None;
                state.ready = None;
                state.waiting = None;
                updater.clear_pending();
                let msg = if auto {
                    format!("auto-installed {}", rel.version)
                } else {
                    format!("installed {}", rel.version)
                };
                append_log(&opts.dirs, opts.now, &msg);
            } else {
                restore_missing(&opts.install_dir);
                if !installer.works() {
                    restore_all(&opts.install_dir);
                }
                let msg = if auto {
                    format!("auto install failed {}", rel.version)
                } else {
                    format!("install failed {}", rel.version)
                };
                append_log(&opts.dirs, opts.now, &msg);
            }
        }
        Err(e) => {
            state.installed = Some(InstallOutcome {
                at: opts.now,
                version: rel.version.clone(),
                ok: false,
                auto,
            });
            *ready = None;
            state.ready = None;
            updater.clear_pending();
            append_log(
                &opts.dirs,
                opts.now,
                &format!("verify failed: {}", error_kind_label(&e)),
            );
        }
    }
    if update_last_check {
        state.last_check = Some(opts.now);
    }
    write_state(&opts.dirs, state).map_err(|e| ServiceError::Disk(e.to_string()))?;
    if clear_markers {
        clear_marker(&opts.dirs, Marker::Install);
        clear_marker(&opts.dirs, Marker::InstallAuto);
    }
    Ok(())
}

pub fn run_once(opts: &ServiceOpts, installer: &dyn Installer) -> Result<Report, ServiceError> {
    for dir in [
        opts.dirs.root().to_path_buf(),
        opts.dirs.updates(),
        opts.dirs.requests(),
    ] {
        if !(opts.trusted)(&dir) {
            return Err(ServiceError::UntrustedDir(dir));
        }
    }

    clean_replaced(&opts.install_dir);

    let trial = is_plain_file(&opts.dirs.root().join("kenh-thu"));
    let Some(updater) =
        Updater::new(&opts.base_url, opts.dirs.updates(), &opts.current).map(|u| u.with_trial(trial))
    else {
        append_log(&opts.dirs, opts.now, "invalid update url");
        return Ok(Report { remind: false });
    };

    let mut state = read_state(&opts.dirs);
    let mut ready = updater.pending();
    drop_stale_install_marker(&opts.dirs, Marker::Install, opts.now);
    drop_stale_install_marker(&opts.dirs, Marker::InstallAuto, opts.now);
    let mut state_dirty = state.ready != ready;
    state.ready = ready.clone();

    let manual_install_at_start = has_marker(&opts.dirs, Marker::Install);
    let auto_install_at_start = has_marker(&opts.dirs, Marker::InstallAuto);
    let manual_check = has_marker(&opts.dirs, Marker::Check);
    let auto_off = has_marker(&opts.dirs, Marker::AutoOff);
    let mut checked = false;

    if !auto_off || manual_check || manual_install_at_start {
        if manual_check {
            clear_marker(&opts.dirs, Marker::Check);
        }
        let check_res = if manual_install_at_start || (auto_install_at_start && !auto_off) {
            updater.check_within(opts.install_check_timeout)
        } else {
            updater.check()
        };
        checked = true;
        match check_res {
            Ok(found) => {
                state.last_ok = Some(opts.now);
                ready = found;
                state.ready = ready.clone();
                match &ready {
                    Some(rel) => {
                        state.waiting = Some(observe_waiting(
                            state.waiting.as_ref(),
                            &opts.current,
                            opts.now,
                        ));
                        append_log(&opts.dirs, opts.now, &format!("ready {}", rel.version))
                    }
                    None => {
                        state.waiting = None;
                        append_log(&opts.dirs, opts.now, "up to date")
                    }
                }
            }
            Err(e) => {
                append_log(
                    &opts.dirs,
                    opts.now,
                    &format!("check failed: {}", error_kind_label(&e)),
                );
            }
        }
        if has_marker(&opts.dirs, Marker::Install) || has_marker(&opts.dirs, Marker::InstallAuto) {
            // Publish the updated `ready` version for the UI immediately while keeping `last_check`
            // unchanged until the install outcome is written, so `wait_service_install` does not
            // mistake this intermediate state write for a finished turn.
            if ready.is_some() {
                write_state(&opts.dirs, &state).map_err(|e| ServiceError::Disk(e.to_string()))?;
                state_dirty = false;
            }
        } else {
            state.last_check = Some(opts.now);
            write_state(&opts.dirs, &state).map_err(|e| ServiceError::Disk(e.to_string()))?;
            state_dirty = false;
        }
    }

    let has_manual = has_marker(&opts.dirs, Marker::Install);
    let has_auto_req = has_marker(&opts.dirs, Marker::InstallAuto);
    let auto_off_now = has_marker(&opts.dirs, Marker::AutoOff);
    let mut attempted_manual_install = false;

    if has_manual {
        if let Some(rel) = ready.clone() {
            attempted_manual_install = true;
            run_install(
                opts,
                &updater,
                installer,
                &mut state,
                &mut ready,
                &rel,
                false,
                checked,
                true,
            )?;
            state_dirty = false;
        } else {
            append_log(
                &opts.dirs,
                opts.now,
                "install requested without ready release",
            );
            if checked {
                state.last_check = Some(opts.now);
            }
            write_state(&opts.dirs, &state).map_err(|e| ServiceError::Disk(e.to_string()))?;
            clear_marker(&opts.dirs, Marker::Install);
            clear_marker(&opts.dirs, Marker::InstallAuto);
            state_dirty = false;
        }
    } else if has_auto_req {
        let skip_reason = if auto_off_now {
            Some("auto install skipped: auto off")
        } else if let Some(ref rel) = ready {
            if !is_confirmed_recently(state.last_ok, opts.now) {
                Some("auto install skipped: not confirmed")
            } else if is_retry_blocked(state.installed.as_ref(), &rel.version, opts.now) {
                Some("auto install skipped: retry later")
            } else {
                None
            }
        } else {
            Some("auto install requested without ready release")
        };

        if let Some(reason) = skip_reason {
            append_log(&opts.dirs, opts.now, reason);
            state.last_check = Some(opts.now);
            write_state(&opts.dirs, &state).map_err(|e| ServiceError::Disk(e.to_string()))?;
            clear_marker(&opts.dirs, Marker::InstallAuto);
            state_dirty = false;
        } else if let Some(rel) = ready.clone() {
            run_install(
                opts,
                &updater,
                installer,
                &mut state,
                &mut ready,
                &rel,
                true,
                true,
                true,
            )?;
            state_dirty = false;
        }
    } else if let Some(rel) = ready.clone() {
        if auto_off_now {
            append_log(&opts.dirs, opts.now, "auto install skipped: auto off");
        } else if !is_confirmed_recently(state.last_ok, opts.now) {
            append_log(&opts.dirs, opts.now, "auto install skipped: not confirmed");
        } else if is_retry_blocked(state.installed.as_ref(), &rel.version, opts.now) {
            append_log(&opts.dirs, opts.now, "auto install skipped: retry later");
        } else if (opts.app_open)(&opts.install_dir) {
            append_log(&opts.dirs, opts.now, "auto install skipped: app open");
        } else {
            run_install(
                opts,
                &updater,
                installer,
                &mut state,
                &mut ready,
                &rel,
                true,
                checked,
                false,
            )?;
            state_dirty = false;
        }
    }

    if state_dirty {
        write_state(&opts.dirs, &state).map_err(|e| ServiceError::Disk(e.to_string()))?;
    }

    Ok(Report {
        remind: ready.is_some() && !attempted_manual_install,
    })
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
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

fn trigger_reminder_task() {
    let Some(exe) = schtasks_exe() else {
        return;
    };
    let _ = hidden_cmd(Command::new(exe))
        .args(["/run", "/tn", REMINDER_TASK])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Entry point for `rustpdf.exe update-service`.
/// Exit codes: `0` done, `3` untrusted directory, `4` disk error.
pub fn main_service() -> i32 {
    let Some(base_url) = UPDATE_URL else {
        return 0;
    };
    let Some(dirs) = MachineDirs::system() else {
        return 3;
    };
    let Ok(exe) = std::env::current_exe() else {
        return 4;
    };
    let Some(install_dir) = exe.parent().map(Path::to_path_buf) else {
        return 4;
    };
    let opts = ServiceOpts {
        dirs,
        base_url: base_url.to_string(),
        install_dir: install_dir.clone(),
        current: env!("CARGO_PKG_VERSION").to_string(),
        now: unix_now(),
        trusted: is_trusted_dir,
        app_open: app_running_in,
        install_check_timeout: crate::updater::INSTALL_CHECK_TIMEOUT,
    };
    let installer = NsisInstaller { install_dir };
    match run_once(&opts, &installer) {
        Ok(report) => {
            if report.remind {
                trigger_reminder_task();
            }
            0
        }
        Err(ServiceError::UntrustedDir(_)) => 3,
        Err(ServiceError::Disk(_)) => 4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_site::Site;
    use crate::update_state::{has_marker, put_marker, read_state, Marker};
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    struct TempEnv {
        base: PathBuf,
        dirs: MachineDirs,
        install_dir: PathBuf,
    }

    impl TempEnv {
        fn new(name: &str) -> Self {
            let base = std::env::temp_dir()
                .join(format!("rustpdf-svc-{name}-{}", uuid::Uuid::new_v4()));
            let root = base.join("data");
            let dirs = MachineDirs::at(root);
            let install_dir = base.join("app");
            fs::create_dir_all(dirs.updates()).unwrap();
            fs::create_dir_all(dirs.requests()).unwrap();
            fs::create_dir_all(install_dir.join("bin")).unwrap();
            fs::write(install_dir.join("rustpdf.exe"), b"old-app-exe").unwrap();
            fs::write(install_dir.join("bin").join("pdfium.dll"), b"old-pdfium").unwrap();
            Self {
                base,
                dirs,
                install_dir,
            }
        }

        fn opts(&self, base_url: &str, now: i64) -> ServiceOpts {
            ServiceOpts {
                dirs: self.dirs.clone(),
                base_url: base_url.to_string(),
                install_dir: self.install_dir.clone(),
                current: "1.0.0".to_string(),
                now,
                trusted: |_| true,
                app_open: |_| true,
                install_check_timeout: crate::updater::INSTALL_CHECK_TIMEOUT,
            }
        }
    }

    impl Drop for TempEnv {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.base);
        }
    }

    struct FakeInstaller {
        calls: AtomicUsize,
        action: Mutex<Box<dyn FnMut(&Path, &str) -> bool + Send>>,
        works_fn: Mutex<Box<dyn FnMut() -> bool + Send>>,
    }

    impl FakeInstaller {
        fn returning(ok: bool) -> Self {
            Self::with_fn(move |_, _| ok)
        }

        fn with_fn<F: FnMut(&Path, &str) -> bool + Send + 'static>(f: F) -> Self {
            Self::with_hooks(f, || true)
        }

        fn with_hooks<
            F: FnMut(&Path, &str) -> bool + Send + 'static,
            W: FnMut() -> bool + Send + 'static,
        >(
            f: F,
            w: W,
        ) -> Self {
            Self {
                calls: AtomicUsize::new(0),
                action: Mutex::new(Box::new(f)),
                works_fn: Mutex::new(Box::new(w)),
            }
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    impl Installer for FakeInstaller {
        fn install(&self, setup: &Path, version: &str) -> bool {
            self.calls.fetch_add(1, Ordering::SeqCst);
            (self.action.lock().unwrap())(setup, version)
        }

        fn works(&self) -> bool {
            (self.works_fn.lock().unwrap())()
        }
    }

    fn exes_in(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .filter(|n| n.ends_with(".exe"))
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn downloads_and_asks_to_remind() {
        let env = TempEnv::new("download");
        let site = Site::start();
        site.publish("1.0.1", b"installer-1.0.1");
        let installer = FakeInstaller::returning(true);

        let report = run_once(&env.opts(&site.url, 1_700_000_100), &installer).unwrap();
        assert_eq!(report, Report { remind: true });
        assert_eq!(installer.calls(), 0);

        let state = read_state(&env.dirs);
        assert_eq!(state.ready.as_ref().map(|r| r.version.as_str()), Some("1.0.1"));
        assert_eq!(state.last_ok, Some(1_700_000_100));
        assert_eq!(state.last_check, Some(1_700_000_100));
        assert!(state.installed.is_none());
    }

    #[test]
    fn installs_only_on_request_without_network() {
        let env = TempEnv::new("install-offline");
        let site = Site::start();
        site.publish("1.0.1", b"installer-1.0.1");
        let url = site.url.clone();
        let now = unix_now();
        let noop = FakeInstaller::returning(true);

        run_once(&env.opts(&url, now - 60), &noop).unwrap();
        assert_eq!(noop.calls(), 0);

        // Shut down the server completely before requesting install.
        site.stop();
        put_marker(&env.dirs, Marker::Install).unwrap();

        let installer = FakeInstaller::returning(true);
        let report = run_once(&env.opts(&url, now), &installer).unwrap();
        assert_eq!(report, Report { remind: false });
        assert_eq!(installer.calls(), 1);
        assert!(!has_marker(&env.dirs, Marker::Install));
        assert!(exes_in(&env.dirs.updates()).is_empty());

        let state = read_state(&env.dirs);
        assert_eq!(state.ready, None);
        let outcome = state.installed.expect("installed outcome");
        assert!(outcome.ok);
        assert_eq!(outcome.version, "1.0.1");
        assert_eq!(outcome.at, now);
    }

    #[test]
    fn failed_install_keeps_app_and_installer() {
        let env = TempEnv::new("failed-install");
        let site = Site::start();
        site.publish("1.0.1", b"installer-1.0.1");
        let now = unix_now();
        let noop = FakeInstaller::returning(true);
        run_once(&env.opts(&site.url, now - 60), &noop).unwrap();

        put_marker(&env.dirs, Marker::Install).unwrap();
        let install_dir = env.install_dir.clone();
        let broken = FakeInstaller::with_fn(move |_setup, _version| {
            fs::rename(
                install_dir.join("rustpdf.exe"),
                install_dir.join("rustpdf.exe.old1"),
            )
            .unwrap();
            fs::rename(
                install_dir.join("bin").join("pdfium.dll"),
                install_dir.join("bin").join("pdfium.dll.old1"),
            )
            .unwrap();
            false
        });

        let report = run_once(&env.opts(&site.url, now), &broken).unwrap();
        assert_eq!(report, Report { remind: false });
        assert_eq!(broken.calls(), 1);

        // Original app and DLL are restored from .old1.
        assert_eq!(
            fs::read(env.install_dir.join("rustpdf.exe")).unwrap(),
            b"old-app-exe"
        );
        assert_eq!(
            fs::read(env.install_dir.join("bin").join("pdfium.dll")).unwrap(),
            b"old-pdfium"
        );

        let state = read_state(&env.dirs);
        let outcome = state.installed.expect("installed outcome");
        assert!(!outcome.ok);
        assert_eq!(outcome.version, "1.0.1");
        assert_eq!(state.ready.as_ref().map(|r| r.version.as_str()), Some("1.0.1"));
        assert!(!exes_in(&env.dirs.updates()).is_empty());
    }

    #[test]
    fn broken_new_version_is_rolled_back() {
        let env = TempEnv::new("broken-rollback");
        let site = Site::start();
        site.publish("1.0.1", b"installer-1.0.1");
        let now = unix_now();
        let noop = FakeInstaller::returning(true);
        run_once(&env.opts(&site.url, now - 60), &noop).unwrap();

        put_marker(&env.dirs, Marker::Install).unwrap();
        let install_dir = env.install_dir.clone();
        let works_dir = env.install_dir.clone();
        let broken = FakeInstaller::with_hooks(
            move |_setup, _version| {
                fs::rename(
                    install_dir.join("rustpdf.exe"),
                    install_dir.join("rustpdf.exe.old1"),
                )
                .unwrap();
                fs::rename(
                    install_dir.join("bin").join("pdfium.dll"),
                    install_dir.join("bin").join("pdfium.dll.old1"),
                )
                .unwrap();
                fs::write(install_dir.join("rustpdf.exe"), b"broken").unwrap();
                fs::write(install_dir.join("bin").join("pdfium.dll"), b"broken").unwrap();
                false
            },
            move || fs::read(works_dir.join("rustpdf.exe")).ok().as_deref() != Some(b"broken"),
        );

        let report = run_once(&env.opts(&site.url, now), &broken).unwrap();
        assert_eq!(report, Report { remind: false });
        assert_eq!(broken.calls(), 1);

        // Both exe and DLL are rolled back to their previous contents, with no .old1 left.
        assert_eq!(
            fs::read(env.install_dir.join("rustpdf.exe")).unwrap(),
            b"old-app-exe"
        );
        assert_eq!(
            fs::read(env.install_dir.join("bin").join("pdfium.dll")).unwrap(),
            b"old-pdfium"
        );
        assert!(!env.install_dir.join("rustpdf.exe.old1").exists());
        assert!(!env.install_dir.join("bin").join("pdfium.dll.old1").exists());

        let state = read_state(&env.dirs);
        let outcome = state.installed.expect("installed outcome");
        assert!(!outcome.ok);
        assert_eq!(state.ready.as_ref().map(|r| r.version.as_str()), Some("1.0.1"));
    }

    #[test]
    fn stale_install_request_is_dropped() {
        let env = TempEnv::new("stale-install");
        let site = Site::start();
        site.publish("1.0.1", b"installer-1.0.1");
        let now = unix_now();
        let noop = FakeInstaller::returning(true);
        run_once(&env.opts(&site.url, now - 60), &noop).unwrap();

        // Install marker modified 11 minutes in the past must be dropped without installing.
        put_marker(&env.dirs, Marker::Install).unwrap();
        let marker_path = env.dirs.requests().join("install");
        let stale_time = SystemTime::now() - Duration::from_secs(11 * 60);
        fs::OpenOptions::new()
            .write(true)
            .open(&marker_path)
            .unwrap()
            .set_modified(stale_time)
            .unwrap();

        let installer = FakeInstaller::returning(true);
        let report = run_once(&env.opts(&site.url, now), &installer).unwrap();
        assert_eq!(report, Report { remind: true });
        assert_eq!(installer.calls(), 0);
        assert!(!has_marker(&env.dirs, Marker::Install));

        // Install marker skewed 11 minutes into the future must also be dropped.
        put_marker(&env.dirs, Marker::Install).unwrap();
        let future_time = SystemTime::now() + Duration::from_secs(11 * 60);
        fs::OpenOptions::new()
            .write(true)
            .open(&marker_path)
            .unwrap()
            .set_modified(future_time)
            .unwrap();

        let report2 = run_once(&env.opts(&site.url, now), &installer).unwrap();
        assert_eq!(report2, Report { remind: true });
        assert_eq!(installer.calls(), 0);
        assert!(!has_marker(&env.dirs, Marker::Install));
    }

    #[test]
    fn install_request_without_download_does_nothing() {
        let env = TempEnv::new("install-no-ready");
        let site = Site::start();
        site.publish("1.0.0", b"same-version");
        put_marker(&env.dirs, Marker::Install).unwrap();

        let installer = FakeInstaller::returning(true);
        let report = run_once(&env.opts(&site.url, 1_700_000_100), &installer).unwrap();
        assert_eq!(report, Report { remind: false });
        assert_eq!(installer.calls(), 0);
        assert!(!has_marker(&env.dirs, Marker::Install));
    }

    #[test]
    fn offline_keeps_ready_and_last_ok() {
        let env = TempEnv::new("offline");
        let site = Site::start();
        site.publish("1.0.1", b"installer-1.0.1");
        let url = site.url.clone();
        let installer = FakeInstaller::returning(true);

        run_once(&env.opts(&url, 1_700_000_100), &installer).unwrap();
        site.stop();

        let report = run_once(&env.opts(&url, 1_700_000_500), &installer).unwrap();
        assert_eq!(report, Report { remind: true });

        let state = read_state(&env.dirs);
        assert_eq!(state.last_ok, Some(1_700_000_100));
        assert_eq!(state.last_check, Some(1_700_000_500));
        assert_eq!(state.ready.as_ref().map(|r| r.version.as_str()), Some("1.0.1"));
    }

    #[test]
    fn auto_off_skips_network_unless_asked() {
        let env = TempEnv::new("auto-off");
        let site = Site::start();
        site.publish("1.0.1", b"installer-1.0.1");
        let installer = FakeInstaller::returning(true);

        put_marker(&env.dirs, Marker::AutoOff).unwrap();
        let report = run_once(&env.opts(&site.url, 1_700_000_100), &installer).unwrap();
        assert_eq!(report, Report { remind: false });
        assert!(site.hits().is_empty());

        // Explicit manual check overrides AutoOff and clears Check marker.
        put_marker(&env.dirs, Marker::Check).unwrap();
        let report = run_once(&env.opts(&site.url, 1_700_000_200), &installer).unwrap();
        assert_eq!(report, Report { remind: true });
        assert!(!site.hits().is_empty());
        assert!(!has_marker(&env.dirs, Marker::Check));
        assert!(has_marker(&env.dirs, Marker::AutoOff));
    }

    #[test]
    fn untrusted_dir_is_refused() {
        let base = std::env::temp_dir()
            .join(format!("rustpdf-svc-untrusted-{}", uuid::Uuid::new_v4()));
        let dirs = MachineDirs::at(base.join("data"));
        let install_dir = base.join("app");
        let site = Site::start();
        site.publish("1.0.1", b"installer-1.0.1");
        let installer = FakeInstaller::returning(true);

        let opts = ServiceOpts {
            dirs: dirs.clone(),
            base_url: site.url.clone(),
            install_dir,
            current: "1.0.0".to_string(),
            now: 1_700_000_100,
            trusted: |_| false,
            app_open: |_| true,
            install_check_timeout: crate::updater::INSTALL_CHECK_TIMEOUT,
        };
        let err = run_once(&opts, &installer).unwrap_err();
        assert_eq!(err, ServiceError::UntrustedDir(dirs.root().to_path_buf()));
        assert!(!base.exists());
        assert_eq!(installer.calls(), 0);
        assert!(site.hits().is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn installer_cannot_be_swapped_while_running() {
        let env = TempEnv::new("no-swap");
        let site = Site::start();
        site.publish("1.0.1", b"installer-1.0.1");
        let now = unix_now();
        let noop = FakeInstaller::returning(true);
        run_once(&env.opts(&site.url, now - 60), &noop).unwrap();

        put_marker(&env.dirs, Marker::Install).unwrap();
        let swap_failed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = std::sync::Arc::clone(&swap_failed);
        let installer = FakeInstaller::with_fn(move |setup, _version| {
            let write_err = fs::write(setup, b"tampered-installer").is_err();
            let rename_err = fs::rename(setup, setup.with_extension("evil")).is_err();
            let remove_err = fs::remove_file(setup).is_err();
            flag.store(write_err && rename_err && remove_err, Ordering::SeqCst);
            true
        });

        run_once(&env.opts(&site.url, now), &installer).unwrap();
        assert_eq!(installer.calls(), 1);
        assert!(swap_failed.load(Ordering::SeqCst));
    }

    #[test]
    fn replaced_files_are_cleaned_when_not_held() {
        let env = TempEnv::new("clean-replaced");
        let held_exe = env.install_dir.join("rustpdf.exe.old1");
        let free_exe = env.install_dir.join("rustpdf.exe.old2");
        let old_dll = env.install_dir.join("bin").join("pdfium.dll.old1");
        let active_dll = env.install_dir.join("bin").join("pdfium.dll");
        fs::write(&held_exe, b"held-exe").unwrap();
        fs::write(&free_exe, b"free-exe").unwrap();
        fs::write(&old_dll, b"old-dll").unwrap();

        // Simulate a running process holding rustpdf.exe.old1 without FILE_SHARE_DELETE.
        #[cfg(windows)]
        let held_handle = {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_SHARE_READ: u32 = 1;
            fs::OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .open(&held_exe)
                .unwrap()
        };

        clean_replaced(&env.install_dir);
        #[cfg(windows)]
        assert!(held_exe.exists(), "held .old1 must remain until process exits");
        assert!(!free_exe.exists(), "unused .old2 must be deleted");
        assert!(!old_dll.exists(), "unused DLL .old1 must be deleted");
        assert!(env.install_dir.join("rustpdf.exe").exists());
        assert!(active_dll.exists());

        #[cfg(windows)]
        {
            drop(held_handle);
            clean_replaced(&env.install_dir);
            assert!(!held_exe.exists(), "released .old1 must be deleted");
        }
    }

    #[test]
    fn log_is_truncated_to_second_half_over_256kb() {
        let env = TempEnv::new("log-trim");
        let log_path = env.dirs.root().join("update.log");
        let line = "[1] event-line-padding-0123456789\n";
        let mut seed = Vec::with_capacity(MAX_LOG_BYTES + 1024);
        while seed.len() <= MAX_LOG_BYTES {
            seed.extend_from_slice(line.as_bytes());
        }
        fs::write(&log_path, &seed).unwrap();

        append_log(&env.dirs, 42, "latest-event");
        let after = fs::read_to_string(&log_path).unwrap();
        assert!(after.len() <= MAX_LOG_BYTES);
        assert!(after.ends_with("[42] latest-event\n"));
        assert!(after.starts_with('['));
    }

    #[test]
    fn restore_missing_picks_newest_backup() {
        let env = TempEnv::new("restore-newest");
        fs::remove_file(env.install_dir.join("rustpdf.exe")).unwrap();
        fs::write(env.install_dir.join("rustpdf.exe.old1"), b"older-version").unwrap();
        std::thread::sleep(Duration::from_millis(20));
        fs::write(env.install_dir.join("rustpdf.exe.old2"), b"newer-version").unwrap();

        restore_missing(&env.install_dir);
        assert_eq!(
            fs::read(env.install_dir.join("rustpdf.exe")).unwrap(),
            b"newer-version"
        );
    }

    #[cfg(windows)]
    #[test]
    fn schtasks_path_is_absolute_in_system_directory() {
        let exe = schtasks_exe().expect("system schtasks.exe path");
        assert!(exe.is_absolute(), "expected absolute path, got {exe:?}");
        assert_eq!(
            exe.file_name().and_then(|n| n.to_str()).map(str::to_ascii_lowercase),
            Some("schtasks.exe".to_string())
        );
        assert!(exe.is_file(), "expected existing file at {exe:?}");
    }

    fn update_artifacts_in(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .filter(|n| n.ends_with(".exe") || n.ends_with(".part") || n == "ready.json")
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn install_request_upgrades_straight_to_latest_release() {
        let env = TempEnv::new("install-latest");
        let site = Site::start();
        site.publish("1.0.1", b"installer-1.0.1");
        let now = unix_now();
        let prev = now - 60;
        let noop = FakeInstaller::returning(true);
        run_once(&env.opts(&site.url, prev), &noop).unwrap();

        site.publish("1.0.2", b"installer-1.0.2");
        put_marker(&env.dirs, Marker::Install).unwrap();

        let dirs_check = env.dirs.clone();
        let observed = std::sync::Arc::new(Mutex::new(None));
        let observed_ref = std::sync::Arc::clone(&observed);
        let installer = FakeInstaller::with_fn(move |setup, version| {
            let st = read_state(&dirs_check);
            let marker_present = has_marker(&dirs_check, Marker::Install);
            let bytes = fs::read(setup).unwrap();
            *observed_ref.lock().unwrap() = Some((version.to_string(), st, marker_present, bytes));
            true
        });

        let report = run_once(&env.opts(&site.url, now), &installer).unwrap();
        assert_eq!(report, Report { remind: false });
        assert_eq!(installer.calls(), 1);

        let (ver, st_during, marker_during, bytes) =
            observed.lock().unwrap().take().expect("installer called");
        assert_eq!(ver, "1.0.2");
        assert_eq!(bytes, b"installer-1.0.2");
        assert_eq!(
            st_during.ready.as_ref().map(|r| r.version.as_str()),
            Some("1.0.2"),
            "update.json must already show ready=1.0.2 when installer starts"
        );
        assert_eq!(
            st_during.last_check,
            Some(prev),
            "last_check must stay unchanged while installer is running"
        );
        assert!(
            marker_during,
            "install marker must remain until outcome is written"
        );

        assert!(!has_marker(&env.dirs, Marker::Install));
        assert!(
            update_artifacts_in(&env.dirs.updates()).is_empty(),
            "leftovers: {:?}",
            update_artifacts_in(&env.dirs.updates())
        );
        let after = read_state(&env.dirs);
        assert_eq!(after.ready, None);
        assert_eq!(after.last_check, Some(now));
        let outcome = after.installed.expect("installed outcome");
        assert!(outcome.ok);
        assert_eq!(outcome.version, "1.0.2");
        assert_eq!(outcome.at, now);
    }

    #[test]
    fn install_falls_back_to_cached_when_latest_download_fails() {
        enum Mode {
            NotFound,
            BadSha,
            Truncated,
            TrickleTimeout,
        }

        for (label, mode) in [
            ("404", Mode::NotFound),
            ("bad-sha", Mode::BadSha),
            ("truncated", Mode::Truncated),
            ("trickle", Mode::TrickleTimeout),
        ] {
            let env = TempEnv::new(&format!("fallback-{label}"));
            let site = Site::start();
            site.publish("1.0.1", b"installer-1.0.1");
            let now = unix_now();
            let noop = FakeInstaller::returning(true);
            run_once(&env.opts(&site.url, now - 60), &noop).unwrap();

            let body_102 = vec![b'Z'; 400];
            let file_102 = site.publish("1.0.2", &body_102);
            let path_102 = format!("/{file_102}");
            match mode {
                Mode::NotFound => {
                    site.routes.lock().unwrap().remove(&path_102);
                }
                Mode::BadSha => {
                    site.put(&path_102, b"corrupted-1.0.2");
                }
                Mode::Truncated => {
                    let full_len = body_102.len();
                    let partial = body_102[..120].to_vec();
                    site.put_handler(&path_102, move |stream, _| {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nContent-Length: {full_len}\r\nConnection: close\r\n\r\n"
                        );
                        let _ = stream.write_all(&partial);
                        let _ = stream.flush();
                    });
                }
                Mode::TrickleTimeout => {
                    let body_clone = body_102.clone();
                    site.put_handler(&path_102, move |stream, stop| {
                        let _ = write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body_clone.len()
                        );
                        let _ = stream.flush();
                        for chunk in body_clone.chunks(16) {
                            if stop.load(Ordering::SeqCst) {
                                break;
                            }
                            if stream.write_all(chunk).is_err() || stream.flush().is_err() {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(40));
                        }
                    });
                }
            }

            let hits_before = site.hits().len();
            put_marker(&env.dirs, Marker::Install).unwrap();
            let mut opts = env.opts(&site.url, now);
            opts.install_check_timeout = Duration::from_millis(250);

            let installed_ver = std::sync::Arc::new(Mutex::new(String::new()));
            let installed_ver_ref = std::sync::Arc::clone(&installed_ver);
            let installer = FakeInstaller::with_fn(move |setup, version| {
                assert_eq!(fs::read(setup).unwrap(), b"installer-1.0.1");
                *installed_ver_ref.lock().unwrap() = version.to_string();
                true
            });

            let started = Instant::now();
            let report = run_once(&opts, &installer).unwrap();
            assert_eq!(report, Report { remind: false }, "{label}");
            assert!(
                site.hits().len() > hits_before,
                "{label}: must query download site before installing"
            );
            assert_eq!(installer.calls(), 1, "{label}");
            assert_eq!(*installed_ver.lock().unwrap(), "1.0.1", "{label}");
            assert!(
                started.elapsed() < Duration::from_secs(3),
                "{label}: took {:?}",
                started.elapsed()
            );
            assert!(!has_marker(&env.dirs, Marker::Install), "{label}");
            assert!(
                update_artifacts_in(&env.dirs.updates()).is_empty(),
                "{label}: leftovers {:?}",
                update_artifacts_in(&env.dirs.updates())
            );
            let st = read_state(&env.dirs);
            assert_eq!(st.installed.as_ref().map(|i| (i.ok, i.version.as_str())), Some((true, "1.0.1")));
        }
    }

    #[test]
    fn auto_off_still_upgrades_to_latest_on_install_request() {
        let env = TempEnv::new("auto-off-install");
        let site = Site::start();
        site.publish("1.0.1", b"installer-1.0.1");
        let now = unix_now();
        let noop = FakeInstaller::returning(true);
        run_once(&env.opts(&site.url, now - 60), &noop).unwrap();

        site.publish("1.0.2", b"installer-1.0.2");
        put_marker(&env.dirs, Marker::AutoOff).unwrap();

        // Without install request, auto-off must not touch the network.
        let hits_before = site.hits().len();
        let report_idle = run_once(&env.opts(&site.url, now - 30), &noop).unwrap();
        assert_eq!(report_idle, Report { remind: true });
        assert_eq!(site.hits().len(), hits_before);
        assert_eq!(noop.calls(), 0);

        // With install request, auto-off still queries site and installs 1.0.2, keeping auto-off.
        put_marker(&env.dirs, Marker::Install).unwrap();
        let installed_ver = std::sync::Arc::new(Mutex::new(String::new()));
        let ver_ref = std::sync::Arc::clone(&installed_ver);
        let installer = FakeInstaller::with_fn(move |_, version| {
            *ver_ref.lock().unwrap() = version.to_string();
            true
        });
        let report = run_once(&env.opts(&site.url, now), &installer).unwrap();
        assert_eq!(report, Report { remind: false });
        assert_eq!(installer.calls(), 1);
        assert_eq!(*installed_ver.lock().unwrap(), "1.0.2");
        assert!(has_marker(&env.dirs, Marker::AutoOff));
        assert!(!has_marker(&env.dirs, Marker::Install));
    }

    #[test]
    fn withdrawn_release_aborts_install_and_notifies_waiter_quickly() {
        let env = TempEnv::new("withdrawn-install");
        let site = Site::start();
        site.publish("1.0.1", b"installer-1.0.1");
        let now = unix_now();
        let prev = now - 60;
        let noop = FakeInstaller::returning(true);
        run_once(&env.opts(&site.url, prev), &noop).unwrap();

        // Site withdraws 1.0.1 by serving current version 1.0.0.
        site.publish("1.0.0", b"same-version");
        let before = read_state(&env.dirs);
        put_marker(&env.dirs, Marker::Install).unwrap();

        let opts = env.opts(&site.url, now);
        let svc_thread = std::thread::spawn(move || {
            let installer = FakeInstaller::returning(true);
            let report = run_once(&opts, &installer).unwrap();
            (report, installer.calls())
        });

        let started = Instant::now();
        let waited = crate::updater::wait_service_install(
            &env.dirs,
            &before,
            "1.0.0",
            Marker::Install,
            Duration::from_secs(10),
            Duration::from_millis(20),
            || Ok(()),
        );
        let elapsed = started.elapsed();
        let (report, calls) = svc_thread.join().unwrap();

        assert_eq!(report, Report { remind: false });
        assert_eq!(calls, 0, "withdrawn release must not be installed");
        assert_eq!(waited, Err("install"));
        assert!(
            elapsed < Duration::from_secs(2),
            "app must get error quickly, took {elapsed:?}"
        );
        assert!(!has_marker(&env.dirs, Marker::Install));
        assert!(update_artifacts_in(&env.dirs.updates()).is_empty());
        assert_eq!(read_state(&env.dirs).ready, None);

        // Same-second withdrawal (now == before.last_check) must also fail fast, not wait for timeout.
        let env2 = TempEnv::new("withdrawn-same-sec");
        let site2 = Site::start();
        site2.publish("1.0.1", b"installer-1.0.1");
        let ts = unix_now();
        run_once(&env2.opts(&site2.url, ts), &FakeInstaller::returning(true)).unwrap();
        site2.publish("1.0.0", b"same-version");
        let before2 = read_state(&env2.dirs);
        assert_eq!(before2.last_check, Some(ts));
        put_marker(&env2.dirs, Marker::Install).unwrap();
        let opts2 = env2.opts(&site2.url, ts);
        let svc2 = std::thread::spawn(move || {
            let inst = FakeInstaller::returning(true);
            run_once(&opts2, &inst).unwrap();
            inst.calls()
        });
        let s2 = Instant::now();
        let waited2 = crate::updater::wait_service_install(
            &env2.dirs,
            &before2,
            "1.0.0",
            Marker::Install,
            Duration::from_secs(10),
            Duration::from_millis(20),
            || Ok(()),
        );
        assert_eq!(svc2.join().unwrap(), 0);
        assert_eq!(waited2, Err("install"));
        assert!(s2.elapsed() < Duration::from_secs(2), "took {:?}", s2.elapsed());
    }

    #[test]
    fn wait_service_install_receives_latest_version_with_slow_installer() {
        let env = TempEnv::new("wait-slow-install");
        let site = Site::start();
        site.publish("1.0.1", b"installer-1.0.1");
        let now = unix_now();
        let prev = now - 60;
        run_once(&env.opts(&site.url, prev), &FakeInstaller::returning(true)).unwrap();

        site.publish("1.0.2", b"installer-1.0.2");
        let before = read_state(&env.dirs);
        put_marker(&env.dirs, Marker::Install).unwrap();

        let opts = env.opts(&site.url, now);
        let dirs_chk = env.dirs.clone();
        let svc_thread = std::thread::spawn(move || {
            let installer = FakeInstaller::with_fn(move |_, version| {
                assert_eq!(version, "1.0.2");
                let st = read_state(&dirs_chk);
                assert_eq!(st.ready.as_ref().map(|r| r.version.as_str()), Some("1.0.2"));
                assert_eq!(st.last_check, Some(prev));
                std::thread::sleep(Duration::from_millis(250));
                true
            });
            run_once(&opts, &installer).unwrap();
            installer.calls()
        });

        let waited = crate::updater::wait_service_install(
            &env.dirs,
            &before,
            "1.0.0",
            Marker::Install,
            Duration::from_secs(5),
            Duration::from_millis(20),
            || Ok(()),
        );
        let calls = svc_thread.join().unwrap();
        assert_eq!(calls, 1);
        assert_eq!(waited, Ok("1.0.2".to_string()));
    }

    #[test]
    fn wait_service_install_succeeds_when_requested_during_periodic_download() {
        let env = TempEnv::new("wait-during-periodic");
        let site = Site::start();
        site.publish("1.0.1", b"installer-1.0.1");
        let now = unix_now();
        let prev = now - 60;
        run_once(&env.opts(&site.url, prev), &FakeInstaller::returning(true)).unwrap();

        let body_102 = b"installer-1.0.2".to_vec();
        let file_102 = site.publish("1.0.2", &body_102);
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (proceed_tx, proceed_rx) = std::sync::mpsc::channel();
        let proceed_rx = Mutex::new(proceed_rx);
        let body_clone = body_102.clone();
        site.put_handler(&format!("/{file_102}"), move |stream, _| {
            let _ = started_tx.send(());
            let _ = proceed_rx.lock().unwrap().recv_timeout(Duration::from_secs(5));
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body_clone.len()
            );
            let _ = stream.write_all(&body_clone);
            let _ = stream.flush();
        });

        // Start a periodic check (no Marker::Install yet) with a slow installer.
        let opts = env.opts(&site.url, now);
        let svc_thread = std::thread::spawn(move || {
            let installer = FakeInstaller::with_fn(move |_, version| {
                assert_eq!(version, "1.0.2");
                std::thread::sleep(Duration::from_millis(250));
                true
            });
            run_once(&opts, &installer).unwrap();
            installer.calls()
        });

        // Wait until periodic run is mid-download of 1.0.2, then request install from the app.
        started_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("periodic download started");
        let before = read_state(&env.dirs);
        assert_eq!(before.last_check, Some(prev));
        put_marker(&env.dirs, Marker::Install).unwrap();
        proceed_tx.send(()).unwrap();

        let reruns = AtomicUsize::new(0);
        let waited = crate::updater::wait_service_install(
            &env.dirs,
            &before,
            "1.0.0",
            Marker::Install,
            Duration::from_secs(5),
            Duration::from_millis(20),
            || {
                reruns.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        );
        let calls = svc_thread.join().unwrap();
        assert_eq!(calls, 1);
        assert_eq!(waited, Ok("1.0.2".to_string()));
        assert_eq!(reruns.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn waiting_lifecycle_in_service_mode() {
        use crate::update_state::Waiting;

        let env = TempEnv::new("waiting-lifecycle");
        let site = Site::start();
        let noop = FakeInstaller::returning(true);
        let now = unix_now();

        // 1. First release sets waiting.
        site.publish("1.0.1", b"installer-1.0.1");
        run_once(&env.opts(&site.url, now - 500), &noop).unwrap();
        assert_eq!(
            read_state(&env.dirs).waiting,
            Some(Waiting { since: now - 500, from: "1.0.0".into() })
        );

        // 2. Newer release arrives -> waiting timestamp does NOT reset.
        let file_102 = site.publish("1.0.2", b"installer-1.0.2");
        run_once(&env.opts(&site.url, now - 400), &noop).unwrap();
        assert_eq!(
            read_state(&env.dirs).waiting,
            Some(Waiting { since: now - 500, from: "1.0.0".into() })
        );

        // 3. Offline check error -> waiting is kept.
        site.routes.lock().unwrap().remove("/status.json");
        run_once(&env.opts(&site.url, now - 300), &noop).unwrap();
        assert_eq!(
            read_state(&env.dirs).waiting,
            Some(Waiting { since: now - 500, from: "1.0.0".into() })
        );

        // 4. Failed install -> waiting is kept.
        site.publish("1.0.2", b"installer-1.0.2");
        put_marker(&env.dirs, Marker::Install).unwrap();
        run_once(&env.opts(&site.url, now - 200), &FakeInstaller::returning(false)).unwrap();
        assert_eq!(
            read_state(&env.dirs).waiting,
            Some(Waiting { since: now - 500, from: "1.0.0".into() })
        );

        // 5. SHA verification failure during install -> waiting is kept.
        let tamper_path = env.dirs.updates().join(&file_102);
        site.put_handler("/status.json", move |stream, _| {
            // Tamper after `updater.pending()` has loaded the cached release, then fail check.
            let _ = fs::write(&tamper_path, b"tampered");
            let _ = write!(
                stream,
                "HTTP/1.1 500 Err\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
        });
        put_marker(&env.dirs, Marker::Install).unwrap();
        run_once(&env.opts(&site.url, now - 150), &noop).unwrap();
        let after_sha_fail = read_state(&env.dirs);
        assert_eq!(after_sha_fail.ready, None);
        assert_eq!(after_sha_fail.installed.as_ref().map(|i| i.ok), Some(false));
        assert_eq!(
            after_sha_fail.waiting,
            Some(Waiting { since: now - 500, from: "1.0.0".into() })
        );

        // 6. Site withdraws release -> waiting is cleared.
        site.publish("1.0.0", b"same");
        run_once(&env.opts(&site.url, now - 100), &noop).unwrap();
        assert_eq!(read_state(&env.dirs).waiting, None);

        // 7. New release arrives -> waiting starts fresh; successful install clears it.
        site.publish("1.0.3", b"installer-1.0.3");
        run_once(&env.opts(&site.url, now - 50), &noop).unwrap();
        assert_eq!(
            read_state(&env.dirs).waiting,
            Some(Waiting { since: now - 50, from: "1.0.0".into() })
        );

        put_marker(&env.dirs, Marker::Install).unwrap();
        run_once(&env.opts(&site.url, now), &FakeInstaller::returning(true)).unwrap();
        assert_eq!(read_state(&env.dirs).waiting, None);

        // 8. Running version changed or clock rewound resets waiting.
        site.publish("1.0.4", b"installer-1.0.4");
        run_once(&env.opts(&site.url, now + 100), &noop).unwrap();
        assert_eq!(
            read_state(&env.dirs).waiting,
            Some(Waiting { since: now + 100, from: "1.0.0".into() })
        );
        // Clock rewind
        run_once(&env.opts(&site.url, now + 50), &noop).unwrap();
        assert_eq!(
            read_state(&env.dirs).waiting,
            Some(Waiting { since: now + 50, from: "1.0.0".into() })
        );
        // Running version changed
        let mut opts_new = env.opts(&site.url, now + 200);
        opts_new.current = "1.0.1".into();
        run_once(&opts_new, &noop).unwrap();
        assert_eq!(
            read_state(&env.dirs).waiting,
            Some(Waiting { since: now + 200, from: "1.0.1".into() })
        );
    }

    #[test]
    fn service_trial_channel_requires_plain_kenh_thu_file() {
        let env = TempEnv::new("service-trial");
        let site = Site::start();
        site.publish("1.0.1", b"prod-1.0.1");
        site.publish_trial("1.0.2", b"trial-1.0.2", Some("1.0.2"));
        let noop = FakeInstaller::returning(true);

        // Without kenh-thu: 0 hits to status-thu.json
        run_once(&env.opts(&site.url, 1_700_000_100), &noop).unwrap();
        assert_eq!(read_state(&env.dirs).ready.unwrap().version, "1.0.1");
        assert_eq!(
            site.hits().iter().filter(|p| p.as_str() == "/status-thu.json").count(),
            0
        );

        // Directory named kenh-thu: still ignored (0 hits)
        let kenh_thu = env.dirs.root().join("kenh-thu");
        fs::create_dir(&kenh_thu).unwrap();
        run_once(&env.opts(&site.url, 1_700_000_200), &noop).unwrap();
        assert_eq!(read_state(&env.dirs).ready.unwrap().version, "1.0.1");
        assert_eq!(
            site.hits().iter().filter(|p| p.as_str() == "/status-thu.json").count(),
            0
        );
        fs::remove_dir(&kenh_thu).unwrap();

        // Junction named kenh-thu: still ignored (0 hits)
        #[cfg(windows)]
        {
            let target = env.base.join("jtarget");
            fs::create_dir(&target).unwrap();
            let out = Command::new("cmd")
                .args([
                    "/c",
                    "mklink",
                    "/J",
                    &kenh_thu.to_string_lossy(),
                    &target.to_string_lossy(),
                ])
                .output()
                .unwrap();
            assert!(out.status.success());
            run_once(&env.opts(&site.url, 1_700_000_250), &noop).unwrap();
            let _ = fs::remove_dir(&kenh_thu);
            assert_eq!(read_state(&env.dirs).ready.unwrap().version, "1.0.1");
            assert_eq!(
                site.hits().iter().filter(|p| p.as_str() == "/status-thu.json").count(),
                0
            );
        }

        // Plain file kenh-thu: trial channel active!
        fs::write(&kenh_thu, b"").unwrap();
        run_once(&env.opts(&site.url, 1_700_000_300), &noop).unwrap();
        let ready = read_state(&env.dirs).ready.expect("trial release");
        assert_eq!(ready.version, "1.0.2");
        assert_eq!(ready.urgent_before.as_deref(), Some("1.0.2"));
        assert!(site.hits().iter().any(|p| p.as_str() == "/status-thu.json"));
    }

    fn read_log(dirs: &MachineDirs) -> String {
        fs::read_to_string(dirs.root().join("update.log")).unwrap_or_default()
    }

    #[test]
    fn auto_installs_when_app_closed_and_skips_when_open() {
        let now = unix_now();

        // App open -> skips auto install, logs "app open"
        let env_open = TempEnv::new("auto-open");
        let site = Site::start();
        site.publish("1.0.1", b"installer-1.0.1");
        let installer_open = FakeInstaller::returning(true);
        let mut opts_open = env_open.opts(&site.url, now);
        opts_open.app_open = |_| true;
        let rep_open = run_once(&opts_open, &installer_open).unwrap();
        assert_eq!(rep_open, Report { remind: true });
        assert_eq!(installer_open.calls(), 0);
        assert!(read_log(&env_open.dirs).contains("app open"));

        // App closed -> auto-installs with auto=true, clears waiting and installer
        let env_closed = TempEnv::new("auto-closed");
        let installer_closed = FakeInstaller::returning(true);
        let mut opts_closed = env_closed.opts(&site.url, now);
        opts_closed.app_open = |_| false;
        let rep_closed = run_once(&opts_closed, &installer_closed).unwrap();
        assert_eq!(rep_closed, Report { remind: false });
        assert_eq!(installer_closed.calls(), 1);
        let state = read_state(&env_closed.dirs);
        assert_eq!(state.ready, None);
        assert_eq!(state.waiting, None);
        assert_eq!(
            state.installed,
            Some(InstallOutcome {
                at: now,
                version: "1.0.1".into(),
                ok: true,
                auto: true,
            })
        );
        assert!(exes_in(&env_closed.dirs.updates()).is_empty());
        assert!(read_log(&env_closed.dirs).contains("auto-installed 1.0.1"));
    }

    #[test]
    fn auto_install_respects_auto_off_when_closed_and_on_install_auto_marker() {
        let env = TempEnv::new("auto-off-skip");
        let site = Site::start();
        site.publish("1.0.1", b"installer-1.0.1");
        let now = unix_now();

        // Download while app is open.
        let noop = FakeInstaller::returning(true);
        run_once(&env.opts(&site.url, now - 120), &noop).unwrap();

        // Turn auto off, close app -> must not auto-install, log "auto off".
        put_marker(&env.dirs, Marker::AutoOff).unwrap();
        let mut opts_closed = env.opts(&site.url, now - 60);
        opts_closed.app_open = |_| false;
        let rep1 = run_once(&opts_closed, &noop).unwrap();
        assert_eq!(rep1, Report { remind: true });
        assert_eq!(noop.calls(), 0);
        assert!(read_log(&env.dirs).contains("auto off"));

        // InstallAuto marker while auto-off is set -> skip, clear marker, update last_check, no network.
        let hits_before = site.hits().len();
        put_marker(&env.dirs, Marker::InstallAuto).unwrap();
        let rep2 = run_once(&env.opts(&site.url, now), &noop).unwrap();
        assert_eq!(rep2, Report { remind: true });
        assert_eq!(noop.calls(), 0);
        assert_eq!(site.hits().len(), hits_before);
        assert!(!has_marker(&env.dirs, Marker::InstallAuto));
        assert!(has_marker(&env.dirs, Marker::AutoOff));
        assert_eq!(read_state(&env.dirs).last_check, Some(now));
    }

    #[test]
    fn auto_install_failure_rolls_back_backs_off_24h_and_allows_new_or_manual() {
        const DAY: i64 = 24 * 60 * 60;
        let env = TempEnv::new("auto-fail-backoff");
        let site = Site::start();
        site.publish("1.0.1", b"installer-1.0.1");
        let t0 = unix_now();

        let install_dir = env.install_dir.clone();
        let works_dir = env.install_dir.clone();
        let broken = FakeInstaller::with_hooks(
            move |_, _| {
                fs::rename(
                    install_dir.join("rustpdf.exe"),
                    install_dir.join("rustpdf.exe.old1"),
                )
                .unwrap();
                fs::rename(
                    install_dir.join("bin").join("pdfium.dll"),
                    install_dir.join("bin").join("pdfium.dll.old1"),
                )
                .unwrap();
                fs::write(install_dir.join("rustpdf.exe"), b"broken").unwrap();
                false
            },
            move || fs::read(works_dir.join("rustpdf.exe")).ok().as_deref() != Some(b"broken"),
        );

        let mut opts0 = env.opts(&site.url, t0);
        opts0.app_open = |_| false;
        let rep0 = run_once(&opts0, &broken).unwrap();
        // Auto-install failed, ready still present -> remind stays true.
        assert_eq!(rep0, Report { remind: true });
        assert_eq!(broken.calls(), 1);
        assert_eq!(fs::read(env.install_dir.join("rustpdf.exe")).unwrap(), b"old-app-exe");
        assert_eq!(
            fs::read(env.install_dir.join("bin").join("pdfium.dll")).unwrap(),
            b"old-pdfium"
        );
        let st0 = read_state(&env.dirs);
        assert_eq!(
            st0.installed,
            Some(InstallOutcome {
                at: t0,
                version: "1.0.1".into(),
                ok: false,
                auto: true,
            })
        );
        assert_eq!(st0.ready.as_ref().map(|r| r.version.as_str()), Some("1.0.1"));
        assert!(read_log(&env.dirs).contains("auto install failed 1.0.1"));

        // InstallAuto marker within 24h for the same failed version: skipped, marker cleared, last_check written
        let ok_installer = FakeInstaller::returning(true);
        put_marker(&env.dirs, Marker::InstallAuto).unwrap();
        let rep_req = run_once(&env.opts(&site.url, t0 + 60), &ok_installer).unwrap();
        assert_eq!(rep_req, Report { remind: true });
        assert_eq!(ok_installer.calls(), 0);
        assert!(!has_marker(&env.dirs, Marker::InstallAuto));
        assert_eq!(read_state(&env.dirs).last_check, Some(t0 + 60));
        let log_after_req = read_log(&env.dirs);
        assert!(log_after_req.contains("retry later"));
        assert!(!log_after_req.contains("dropped stale"));

        // Within 24h while app is closed: still skipped with "retry later"
        let mut opts1 = env.opts(&site.url, t0 + DAY - 1);
        opts1.app_open = |_| false;
        let rep1 = run_once(&opts1, &ok_installer).unwrap();
        assert_eq!(rep1, Report { remind: true });
        assert_eq!(ok_installer.calls(), 0);

        // After 24h: retries automatically and succeeds
        let mut opts2 = env.opts(&site.url, t0 + DAY);
        opts2.app_open = |_| false;
        let rep2 = run_once(&opts2, &ok_installer).unwrap();
        assert_eq!(rep2, Report { remind: false });
        assert_eq!(ok_installer.calls(), 1);
        assert!(read_state(&env.dirs).installed.unwrap().auto);

        // Separate env: newer version tries immediately within 24h
        let env_new = TempEnv::new("auto-fail-newer");
        let site2 = Site::start();
        site2.publish("1.0.1", b"installer-1.0.1");
        let mut o0 = env_new.opts(&site2.url, t0);
        o0.app_open = |_| false;
        run_once(&o0, &FakeInstaller::returning(false)).unwrap();

        site2.publish("1.0.2", b"installer-1.0.2");
        let mut o1 = env_new.opts(&site2.url, t0 + 60);
        o1.app_open = |_| false;
        let inst2 = FakeInstaller::returning(true);
        let rep_new = run_once(&o1, &inst2).unwrap();
        assert_eq!(rep_new, Report { remind: false });
        assert_eq!(inst2.calls(), 1);
        assert_eq!(read_state(&env_new.dirs).installed.unwrap().version, "1.0.2");

        // Separate env: manual Install marker is NOT blocked by a recent failed auto-install
        let env_man = TempEnv::new("auto-fail-manual");
        let site3 = Site::start();
        site3.publish("1.0.1", b"installer-1.0.1");
        let mut m0 = env_man.opts(&site3.url, t0);
        m0.app_open = |_| false;
        run_once(&m0, &FakeInstaller::returning(false)).unwrap();

        put_marker(&env_man.dirs, Marker::Install).unwrap();
        let inst3 = FakeInstaller::returning(true);
        let rep_man = run_once(&env_man.opts(&site3.url, t0 + 60), &inst3).unwrap();
        assert_eq!(rep_man, Report { remind: false });
        assert_eq!(inst3.calls(), 1);
        let outcome_man = read_state(&env_man.dirs).installed.unwrap();
        assert!(outcome_man.ok);
        assert!(!outcome_man.auto);
    }

    #[test]
    fn offline_at_boot_auto_installs_within_24h_and_skips_after_24h() {
        const DAY: i64 = 24 * 60 * 60;
        let t0 = unix_now();

        // Within 24h of last_ok -> still auto-installs offline
        let env1 = TempEnv::new("offline-within-24h");
        let site1 = Site::start();
        site1.publish("1.0.1", b"installer-1.0.1");
        let url1 = site1.url.clone();
        run_once(&env1.opts(&url1, t0), &FakeInstaller::returning(true)).unwrap();
        site1.stop();

        let inst1 = FakeInstaller::returning(true);
        let mut o1 = env1.opts(&url1, t0 + 12 * 3600);
        o1.app_open = |_| false;
        let rep1 = run_once(&o1, &inst1).unwrap();
        assert_eq!(rep1, Report { remind: false });
        assert_eq!(inst1.calls(), 1);
        assert!(read_state(&env1.dirs).installed.unwrap().auto);

        // Beyond 24h of last_ok -> skips offline, logs "not confirmed"
        let env2 = TempEnv::new("offline-over-24h");
        let site2 = Site::start();
        site2.publish("1.0.1", b"installer-1.0.1");
        let url2 = site2.url.clone();
        run_once(&env2.opts(&url2, t0), &FakeInstaller::returning(true)).unwrap();
        site2.stop();

        let inst2 = FakeInstaller::returning(true);
        let mut o2 = env2.opts(&url2, t0 + DAY + 1);
        o2.app_open = |_| false;
        let rep2 = run_once(&o2, &inst2).unwrap();
        assert_eq!(rep2, Report { remind: true });
        assert_eq!(inst2.calls(), 0);
        assert!(read_log(&env2.dirs).contains("not confirmed"));
    }

    #[test]
    fn install_auto_marker_both_markers_and_stale_install_auto() {
        let now = unix_now();

        // 1. InstallAuto while app is open refreshes to latest and installs with auto=true
        let env1 = TempEnv::new("install-auto-open");
        let site1 = Site::start();
        site1.publish("1.0.1", b"installer-1.0.1");
        run_once(&env1.opts(&site1.url, now - 60), &FakeInstaller::returning(true)).unwrap();

        site1.publish("1.0.2", b"installer-1.0.2");
        put_marker(&env1.dirs, Marker::InstallAuto).unwrap();
        let inst1 = FakeInstaller::returning(true);
        let rep1 = run_once(&env1.opts(&site1.url, now), &inst1).unwrap();
        assert_eq!(rep1, Report { remind: false });
        assert_eq!(inst1.calls(), 1);
        assert!(!has_marker(&env1.dirs, Marker::InstallAuto));
        let out1 = read_state(&env1.dirs).installed.unwrap();
        assert!(out1.ok);
        assert!(out1.auto);
        assert_eq!(out1.version, "1.0.2");

        // 2. Both Install and InstallAuto -> treated as user click (auto=false), both markers cleared
        let env2 = TempEnv::new("both-markers");
        let site2 = Site::start();
        site2.publish("1.0.1", b"installer-1.0.1");
        run_once(&env2.opts(&site2.url, now - 60), &FakeInstaller::returning(true)).unwrap();

        put_marker(&env2.dirs, Marker::Install).unwrap();
        put_marker(&env2.dirs, Marker::InstallAuto).unwrap();
        let inst2 = FakeInstaller::returning(true);
        let rep2 = run_once(&env2.opts(&site2.url, now), &inst2).unwrap();
        assert_eq!(rep2, Report { remind: false });
        assert_eq!(inst2.calls(), 1);
        assert!(!has_marker(&env2.dirs, Marker::Install));
        assert!(!has_marker(&env2.dirs, Marker::InstallAuto));
        let out2 = read_state(&env2.dirs).installed.unwrap();
        assert!(out2.ok);
        assert!(!out2.auto);

        // 3. Stale InstallAuto marker (>10m old) is dropped without installing when app is open
        let env3 = TempEnv::new("stale-install-auto");
        let site3 = Site::start();
        site3.publish("1.0.1", b"installer-1.0.1");
        run_once(&env3.opts(&site3.url, now - 60), &FakeInstaller::returning(true)).unwrap();

        put_marker(&env3.dirs, Marker::InstallAuto).unwrap();
        let marker_path = env3.dirs.requests().join("install-auto");
        let stale_time = SystemTime::now() - Duration::from_secs(11 * 60);
        fs::OpenOptions::new()
            .write(true)
            .open(&marker_path)
            .unwrap()
            .set_modified(stale_time)
            .unwrap();
        let inst3 = FakeInstaller::returning(true);
        let rep3 = run_once(&env3.opts(&site3.url, now), &inst3).unwrap();
        assert_eq!(rep3, Report { remind: true });
        assert_eq!(inst3.calls(), 0);
        assert!(!has_marker(&env3.dirs, Marker::InstallAuto));
        assert!(read_log(&env3.dirs).contains("dropped stale install-auto request"));

        // Stale InstallAuto marker skewed 11m into the future is also dropped.
        put_marker(&env3.dirs, Marker::InstallAuto).unwrap();
        let future_time = SystemTime::now() + Duration::from_secs(11 * 60);
        fs::OpenOptions::new()
            .write(true)
            .open(&marker_path)
            .unwrap()
            .set_modified(future_time)
            .unwrap();
        let rep4 = run_once(&env3.opts(&site3.url, now), &inst3).unwrap();
        assert_eq!(rep4, Report { remind: true });
        assert_eq!(inst3.calls(), 0);
        assert!(!has_marker(&env3.dirs, Marker::InstallAuto));
    }

    #[test]
    fn is_app_process_open_decision_cases() {
        let install_dir = Path::new(r"C:\Program Files\RustPDF");

        // Snapshot failure -> treat as open
        assert!(is_app_process_open(None, 100, install_dir));

        // Empty or only own PID or unrelated processes -> closed
        assert!(!is_app_process_open(Some(&[]), 100, install_dir));
        assert!(!is_app_process_open(
            Some(&[
                ProcessInfo {
                    pid: 100,
                    name: "rustpdf.exe".into(),
                    image_path: Some(PathBuf::from(r"C:\Program Files\RustPDF\rustpdf.exe")),
                },
                ProcessInfo {
                    pid: 200,
                    name: "notepad.exe".into(),
                    image_path: Some(PathBuf::from(r"C:\Windows\System32\notepad.exe")),
                },
                ProcessInfo {
                    pid: 201,
                    name: "rustpdf.exe".into(),
                    image_path: Some(PathBuf::from(r"D:\dev\rustpdf.exe")),
                },
                ProcessInfo {
                    pid: 202,
                    name: "rustpdf.exe".into(),
                    image_path: Some(PathBuf::from(r"C:\Program Files\RustPDF\sub\rustpdf.exe")),
                },
            ]),
            100,
            install_dir,
        ));

        // Another rustpdf.exe in install_dir (case-insensitive, \\?\ prefix) -> open
        assert!(is_app_process_open(
            Some(&[ProcessInfo {
                pid: 300,
                name: "RustPDF.EXE".into(),
                image_path: Some(PathBuf::from(r"\\?\c:\program files\rustpdf\RustPDF.EXE")),
            }]),
            100,
            install_dir,
        ));

        // Renamed old exe still running from install_dir -> open
        assert!(is_app_process_open(
            Some(&[ProcessInfo {
                pid: 301,
                name: "rustpdf.exe.old1".into(),
                image_path: Some(PathBuf::from(r"C:\Program Files\RustPDF\rustpdf.exe.old1")),
            }]),
            100,
            install_dir,
        ));

        // Matching name, different PID, unreadable image path -> treat as open
        assert!(is_app_process_open(
            Some(&[ProcessInfo {
                pid: 302,
                name: "rustpdf.exe".into(),
                image_path: None,
            }]),
            100,
            install_dir,
        ));
    }
}
