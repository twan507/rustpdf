//! Seamless handoff from an older running window to the newly installed version.
//!
//! 1. The old window verifies the newly installed exe with `--version` before changing anything.
//! 2. It writes the open tab list (paths, pages, zooms, passwords) and window placement to
//!    `%LOCALAPPDATA%\RustPDF\resume\<uuid>.json` and launches `<exe> --resume <file>`.
//! 3. The new process verifies PDFium can load and parses the resume file before deleting it
//!    (signaling takeover), waits for the old PID to exit, claims the single-instance mutex/pipe
//!    if free, loads the active tab while hidden, then reveals the window via `SetWindowPlacement`
//!    at the exact previous position and Z-order.
//! 4. If the new process crashes or fails to take over within 60 seconds, the old window kills it,
//!    deletes the resume file, stays open with all tabs intact, and reports the error.

use crate::commands::AppState;
use crate::updater::{is_newer, parse_version};
use crate::{updater, window_ipc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::Manager;

const RESUME_MAX_AGE_SECS: i64 = 5 * 60;
const VERSION_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_VERSION_STDOUT_BYTES: u64 = 4096;
pub const TAKE_OVER_TIMEOUT: Duration = Duration::from_secs(60);
const OLD_EXIT_TIMEOUT: Duration = Duration::from_secs(10);
pub const RESUME_SHOW_FALLBACK: Duration = Duration::from_secs(3);
/// A normal launch shows the window by then even if its files are still being opened.
pub const LAUNCH_SHOW_FALLBACK: Duration = Duration::from_millis(1500);
const POLL: Duration = Duration::from_millis(40);

static STARTUP_EXE: OnceLock<PathBuf> = OnceLock::new();

/// Remembers `current_exe()` at startup: after NSIS renames the running executable to `.old*`,
/// this path still points to the newly installed `rustpdf.exe`.
pub fn remember_startup_exe() {
    if let Ok(p) = std::env::current_exe() {
        let _ = STARTUP_EXE.set(p);
    }
}

pub fn startup_exe() -> Option<PathBuf> {
    STARTUP_EXE.get().cloned()
}

/// Main window placement captured via `GetWindowPlacement` (workspace coordinates).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowPlace {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub maximized: bool,
    pub minimized: bool,
    pub visible: bool,
    #[serde(default)]
    pub foreground: bool,
    /// Windows of other programs that lay above this one, nearest first.
    /// `None` when the old version did not record them.
    #[serde(default)]
    pub above: Option<Vec<i64>>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct ResumeTab {
    pub path: String,
    pub password: Option<String>,
    pub page: usize,
    pub zoom: f64,
    #[serde(default)]
    pub md_view: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Resume {
    pub at: i64,
    pub old_pid: u32,
    pub window: Option<WindowPlace>,
    pub tabs: Vec<ResumeTab>,
    pub active: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SwitchTabInput {
    #[serde(default)]
    pub doc_id: Option<String>,
    pub path: String,
    #[serde(default)]
    pub password: Option<String>,
    pub page: usize,
    pub zoom: f64,
    #[serde(default)]
    pub md_view: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResumeTabsPayload {
    pub tabs: Vec<ResumeTab>,
    pub active: usize,
}

pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn resume_dir() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty())?;
    Some(PathBuf::from(base).join("RustPDF").join("resume"))
}

pub fn write_resume(dir: &Path, r: &Resume) -> io::Result<PathBuf> {
    if fs::symlink_metadata(dir).is_ok() && !is_real_dir_no_follow(dir) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "resume directory is not a real directory",
        ));
    }
    if let Some(parent) = dir.parent() {
        if fs::symlink_metadata(parent).is_ok() && !is_real_dir_no_follow(parent) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "resume parent directory is not a real directory",
            ));
        }
    }
    fs::create_dir_all(dir)?;
    if !is_real_dir_no_follow(dir) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "resume directory is not a real directory",
        ));
    }
    let id = uuid::Uuid::new_v4();
    let tmp = dir.join(format!("{id}.json.tmp"));
    let final_path = dir.join(format!("{id}.json"));
    let bytes = serde_json::to_vec(r)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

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
    if let Err(e) = fs::rename(&tmp, &final_path) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(final_path)
}

#[derive(Debug, Clone, PartialEq)]
pub enum TakeResumeOutcome {
    Ready(Resume),
    Expired,
    Invalid,
}

/// Validates PDFium availability and resume file integrity BEFORE removing the file.
///
/// - If PDFium fails to load or the file cannot be read / parsed as valid JSON, returns `Invalid`
///   without deleting `file`, so the caller exits non-zero and the old window keeps all tabs.
/// - If the file is older than 5 minutes, removes it and returns `Expired` so the app launches
///   normally.
/// - Otherwise removes `file` (signaling takeover to the old window) and returns `Ready(resume)`.
pub fn take_resume_checked(
    file: &Path,
    now: i64,
    pdfium_ok: impl FnOnce() -> bool,
) -> TakeResumeOutcome {
    if !pdfium_ok() {
        return TakeResumeOutcome::Invalid;
    }
    let Ok(bytes) = fs::read(file) else {
        return TakeResumeOutcome::Invalid;
    };
    let Ok(resume) = serde_json::from_slice::<Resume>(&bytes) else {
        return TakeResumeOutcome::Invalid;
    };
    if (now - resume.at).abs() > RESUME_MAX_AGE_SECS {
        let _ = fs::remove_file(file);
        return TakeResumeOutcome::Expired;
    }
    if fs::remove_file(file).is_err() {
        return TakeResumeOutcome::Invalid;
    }
    TakeResumeOutcome::Ready(resume)
}

