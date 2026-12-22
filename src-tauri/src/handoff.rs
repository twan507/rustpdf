//! Seamless handoff from an older running window to the newly installed version.
//!
//! 1. The old window verifies the newly installed exe with `--version` before changing anything.
//! 2. It writes the open tab list (paths, pages, zooms, passwords) and window placement to
//!    `%LOCALAPPDATA%\RustPDF\resume\<uuid>.json` and launches `<exe> --resume <file>`.
//! 3. The new process reads and deletes the resume file (signaling takeover), waits for the old
//!    PID to exit, claims the single-instance mutex/pipe if free, loads the active tab while hidden,
//!    then reveals the window at the exact previous position.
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

/// Main window placement in physical pixels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowPlace {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub maximized: bool,
    pub minimized: bool,
    pub visible: bool,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct ResumeTab {
    pub path: String,
    pub password: Option<String>,
    pub page: usize,
    pub zoom: f64,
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
    fs::create_dir_all(dir)?;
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

/// Reads and deletes the resume file. Always deletes it (even when corrupt or expired),
/// because the old process watches for the file's disappearance.
pub fn take_resume(file: &Path, now: i64) -> Option<Resume> {
    let parsed = fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Resume>(&bytes).ok())
        .filter(|r| (now - r.at).abs() <= RESUME_MAX_AGE_SECS);
    let _ = fs::remove_file(file);
    parsed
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

/// New process: consumes the resume file (signaling the old process to exit), then waits for `old_pid`.
pub fn take_over(file: &Path) -> Option<Resume> {
    let resume = take_resume(file, unix_now())?;
    wait_process_exit(resume.old_pid, OLD_EXIT_TIMEOUT);
    Some(resume)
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

#[cfg(windows)]
pub fn capture_window_place(win: &tauri::WebviewWindow) -> Option<WindowPlace> {
    use std::ffi::c_void;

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
    }

    let visible = win.is_visible().unwrap_or(true);
    let maximized = win.is_maximized().unwrap_or(false);
    let minimized = win.is_minimized().unwrap_or(false);

    if let Ok(hwnd) = win.hwnd() {
        let mut wp = WindowPlacement {
            length: std::mem::size_of::<WindowPlacement>() as u32,
            ..Default::default()
        };
        if unsafe { GetWindowPlacement(hwnd.0 as *mut c_void, &mut wp) } != 0 {
            let w = (wp.rc_normal_position.right - wp.rc_normal_position.left).max(0) as u32;
            let h = (wp.rc_normal_position.bottom - wp.rc_normal_position.top).max(0) as u32;
            if w >= 320 && h >= 240 {
                return Some(WindowPlace {
                    x: wp.rc_normal_position.left,
                    y: wp.rc_normal_position.top,
                    w,
                    h,
                    maximized,
                    minimized,
                    visible,
                });
            }
        }
    }

    let pos = win.outer_position().ok()?;
    let size = win.inner_size().ok()?;
    Some(WindowPlace {
        x: pos.x,
        y: pos.y,
        w: size.width,
        h: size.height,
        maximized,
        minimized,
        visible,
    })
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
    })
}

pub fn apply_window_place(win: &tauri::WebviewWindow, place: &WindowPlace) {
    if place.w >= 320 && place.h >= 240 {
        let _ = win.set_size(tauri::PhysicalSize::new(place.w, place.h));
    }
    let _ = win.set_position(tauri::PhysicalPosition::new(place.x, place.y));
}

pub fn finish_resume_show(app: &tauri::AppHandle) {
    let state = app.state::<AppState>();
    if state.resume_shown.swap(true, Ordering::SeqCst) {
        return;
    }
    let place = state.resume_place.lock().unwrap().take();
    let app_for_ui = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(win) = app_for_ui.get_webview_window("main") {
            let _ = win.show();
            if let Some(ref p) = place {
                if p.maximized {
                    let _ = win.maximize();
                } else if p.minimized {
                    let _ = win.minimize();
                }
            }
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
    let resume_tabs: Vec<ResumeTab> = tabs
        .into_iter()
        .map(|tab| {
            let password = tab.password.or_else(|| {
                tab.doc_id
                    .as_deref()
                    .and_then(|id| state.manager.get_doc_password(id))
            });
            ResumeTab {
                path: tab.path,
                password,
                page: tab.page,
                zoom: tab.zoom,
            }
        })
        .collect();
    let safe_active = if resume_tabs.is_empty() {
        0
    } else {
        active.min(resume_tabs.len() - 1)
    };
    let window_place = app
        .get_webview_window("main")
        .and_then(|w| capture_window_place(&w));

    let mut child = tauri::async_runtime::spawn_blocking(move || {
        check_new_exe(&exe, env!("CARGO_PKG_VERSION"))?;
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
    let payload = state.resume_tabs.lock().unwrap().take();
    if payload.is_some() {
        let mut fs = state.forward_state.lock().unwrap();
        fs.frontend_ready = true;
    }
    payload
}

#[tauri::command]
pub fn resume_window_ready(app: tauri::AppHandle) {
    finish_resume_show(&app);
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
            }),
            tabs: vec![
                ResumeTab {
                    path: r"C:\Docs\one.pdf".into(),
                    password: None,
                    page: 3,
                    zoom: 1.25,
                },
                ResumeTab {
                    path: r"C:\Docs\secret.pdf".into(),
                    password: Some("s3cr3t".into()),
                    page: 0,
                    zoom: 1.0,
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

        // Corrupt JSON is ignored and removed
        let corrupt = dir.join("corrupt.json");
        std::fs::write(&corrupt, b"{\"at\":").unwrap();
        assert_eq!(take_resume(&corrupt, 1000), None);
        assert!(!corrupt.exists());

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
}