/// Reads and deletes a valid fresh resume file (or deletes an expired one). Leaves corrupt or
/// unreadable files untouched.
#[cfg(test)]
pub fn take_resume(file: &Path, now: i64) -> Option<Resume> {
    match take_resume_checked(file, now, || true) {
        TakeResumeOutcome::Ready(r) => Some(r),
        TakeResumeOutcome::Expired | TakeResumeOutcome::Invalid => None,
    }
}

pub(crate) fn is_real_dir_no_follow(path: &Path) -> bool {
    #[cfg(windows)]
    let clean = {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        while wide.len() > 1
            && matches!(wide.last(), Some(&0x005C) | Some(&0x002F))
            && wide[wide.len() - 2] != b':' as u16
        {
            wide.pop();
        }
        PathBuf::from(std::ffi::OsString::from_wide(&wide))
    };
    #[cfg(not(windows))]
    let clean = path.to_path_buf();

    let Ok(meta) = fs::symlink_metadata(&clean) else {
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

/// Removes stale `.json` and `.json.tmp` resume files older than 5 minutes without following
/// directory junctions or file symlinks (resume files may contain PDF passwords).
pub fn cleanup_stale_resume_files(dir: &Path, now_unix: i64) {
    if !is_real_dir_no_follow(dir) {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        let lower = name_str.to_ascii_lowercase();
        if !lower.ends_with(".json") && !lower.ends_with(".json.tmp") {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !crate::update_state::is_plain_file(&meta) {
            continue;
        }
        let Ok(modified) = meta.modified() else {
            continue;
        };
        let Ok(mtime) = modified.duration_since(UNIX_EPOCH) else {
            continue;
        };
        if now_unix.saturating_sub(mtime.as_secs() as i64) > RESUME_MAX_AGE_SECS {
            let _ = fs::remove_file(&path);
        }
    }
}

/// Verifies every open tab still points to an existing regular file on disk before handoff.
pub fn validate_tab_files_exist(tabs: &[SwitchTabInput]) -> Result<(), String> {
    for tab in tabs {
        if !Path::new(&tab.path).is_file() {
            return Err("missing_file".to_string());
        }
    }
    Ok(())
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
                std::thread::sleep(POLL);
            }
            Err(_) => return None,
        }
    }
}

pub fn verify_version_output(stdout: &str, current: &str) -> Result<String, String> {
    let version = stdout
        .trim()
        .strip_prefix("rustpdf ")
        .map(str::trim)
        .filter(|v| parse_version(v).is_some())
        .ok_or_else(|| "invalid_version_output".to_string())?;
    if !is_newer(version, current) {
        return Err("not_newer".to_string());
    }
    Ok(version.to_string())
}

/// Runs `<exe> --version` and checks that it exits 0 and prints a version newer than `current`.
pub fn check_new_exe(exe: &Path, current: &str) -> Result<String, String> {
    let mut cmd = hidden_cmd(Command::new(exe));
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().map_err(|e| format!("spawn_failed: {e}"))?;
    let reader = child.stdout.take().map(|stdout| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = stdout.take(MAX_VERSION_STDOUT_BYTES).read_to_end(&mut buf);
            buf
        })
    });
    let status = match wait_with_timeout(&mut child, VERSION_TIMEOUT) {
        Some(s) => s,
        None => {
            if let Some(handle) = reader {
                let _ = handle.join();
            }
            return Err("version_timeout".to_string());
        }
    };
    let stdout = reader
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    if !status.success() {
        return Err("version_exit_error".to_string());
    }
    verify_version_output(&String::from_utf8_lossy(&stdout), current)
}

/// Old process: waits for the new process to delete `file`, or returns `false` early if the child exits.
pub fn wait_taken(file: &Path, child: &mut Child, timeout: Duration) -> bool {
    let started = Instant::now();
    loop {
        if !file.exists() {
            return true;
        }
        if matches!(child.try_wait(), Ok(Some(_))) || started.elapsed() >= timeout {
            return !file.exists();
        }
        std::thread::sleep(POLL);
    }
}

/// New process: verifies PDFium and resume JSON before consuming the resume file (signaling the
/// old process to exit), then waits for `old_pid`.
pub fn take_over_checked(file: &Path, pdfium_ok: impl FnOnce() -> bool) -> TakeResumeOutcome {
    match take_resume_checked(file, unix_now(), pdfium_ok) {
        TakeResumeOutcome::Ready(resume) => {
            wait_process_exit(resume.old_pid, OLD_EXIT_TIMEOUT);
            TakeResumeOutcome::Ready(resume)
        }
        other => other,
    }
}

#[cfg(test)]
pub fn take_over(file: &Path) -> Option<Resume> {
    match take_over_checked(file, || true) {
        TakeResumeOutcome::Ready(r) => Some(r),
        TakeResumeOutcome::Expired | TakeResumeOutcome::Invalid => None,
    }
}

#[cfg(windows)]
pub fn wait_process_exit(pid: u32, timeout: Duration) {
    if pid == 0 || pid == std::process::id() {
        return;
    }
    const PROCESS_SYNCHRONIZE: u32 = 0x0010_0000;
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(dw_desired_access: u32, b_inherit_handle: i32, dw_process_id: u32) -> isize;
        fn WaitForSingleObject(h_handle: isize, dw_milliseconds: u32) -> u32;
        fn CloseHandle(h_object: isize) -> i32;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if handle == 0 {
            return;
        }
        let ms = timeout.as_millis().min(u32::MAX as u128) as u32;
        WaitForSingleObject(handle, ms);
        CloseHandle(handle);
    }
}

#[cfg(not(windows))]
pub fn wait_process_exit(_pid: u32, _timeout: Duration) {}

pub const SW_SHOWMAXIMIZED: u32 = 3;
pub const SW_SHOWNOACTIVATE: u32 = 4;
pub const SW_SHOW: u32 = 5;
pub const SW_SHOWMINNOACTIVE: u32 = 7;

pub fn target_show_cmd(place: &WindowPlace) -> u32 {
    if place.minimized {
        SW_SHOWMINNOACTIVE
    } else if place.maximized {
        SW_SHOWMAXIMIZED
    } else if place.foreground {
        SW_SHOW
    } else {
        SW_SHOWNOACTIVATE
    }
}

/// Converts a `WINDOWPLACEMENT::rcNormalPosition` (workspace coords) into a slightly inset screen
/// probe rect for `MonitorFromRect`, so a few pixels of DWM drop shadow from an unplugged monitor
/// do not falsely pass the on-monitor check.
pub fn workspace_place_to_screen_probe(
    place: &WindowPlace,
    work_origin: (i32, i32),
) -> (i32, i32, i32, i32) {
    let left = place.x.saturating_add(work_origin.0);
    let top = place.y.saturating_add(work_origin.1);
    let right = left.saturating_add(place.w.min(i32::MAX as u32) as i32);
    let bottom = top.saturating_add(place.h.min(i32::MAX as u32) as i32);
    let inset_x = if right.saturating_sub(left) > 64 { 16 } else { 0 };
    let inset_y = if bottom.saturating_sub(top) > 64 { 16 } else { 0 };
    (
        left.saturating_add(inset_x),
        top.saturating_add(inset_y),
        right.saturating_sub(inset_x),
        bottom.saturating_sub(inset_y),
    )
}

#[cfg(windows)]
mod win_place {
    use super::*;
    use std::ffi::c_void;

    const WPF_RESTORETOMAXIMIZED: u32 = 0x0002;
    const SPI_GETWORKAREA: u32 = 0x0030;
    const MONITOR_DEFAULTTONULL: u32 = 0;
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOMOVE: u32 = 0x0002;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const GW_HWNDPREV: u32 = 3;
    const GWL_EXSTYLE: i32 = -20;
    const WS_EX_TOPMOST: isize = 0x0000_0008;
    /// Enough to find one that is still open after the switch.
    const MAX_ABOVE: usize = 8;
    const DWMWA_CLOAK: u32 = 13;

    #[repr(C)]
    #[derive(Default)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct WindowPlacement {
        length: u32,
        flags: u32,
        show_cmd: u32,
        pt_min_position: Point,
        pt_max_position: Point,
        rc_normal_position: Rect,
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetWindowPlacement(h_wnd: *mut c_void, lpwndpl: *mut WindowPlacement) -> i32;
        fn SetWindowPlacement(h_wnd: *mut c_void, lpwndpl: *const WindowPlacement) -> i32;
        fn GetForegroundWindow() -> *mut c_void;
        fn SetForegroundWindow(h_wnd: *mut c_void) -> i32;
        fn GetWindow(h_wnd: *mut c_void, u_cmd: u32) -> *mut c_void;
        fn GetWindowLongPtrW(h_wnd: *mut c_void, n_index: i32) -> isize;
        fn GetWindowThreadProcessId(h_wnd: *mut c_void, lpdw_process_id: *mut u32) -> u32;
        fn IsWindow(h_wnd: *mut c_void) -> i32;
        fn IsWindowVisible(h_wnd: *mut c_void) -> i32;
        fn SetWindowPos(
            h_wnd: *mut c_void,
            h_wnd_insert_after: *mut c_void,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            u_flags: u32,
        ) -> i32;
        fn SystemParametersInfoW(
            ui_action: u32,
            ui_param: u32,
            pv_param: *mut c_void,
            f_win_ini: u32,
        ) -> i32;
        fn MonitorFromRect(lprc: *const Rect, dw_flags: u32) -> *mut c_void;
    }

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(
            h_wnd: *mut c_void,
            dw_attribute: u32,
            pv_attribute: *const c_void,
            cb_attribute: u32,
        ) -> i32;
    }

    fn is_place_on_any_monitor(place: &WindowPlace) -> bool {
        let mut work = Rect::default();
        let work_origin = if unsafe {
            SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                (&mut work as *mut Rect).cast::<c_void>(),
                0,
            )
        } != 0
        {
            (work.left, work.top)
        } else {
            (0, 0)
        };
        let (left, top, right, bottom) = workspace_place_to_screen_probe(place, work_origin);
        let probe = Rect {
            left,
            top,
            right,
            bottom,
        };
        !unsafe { MonitorFromRect(&probe, MONITOR_DEFAULTTONULL) }.is_null()
    }

    /// An open, visible window of another program that a normal window can be placed behind.
    /// Going behind an always-on-top window could turn the window itself into one.
    fn is_usable_neighbour(hwnd: *mut c_void) -> bool {
        let mut pid = 0u32;
        unsafe {
            !hwnd.is_null()
                && IsWindow(hwnd) != 0
                && IsWindowVisible(hwnd) != 0
                && GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_TOPMOST == 0
                && GetWindowThreadProcessId(hwnd, &mut pid) != 0
                && pid != std::process::id()
        }
    }

    fn windows_above(hwnd: *mut c_void) -> Vec<i64> {
        let mut above = Vec::new();
        let mut cur = hwnd;
        // Bounded, because the order can change while it is read.
        for _ in 0..4096 {
            cur = unsafe { GetWindow(cur, GW_HWNDPREV) };
            if cur.is_null() || above.len() == MAX_ABOVE {
                break;
            }
            if is_usable_neighbour(cur) {
                above.push(cur as i64);
            }
        }
        above
    }

    pub fn capture_window_place(win: &tauri::WebviewWindow) -> Option<WindowPlace> {
        let hwnd = win.hwnd().ok()?.0 as *mut c_void;
        let foreground = unsafe { GetForegroundWindow() == hwnd };
        let visible = win.is_visible().unwrap_or(true);
        let maximized = win.is_maximized().unwrap_or(false);
        let minimized = win.is_minimized().unwrap_or(false);

        let mut wp = WindowPlacement {
            length: std::mem::size_of::<WindowPlacement>() as u32,
            ..Default::default()
        };
        if unsafe { GetWindowPlacement(hwnd, &mut wp) } == 0 {
            return None;
        }
        let w = (wp.rc_normal_position.right - wp.rc_normal_position.left).max(0) as u32;
        let h = (wp.rc_normal_position.bottom - wp.rc_normal_position.top).max(0) as u32;
        if w < 320 || h < 240 {
            return None;
        }
        Some(WindowPlace {
            x: wp.rc_normal_position.left,
            y: wp.rc_normal_position.top,
            w,
            h,
            maximized: maximized || wp.show_cmd == SW_SHOWMAXIMIZED,
            minimized,
            visible,
            foreground,
            above: Some(windows_above(hwnd)),
        })
    }

    /// Keeps the window off the screen while it is shown and placed, without hiding it.
    pub fn set_cloaked(hwnd: *mut c_void, cloaked: bool) {
        let value = i32::from(cloaked);
        unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_CLOAK,
                (&value as *const i32).cast::<c_void>(),
                std::mem::size_of::<i32>() as u32,
            );
        }
    }

    fn apply_placement(hwnd: *mut c_void, p: &WindowPlace) {
        let mut wp = WindowPlacement {
            length: std::mem::size_of::<WindowPlacement>() as u32,
            ..Default::default()
        };
        if unsafe { GetWindowPlacement(hwnd, &mut wp) } == 0 {
            return;
        }
        if p.w >= 320 && p.h >= 240 && is_place_on_any_monitor(p) {
            wp.rc_normal_position = Rect {
                left: p.x,
                top: p.y,
                right: p.x.saturating_add(p.w.min(i32::MAX as u32) as i32),
                bottom: p.y.saturating_add(p.h.min(i32::MAX as u32) as i32),
            };
        }
        wp.flags = if p.minimized && p.maximized {
            WPF_RESTORETOMAXIMIZED
        } else {
            0
        };
        wp.show_cmd = target_show_cmd(p);
        unsafe {
            SetWindowPlacement(hwnd, &wp);
        }
    }

    pub fn reveal_window_with_place(win: &tauri::WebviewWindow, place: Option<&WindowPlace>) {
        let (Some(p), Ok(handle)) = (place, win.hwnd()) else {
            let _ = win.show();
            return;
        };
        let hwnd = handle.0 as *mut c_void;
        let prev_fg = unsafe { GetForegroundWindow() };

        // `show()` has to be called even though `SetWindowPlacement` also shows the window: tao keeps
        // its own visible flag, and while that says "hidden" it hides the window again on the next
        // minimize, maximize or fullscreen.
        let take_keyboard = p.foreground && !p.minimized;
        set_cloaked(hwnd, true);
        if !take_keyboard {
            // Showing a window, above all maximized, also activates it. `WS_EX_NOACTIVATE` prevents
            // that, so no keystroke meant for the program in front gets lost.
            let _ = win.set_focusable(false);
        }
        let _ = win.show();
        if p.minimized {
            // tao does not write window styles while a window is minimized
            let _ = win.set_focusable(true);
        }
        apply_placement(hwnd, p);
        if !take_keyboard && !p.minimized {
            let _ = win.set_focusable(true);
        }
        if take_keyboard {
            unsafe {
                SetForegroundWindow(hwnd);
            }
            let _ = win.set_focus();
        } else {
            unsafe {
                if !prev_fg.is_null() && prev_fg != hwnd && GetForegroundWindow() == hwnd {
                    SetForegroundWindow(prev_fg);
                }
            }
            if !p.minimized {
                // Back to where it was in the pile, also while the screen is locked and no program is
                // in front. Without a neighbour left to go by: right behind the program in front.
                let behind = p
                    .above
                    .iter()
                    .flatten()
                    .map(|&h| h as *mut c_void)
                    .chain(std::iter::once(prev_fg))
                    .find(|&h| h != hwnd && is_usable_neighbour(h));
                if let Some(behind) = behind {
                    unsafe {
                        SetWindowPos(
                            hwnd,
                            behind,
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                    }
                }
            }
        }
        set_cloaked(hwnd, false);
    }
}

/// Hides a window from the screen while it counts as visible, so its page can draw.
#[cfg(windows)]
pub fn cloak_window(win: &tauri::WebviewWindow, cloaked: bool) {
    if let Ok(handle) = win.hwnd() {
        win_place::set_cloaked(handle.0 as _, cloaked);
    }
}

#[cfg(not(windows))]
pub fn cloak_window(_win: &tauri::WebviewWindow, _cloaked: bool) {}

#[cfg(windows)]
pub fn capture_window_place(win: &tauri::WebviewWindow) -> Option<WindowPlace> {
    win_place::capture_window_place(win)
}

#[cfg(not(windows))]
pub fn capture_window_place(win: &tauri::WebviewWindow) -> Option<WindowPlace> {
    let pos = win.outer_position().ok()?;
    let size = win.inner_size().ok()?;
    Some(WindowPlace {
        x: pos.x,
        y: pos.y,
        w: size.width,
        h: size.height,
        maximized: win.is_maximized().unwrap_or(false),
        minimized: win.is_minimized().unwrap_or(false),
        visible: win.is_visible().unwrap_or(true),
        foreground: false,
        above: None,
    })
}

#[cfg(windows)]
fn reveal_window_with_place(win: &tauri::WebviewWindow, place: Option<&WindowPlace>) {
    win_place::reveal_window_with_place(win, place);
}

#[cfg(not(windows))]
fn reveal_window_with_place(win: &tauri::WebviewWindow, place: Option<&WindowPlace>) {
    if let Some(p) = place {
        if p.w >= 320 && p.h >= 240 {
            let _ = win.set_size(tauri::PhysicalSize::new(p.w, p.h));
        }
        let _ = win.set_position(tauri::PhysicalPosition::new(p.x, p.y));
    }
    let _ = win.show();
    if let Some(p) = place {
        if p.minimized {
            let _ = win.minimize();
        } else if p.maximized {
            let _ = win.maximize();
        }
    }
}

/// Shows the window once, at its old place after an update. Called when the page has drawn the files
/// it was started with, or by the fallback timer.
pub fn show_main_window(app: &tauri::AppHandle) {
    let state = app.state::<AppState>();
    if state.window_shown.swap(true, Ordering::SeqCst) {
        return;
    }
    let place = state.resume_place.lock().unwrap().take();
    let app_for_ui = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(win) = app_for_ui.get_webview_window("main") {
            reveal_window_with_place(&win, place.as_ref());
            let st = app_for_ui.state::<AppState>();
            window_ipc::register_window_and_start_server(
                app_for_ui.clone(),
                &win,
                Arc::clone(&st.window_ipc),
                Arc::clone(&st.manager),
            );
        }
    });
    if !state.deferred_startup_done.swap(true, Ordering::SeqCst) {
        updater::start(app.clone());
        crate::update_prompt::spawn_reminder(app.clone());
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenDocsSnapshot {
    pub pdf_ids: BTreeSet<String>,
    pub md_ids: BTreeSet<String>,
    pub any_dirty: bool,
}

/// Pure comparison used before and after `wait_taken` so any edit, close, or newly opened file
/// during the handoff window aborts the exit and keeps the old window alive.
pub fn handoff_state_unchanged(before: &OpenDocsSnapshot, after: &OpenDocsSnapshot) -> bool {
    !before.any_dirty
        && !after.any_dirty
        && before.pdf_ids == after.pdf_ids
        && before.md_ids == after.md_ids
}

fn snapshot_open_docs(state: &AppState) -> OpenDocsSnapshot {
    let (pdf_ids, pdf_dirty) = state.manager.open_doc_ids();
    let (md_ids, md_dirty) = state.md_manager.open_doc_ids();
    OpenDocsSnapshot {
        pdf_ids,
        md_ids,
        any_dirty: pdf_dirty || md_dirty,
    }
}

struct InProgressGuard<'a>(&'a std::sync::atomic::AtomicBool);
impl Drop for InProgressGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

#[tauri::command]
pub async fn switch_to_new_version(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    tabs: Vec<SwitchTabInput>,
    active: usize,
) -> Result<(), String> {
    if state.handoff_in_progress.swap(true, Ordering::SeqCst) {
        return Err("in_progress".into());
    }
    let _guard = InProgressGuard(&state.handoff_in_progress);

    // Snapshot open documents and dirty state before launching the new process.
    let before = snapshot_open_docs(&state);
    if before.any_dirty {
        return Err("unsaved".into());
    }
    for tab in &tabs {
        if tab.path.trim().is_empty() {
            return Err("unsaved".into());
        }
    }

    let exe = startup_exe().ok_or_else(|| "missing_exe".to_string())?;
    let passwords: Vec<Option<String>> = tabs
        .iter()
        .map(|tab| {
            tab.password.clone().or_else(|| {
                tab.doc_id
                    .as_deref()
                    .and_then(|id| state.manager.get_doc_password(id))
            })
        })
        .collect();
    let safe_active = if tabs.is_empty() {
        0
    } else {
        active.min(tabs.len() - 1)
    };
    let window_place = app
        .get_webview_window("main")
        .and_then(|w| capture_window_place(&w));

    let mut child = tauri::async_runtime::spawn_blocking(move || {
        validate_tab_files_exist(&tabs)?;
        check_new_exe(&exe, env!("CARGO_PKG_VERSION"))?;
        let resume_tabs: Vec<ResumeTab> = tabs
            .into_iter()
            .zip(passwords)
            .map(|(tab, password)| ResumeTab {
                path: tab.path,
                password,
                page: tab.page,
                zoom: tab.zoom,
                md_view: tab.md_view,
            })
            .collect();
        let dir = resume_dir().ok_or_else(|| "missing_localappdata".to_string())?;
        let resume = Resume {
            at: unix_now(),
            old_pid: std::process::id(),
            window: window_place,
            tabs: resume_tabs,
            active: safe_active,
        };
        let resume_file = write_resume(&dir, &resume).map_err(|e| format!("write_failed: {e}"))?;
        let spawn_res = Command::new(&exe)
            .arg("--resume")
            .arg(&resume_file)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let mut child = match spawn_res {
            Ok(c) => c,
            Err(e) => {
                let _ = fs::remove_file(&resume_file);
                return Err(format!("spawn_failed: {e}"));
            }
        };
        if !wait_taken(&resume_file, &mut child, TAKE_OVER_TIMEOUT) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_file(&resume_file);
            return Err("takeover_failed".to_string());
        }
        Ok(child)
    })
    .await
    .map_err(|e| e.to_string())??;

    // Final safety check after takeover: while the child is still waiting for old_pid to exit
    // (before creating any window), verify nothing became dirty or changed in the open doc set.
    let after = snapshot_open_docs(&state);
    if !handoff_state_unchanged(&before, &after) {
        let _ = child.kill();
        let _ = child.wait();
        return Err("changed".to_string());
    }

    // Takeover succeeded and state is unchanged: release primary mutex, unregister peer IPC, and exit.
    let _ = state.instance_guard.lock().unwrap().take();
    window_ipc::unregister_self();
    app.exit(0);
    Ok(())
}

#[tauri::command]
pub fn get_resume_tabs(state: tauri::State<'_, AppState>) -> Option<ResumeTabsPayload> {
    state.resume_tabs.lock().unwrap().take()
}

#[tauri::command]
pub fn window_ready(app: tauri::AppHandle) {
    show_main_window(&app);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join(format!("rustpdf-handoff-{name}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample(at: i64) -> Resume {
        Resume {
            at,
            old_pid: 4242,
            window: Some(WindowPlace {
                x: -1600,
                y: 80,
                w: 1360,
                h: 860,
                maximized: false,
                minimized: false,
                visible: true,
                foreground: true,
                above: Some(vec![0x1234, 0x5678]),
            }),
            tabs: vec![
                ResumeTab {
                    path: r"C:\Docs\one.pdf".into(),
                    password: None,
                    page: 3,
                    zoom: 1.25,
                    md_view: None,
                },
                ResumeTab {
                    path: r"C:\Docs\secret.pdf".into(),
                    password: Some("s3cr3t".into()),
                    page: 0,
                    zoom: 1.0,
                    md_view: None,
                },
            ],
            active: 1,
        }
    }

    #[test]
    fn resume_taken_once_and_stale_or_broken_removed() {
        let dir = temp_dir("once");
        let file = write_resume(&dir, &sample(1000)).unwrap();
        assert!(file.is_file());
        assert_eq!(take_resume(&file, 1010), Some(sample(1000)));
        assert!(!file.exists());
        assert_eq!(take_resume(&file, 1010), None);

        // Stale (> 5 minutes) is ignored and removed
        let stale = write_resume(&dir, &sample(1000)).unwrap();
        assert_eq!(take_resume(&stale, 1000 + 301), None);
        assert!(!stale.exists());

        // Corrupt JSON is rejected and NOT removed (so old window stays alive when child exits).
        let corrupt = dir.join("corrupt.json");
        std::fs::write(&corrupt, b"{\"at\":").unwrap();
        assert_eq!(take_resume(&corrupt, 1000), None);
        assert!(corrupt.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    fn hold_child() -> Child {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        Command::new("cmd")
            .args(["/d", "/q"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    }

    #[cfg(windows)]
    #[test]
    fn wait_taken_handles_timeout_takeover_and_early_child_exit() {
        let dir = temp_dir("wait");
        let mut child = hold_child();

        // Timeout while child is alive and resume file still exists -> false
        let f1 = write_resume(&dir, &sample(1000)).unwrap();
        assert!(!wait_taken(&f1, &mut child, Duration::from_millis(160)));
        let _ = std::fs::remove_file(&f1);

        // File removed by new process -> true
        let f2 = write_resume(&dir, &sample(1000)).unwrap();
        let f2_bg = f2.clone();
        let remover = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(120));
            std::fs::remove_file(f2_bg).unwrap();
        });
        assert!(wait_taken(&f2, &mut child, Duration::from_secs(10)));
        remover.join().unwrap();

        // Child crashes/exits immediately -> returns false well before timeout
        let f3 = write_resume(&dir, &sample(1000)).unwrap();
        let _ = child.kill();
        let _ = child.wait();
        let t = Instant::now();
        assert!(!wait_taken(&f3, &mut child, Duration::from_secs(15)));
        assert!(t.elapsed() < Duration::from_secs(3));
        let _ = std::fs::remove_file(&f3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn check_new_exe_rejects_non_newer_or_missing() {
        let me = std::env::current_exe().unwrap();
        assert!(check_new_exe(&me, "0.0.1").is_err());
        assert!(check_new_exe(Path::new(r"C:\nonexistent-rustpdf\rustpdf.exe"), "0.0.1").is_err());
        assert_eq!(
            verify_version_output("rustpdf 1.0.1\r\n", "1.0.0"),
            Ok("1.0.1".to_string())
        );
        assert!(verify_version_output("rustpdf 1.0.0\n", "1.0.0").is_err());
        assert!(verify_version_output("rustpdf 0.9.9\n", "1.0.0").is_err());
        assert!(verify_version_output("other 9.9.9\n", "1.0.0").is_err());
    }

    #[cfg(windows)]
    #[test]
    fn take_over_waits_for_old_pid_to_exit() {
        let dir = temp_dir("takeover");
        let mut old = hold_child();
        let old_stdin = old.stdin.take();
        let mut s = sample(unix_now());
        s.old_pid = old.id();
        let file = write_resume(&dir, &s).unwrap();
        let closer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(450));
            drop(old_stdin);
        });
        let t = Instant::now();
        assert!(take_over(&file).is_some());
        assert!(t.elapsed() >= Duration::from_millis(350), "{:?}", t.elapsed());
        closer.join().unwrap();
        let _ = old.wait();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_docs_snapshot_detects_dirty_or_changed_doc_set() {
        use std::collections::BTreeSet;
        let ids = |items: &[&str]| -> BTreeSet<String> {
            items.iter().map(|s| s.to_string()).collect()
        };
        let base = OpenDocsSnapshot {
            pdf_ids: ids(&["pdf-1", "pdf-2"]),
            md_ids: ids(&["md-1"]),
            any_dirty: false,
        };
        // Identical clean snapshots -> unchanged
        assert!(handoff_state_unchanged(&base, &base.clone()));
        // Any dirty before or after -> changed
        assert!(!handoff_state_unchanged(
            &base,
            &OpenDocsSnapshot { any_dirty: true, ..base.clone() }
        ));
        assert!(!handoff_state_unchanged(
            &OpenDocsSnapshot { any_dirty: true, ..base.clone() },
            &base
        ));
        // Added PDF -> changed
        assert!(!handoff_state_unchanged(
            &base,
            &OpenDocsSnapshot { pdf_ids: ids(&["pdf-1", "pdf-2", "pdf-3"]), ..base.clone() }
        ));
        // Closed PDF -> changed
        assert!(!handoff_state_unchanged(
            &base,
            &OpenDocsSnapshot { pdf_ids: ids(&["pdf-1"]), ..base.clone() }
        ));
        // Added Markdown -> changed
        assert!(!handoff_state_unchanged(
            &base,
            &OpenDocsSnapshot { md_ids: ids(&["md-1", "md-2"]), ..base.clone() }
        ));
        // Swapped doc_id -> changed
        assert!(!handoff_state_unchanged(
            &base,
            &OpenDocsSnapshot { pdf_ids: ids(&["pdf-1", "pdf-9"]), ..base.clone() }
        ));
    }

    #[test]
    fn window_place_deserializes_legacy_without_foreground_field() {
        let legacy = r#"{"x":10,"y":20,"w":1200,"h":800,"maximized":false,"minimized":false,"visible":true}"#;
        let parsed: WindowPlace = serde_json::from_str(legacy).unwrap();
        assert_eq!(parsed.x, 10);
        assert_eq!(parsed.w, 1200);
        assert!(!parsed.foreground);
        assert_eq!(parsed.above, None);
        assert_eq!(target_show_cmd(&parsed), SW_SHOWNOACTIVATE);
        assert_eq!(
            target_show_cmd(&WindowPlace { foreground: true, ..parsed.clone() }),
            SW_SHOW
        );
        assert_eq!(
            target_show_cmd(&WindowPlace { maximized: true, ..parsed.clone() }),
            SW_SHOWMAXIMIZED
        );
        assert_eq!(
            target_show_cmd(&WindowPlace { minimized: true, maximized: true, ..parsed.clone() }),
            SW_SHOWMINNOACTIVE
        );
        // Top taskbar (work_origin = (0, 40)) shifts workspace rect to screen coords with 16px inset
        assert_eq!(
            workspace_place_to_screen_probe(&parsed, (0, 40)),
            (26, 76, 1194, 844)
        );
    }

    #[test]
    fn take_resume_checked_keeps_file_when_pdfium_or_json_fails_and_deletes_expired() {
        let dir = temp_dir("checked");

        // 1. PDFium fails to load -> returns Invalid and DOES NOT delete file
        let f_pdfium = write_resume(&dir, &sample(1000)).unwrap();
        assert_eq!(
            take_resume_checked(&f_pdfium, 1010, || false),
            TakeResumeOutcome::Invalid
        );
        assert!(f_pdfium.exists(), "must not delete resume file if PDFium fails");

        // 2. Corrupt JSON -> returns Invalid and DOES NOT delete file
        let f_corrupt = dir.join("bad.json");
        std::fs::write(&f_corrupt, b"{\"at\":").unwrap();
        assert_eq!(
            take_resume_checked(&f_corrupt, 1010, || true),
            TakeResumeOutcome::Invalid
        );
        assert!(f_corrupt.exists(), "must not delete corrupt resume file");

        // 3. Missing file -> returns Invalid
        assert_eq!(
            take_resume_checked(&dir.join("missing.json"), 1010, || true),
            TakeResumeOutcome::Invalid
        );

        // 4. Expired (> 5 min) -> deletes file and returns Expired
        let f_expired = write_resume(&dir, &sample(1000)).unwrap();
        assert_eq!(
            take_resume_checked(&f_expired, 1000 + 301, || true),
            TakeResumeOutcome::Expired
        );
        assert!(!f_expired.exists(), "expired resume file must be deleted");

        // 5. Valid & fresh -> deletes file and returns Ready
        let f_ok = write_resume(&dir, &sample(1000)).unwrap();
        assert_eq!(
            take_resume_checked(&f_ok, 1010, || true),
            TakeResumeOutcome::Ready(sample(1000))
        );
        assert!(!f_ok.exists(), "consumed resume file must be deleted");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cleanup_stale_resume_files_removes_old_and_keeps_recent() {
        let dir = temp_dir("stale-cleanup");
        let old_json = dir.join("old.json");
        let old_tmp = dir.join("old.json.tmp");
        let fresh_json = dir.join("fresh.json");
        let other_txt = dir.join("note.txt");
        std::fs::write(&old_json, b"{}").unwrap();
        std::fs::write(&old_tmp, b"{}").unwrap();
        std::fs::write(&fresh_json, b"{}").unwrap();
        std::fs::write(&other_txt, b"keep").unwrap();

        let now = unix_now();
        // Backdate old.json and old.json.tmp by 10 minutes
        let ten_min_ago = SystemTime::now() - Duration::from_secs(600);
        for p in [&old_json, &old_tmp] {
            let f = OpenOptions::new().write(true).open(p).unwrap();
            f.set_modified(ten_min_ago).unwrap();
        }

        cleanup_stale_resume_files(&dir, now);

        assert!(!old_json.exists(), "old .json must be removed");
        assert!(!old_tmp.exists(), "old .json.tmp must be removed");
        assert!(fresh_json.exists(), "recent .json must be kept");
        assert!(other_txt.exists(), "non-resume file must be kept");

        // Real junction pointing at another dir with an old .json must NOT be traversed.
        #[cfg(windows)]
        {
            let target = temp_dir("junction-target");
            let victim = target.join("victim.json");
            std::fs::write(&victim, b"{}").unwrap();
            let f = OpenOptions::new().write(true).open(&victim).unwrap();
            f.set_modified(ten_min_ago).unwrap();
            let link = dir.join("link-resume");
            let out = Command::new("cmd")
                .args(["/c", "mklink", "/J", &link.to_string_lossy(), &target.to_string_lossy()])
                .output()
                .unwrap();
            assert!(out.status.success());
            cleanup_stale_resume_files(&link, now);
            assert!(victim.exists(), "junction target must never be touched");
            let _ = std::fs::remove_dir(&link);
            let _ = std::fs::remove_dir_all(&target);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn validate_tab_files_exist_rejects_missing_and_directories() {
        let dir = temp_dir("validate-tabs");
        let ok_file = dir.join("doc.pdf");
        std::fs::write(&ok_file, b"%PDF-1.4\n").unwrap();

        let ok_tabs = vec![SwitchTabInput {
            doc_id: None,
            path: ok_file.to_string_lossy().to_string(),
            password: None,
            page: 0,
            zoom: 1.0,
            md_view: None,
        }];
        assert_eq!(validate_tab_files_exist(&ok_tabs), Ok(()));

        let missing_tabs = vec![SwitchTabInput {
            doc_id: None,
            path: dir.join("gone.pdf").to_string_lossy().to_string(),
            password: None,
            page: 0,
            zoom: 1.0,
            md_view: None,
        }];
        assert_eq!(
            validate_tab_files_exist(&missing_tabs),
            Err("missing_file".to_string())
        );

        let dir_tabs = vec![SwitchTabInput {
            doc_id: None,
            path: dir.to_string_lossy().to_string(),
            password: None,
            page: 0,
            zoom: 1.0,
            md_view: None,
        }];
        assert_eq!(
            validate_tab_files_exist(&dir_tabs),
            Err("missing_file".to_string())
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resume_tab_preserves_optional_md_view() {
        let dir = temp_dir("md-view");
        let mut s = sample(1000);
        s.tabs.push(ResumeTab {
            path: r"C:\Docs\notes.md".into(),
            password: None,
            page: 0,
            zoom: 1.0,
            md_view: Some("split".into()),
        });
        let file = write_resume(&dir, &s).unwrap();
        let taken = take_resume(&file, 1005).unwrap();
        assert_eq!(taken.tabs[0].md_view, None);
        assert_eq!(taken.tabs[2].md_view.as_deref(), Some("split"));

        // Legacy JSON without md_view still deserializes cleanly with md_view: None
        let legacy = r#"{"path":"C:\\Docs\\old.md","password":null,"page":0,"zoom":1.0}"#;
        let parsed: ResumeTab = serde_json::from_str(legacy).unwrap();
        assert_eq!(parsed.md_view, None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn test_l5_a11_write_resume_rejects_junction_dir() {
        let target = temp_dir("write-resume-junc-target");
        let link = std::env::temp_dir().join(format!(
            "rustpdf-write-resume-junc-link-{}",
            uuid::Uuid::new_v4()
        ));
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
        assert!(out.status.success(), "mklink /J failed");

        let res = write_resume(&link, &sample(2000));
        assert!(
            res.is_err(),
            "A11: write_resume MUST reject a junction/symlink directory (got {:?})",
            res
        );
        assert_eq!(
            std::fs::read_dir(&target).unwrap().count(),
            0,
            "A11: write_resume must not write any password-bearing file into junction target!"
        );

        let _ = std::fs::remove_dir(&link);
        let _ = std::fs::remove_dir_all(&target);
    }
}
