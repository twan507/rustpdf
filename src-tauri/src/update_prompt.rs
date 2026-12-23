//! Update reminder window (`rustpdf.exe update-prompt` and in-app reminder).
//!
//! - When RustPDF is not open, the `RustPDF Update Reminder` scheduled task runs
//!   `rustpdf.exe update-prompt` in the logged-in user session. It exits immediately unless a
//!   newer verified installer is ready, reminders are enabled, the user has used RustPDF before,
//!   snooze has expired, and no RustPDF window is open.
//! - When RustPDF is open, the primary window polls `update.json` every 3 seconds (starting 20s
//!   after launch) and opens the same `update.html` window.
//! - The reminder is for automatic checks only. While the user checks by hand ([`ManualCheck`]) it
//!   stays shut, and the version they then see on screen is put off for a day.

use crate::commands::{self, AppState};
use crate::update_state::{read_state, MachineDirs, MachineState};
use crate::updater::{self, is_newer, UpdateService};
use crate::{handoff, single_instance, window_ipc};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tauri::{Emitter, Manager};

pub const WINDOW_LABEL: &str = "update-prompt";
pub const PROMPT_MUTEX: &str = r"Local\RustPDF_UpdatePrompt";
/// Held by whichever RustPDF window is running a check the user started.
const MANUAL_CHECK_MUTEX: &str = r"Local\RustPDF_ManualUpdateCheck";
const REMIND_FILE: &str = "update_remind.json";
pub const REMIND_EVERY_SECS: i64 = 24 * 60 * 60;
const FIRST_LOOK: Duration = Duration::from_secs(20);
const LOOK_EVERY: Duration = Duration::from_secs(3);
const SCREEN_POLL: Duration = Duration::from_secs(60);
const WAIT_FOR_SCREEN: Duration = Duration::from_secs(6 * 60 * 60);
/// The window stays hidden until its page is drawn. A page that never gets there is closed again.
const PAGE_LOAD_LIMIT: Duration = Duration::from_secs(30);
/// WebView2 paints its first frame only once the window counts as visible.
const FIRST_PAINT: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Remind {
    pub version: String,
    pub until: i64,
}

#[derive(Debug, Clone, Copy)]
pub struct PromptCheck<'a> {
    pub url_enabled: bool,
    pub app_data_exists: bool,
    pub reminders_enabled: bool,
    pub app_running: bool,
    pub state: &'a MachineState,
    pub current_version: &'a str,
    pub installer_exists: bool,
    pub remind: Option<&'a Remind>,
    pub now: i64,
}

#[derive(Debug, Clone, Copy)]
pub struct InAppReminderCheck<'a> {
    pub reminders_enabled: bool,
    pub prompt_busy: bool,
    pub service_installing: bool,
    pub window_open: bool,
    pub standalone_held: bool,
    pub manual_check: bool,
    pub ready_version: Option<&'a str>,
    pub remind: Option<&'a Remind>,
    pub screen_free: bool,
    pub now: i64,
}

/// Pure decision function for whether the primary window should open the in-app reminder window.
pub fn should_show_in_app_reminder(c: &InAppReminderCheck<'_>) -> bool {
    if !c.reminders_enabled
        || c.prompt_busy
        || c.service_installing
        || c.window_open
        || c.standalone_held
        || c.manual_check
        || !c.screen_free
    {
        return false;
    }
    let Some(ver) = c.ready_version else {
        return false;
    };
    is_due(c.remind, ver, c.now)
}

/// Returns true when the user should be reminded about `version` at `now`.
/// A different version reminds immediately; an `until` farther than 24h ahead indicates
/// past clock skew and is also treated as due.
pub fn is_due(remind: Option<&Remind>, version: &str, now: i64) -> bool {
    let Some(r) = remind else {
        return true;
    };
    r.version != version || now >= r.until || r.until - now > REMIND_EVERY_SECS
}

/// Pure decision function for whether `rustpdf.exe update-prompt` should show a reminder window.
pub fn should_prompt(c: &PromptCheck<'_>) -> bool {
    if !c.url_enabled || !c.app_data_exists || !c.reminders_enabled || c.app_running {
        return false;
    }
    if c.state
        .installed
        .as_ref()
        .is_some_and(|i| i.ok && is_newer(&i.version, c.current_version))
    {
        return false;
    }
    let Some(ready) = c.state.ready.as_ref() else {
        return false;
    };
    if !c.installer_exists || !is_newer(&ready.version, c.current_version) {
        return false;
    }
    is_due(c.remind, &ready.version, c.now)
}

pub fn read_remind(app_data: &Path) -> Option<Remind> {
    let raw = fs::read(app_data.join(REMIND_FILE)).ok()?;
    serde_json::from_slice(&raw).ok()
}

pub fn save_remind(app_data: &Path, version: &str, now: i64) -> std::io::Result<()> {
    fs::create_dir_all(app_data)?;
    let remind = Remind {
        version: version.to_string(),
        until: now + REMIND_EVERY_SECS,
    };
    let bytes = serde_json::to_vec(&remind)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let dest = app_data.join(REMIND_FILE);
    let tmp = app_data.join(format!(
        "{REMIND_FILE}.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let write_ok = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .and_then(|mut f| f.write_all(&bytes))
        .is_ok();
    if write_ok && fs::rename(&tmp, &dest).is_ok() {
        return Ok(());
    }
    let _ = fs::remove_file(&tmp);
    fs::write(&dest, &bytes)
}

#[cfg(windows)]
fn screen_free() -> bool {
    use windows::Win32::UI::Shell::{
        SHQueryUserNotificationState, QUNS_BUSY, QUNS_NOT_PRESENT, QUNS_PRESENTATION_MODE,
        QUNS_RUNNING_D3D_FULL_SCREEN,
    };
    match unsafe { SHQueryUserNotificationState() } {
        Ok(state) => ![
            QUNS_NOT_PRESENT,
            QUNS_BUSY,
            QUNS_RUNNING_D3D_FULL_SCREEN,
            QUNS_PRESENTATION_MODE,
        ]
        .contains(&state),
        Err(_) => true,
    }
}

#[cfg(not(windows))]
fn screen_free() -> bool {
    true
}

pub struct PromptCtx {
    app_data: Option<PathBuf>,
    in_app: bool,
    busy: AtomicBool,
    done: AtomicBool,
}

impl PromptCtx {
    pub fn in_app(app_data: Option<PathBuf>) -> Self {
        Self {
            app_data,
            in_app: true,
            busy: AtomicBool::new(false),
            done: AtomicBool::new(false),
        }
    }

    pub fn standalone(app_data: PathBuf) -> Self {
        Self {
            app_data: Some(app_data),
            in_app: false,
            busy: AtomicBool::new(false),
            done: AtomicBool::new(false),
        }
    }

    fn is_busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }

    pub(crate) fn set_busy(&self, value: bool) {
        self.busy.store(value, Ordering::SeqCst);
    }

    fn is_done(&self) -> bool {
        self.done.load(Ordering::SeqCst)
    }
}

fn current_offer_for(app: &tauri::AppHandle, in_app: bool) -> (Option<String>, &'static str, bool, bool) {
    if in_app {
        let svc = app.state::<UpdateService>();
        let info = svc.info();
        let installed = info.state == "installed";
        let busy = info.state == "installing" || svc.is_installing();
        let ver = info.new_version;
        return (ver, info.mode, installed, busy);
    }
    let Some(dirs) = MachineDirs::system() else {
        return (None, "service", false, false);
    };
    let state = read_state(&dirs);
    let current = env!("CARGO_PKG_VERSION");
    if let Some(inst) = state
        .installed
        .as_ref()
        .filter(|i| i.ok && is_newer(&i.version, current))
    {
        return (Some(inst.version.clone()), "service", true, false);
    }
    let ver = state
        .ready
        .as_ref()
        .filter(|r| is_newer(&r.version, current) && updater::ready_file_present(&dirs, &state))
        .map(|r| r.version.clone());
    (ver, "service", false, false)
}

fn open_window(app: &tauri::AppHandle) {
    if app.get_webview_window(WINDOW_LABEL).is_some() {
        return;
    }
    // Same colours as `--nen` in cua-so.css (`#20242c` dark, `#ffffff` light)
    let background = if commands::load_user_preferences().theme == "dark" {
        tauri::window::Color(0x20, 0x24, 0x2c, 0xff)
    } else {
        tauri::window::Color(0xff, 0xff, 0xff, 0xff)
    };
    let built = tauri::WebviewWindowBuilder::new(
        app,
        WINDOW_LABEL,
        tauri::WebviewUrl::App("update.html".into()),
    )
    .title("RustPDF")
    .inner_size(380.0, 188.0)
    .shadow(true)
    .resizable(false)
    .maximizable(false)
    .minimizable(false)
    .decorations(false)
    .always_on_top(true)
    .background_color(background)
    .visible(false)
    .focused(false)
    .center()
    .build();
    if built.is_err() {
        return;
    }
    let handle = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(PAGE_LOAD_LIMIT);
        let stuck = handle
            .get_webview_window(WINDOW_LABEL)
            .is_some_and(|w| !w.is_visible().unwrap_or(true));
        if stuck {
            close_window(&handle);
        }
    });
}

/// Called by the page once its text is drawn, so the window never appears as an empty panel.
#[tauri::command]
pub fn prompt_ready(app: tauri::AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some(win) = handle.get_webview_window(WINDOW_LABEL) else {
            return;
        };
        if win.is_visible().unwrap_or(false) {
            return;
        }
        // Showing a window also activates it. The reminder must not take the keyboard.
        handoff::cloak_window(&win, true);
        let _ = win.set_focusable(false);
        let _ = win.show();
        let _ = win.set_focusable(true);
        std::thread::spawn(move || {
            std::thread::sleep(FIRST_PAINT);
            handoff::cloak_window(&win, false);
        });
    });
}

fn close_window(app: &tauri::AppHandle) {
    if app.state::<PromptCtx>().in_app {
        if let Some(w) = app.get_webview_window(WINDOW_LABEL) {
            let _ = w.destroy();
        }
    } else {
        app.exit(0);
    }
}

pub fn snooze_current(app: &tauri::AppHandle) {
    let ctx = app.state::<PromptCtx>();
    if ctx.is_busy() || ctx.is_done() {
        return;
    }
    let Some(ref app_data) = ctx.app_data else {
        return;
    };
    let (version, _, _, _) = current_offer_for(app, ctx.in_app);
    if let Some(ver) = version {
        let _ = save_remind(app_data, &ver, handoff::unix_now());
    }
}

/// Keeps the reminder shut for as long as a check started by the user is running, in every RustPDF
/// window (each one is its own process, and only the primary shows the reminder).
pub struct ManualCheck {
    app: tauri::AppHandle,
    _held: Option<single_instance::InstanceMutexGuard>,
}

impl ManualCheck {
    pub fn begin(app: &tauri::AppHandle) -> Self {
        let held = single_instance::try_hold_mutex(MANUAL_CHECK_MUTEX);
        close_idle_reminder(app);
        Self { app: app.clone(), _held: held }
    }
}

impl Drop for ManualCheck {
    /// Runs before the mutex is released, so the watcher never sees the new version as due.
    fn drop(&mut self) {
        snooze_current(&self.app);
    }
}

/// Closes the in-app reminder unless an update is already under way in it.
fn close_idle_reminder(app: &tauri::AppHandle) {
    let ctx = app.state::<PromptCtx>();
    if ctx.in_app && !ctx.is_busy() && app.get_webview_window(WINDOW_LABEL).is_some() {
        close_window(app);
    }
}

/// Primary window background watcher: checks `update.json` every 3s (first check after 20s)
/// and opens the reminder window when a newer version is ready and due.
pub fn spawn_reminder(app: tauri::AppHandle) {
    if !updater::url_enabled() {
        return;
    }
    let is_primary = app
        .state::<AppState>()
        .instance_guard
        .lock()
        .unwrap()
        .is_some();
    if !is_primary {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("update-reminder".into())
        .spawn(move || {
            std::thread::sleep(FIRST_LOOK);
            loop {
                let ctx = app.state::<PromptCtx>();
                // Read before the snooze file: a manual check writes that file, then lets go
                let manual_check = single_instance::is_mutex_held(MANUAL_CHECK_MUTEX);
                if manual_check {
                    close_idle_reminder(&app);
                }
                let prefs = commands::load_user_preferences();
                let info = app.state::<UpdateService>().info();
                let ready_ver = if info.state == "ready" {
                    info.new_version.clone()
                } else {
                    None
                };
                let remind = ctx.app_data.as_deref().and_then(read_remind);
                let due = should_show_in_app_reminder(&InAppReminderCheck {
                    reminders_enabled: prefs.update_reminders,
                    prompt_busy: ctx.is_busy(),
                    service_installing: app.state::<UpdateService>().is_installing(),
                    window_open: app.get_webview_window(WINDOW_LABEL).is_some(),
                    standalone_held: single_instance::is_mutex_held(PROMPT_MUTEX),
                    manual_check,
                    ready_version: ready_ver.as_deref(),
                    remind: remind.as_ref(),
                    screen_free: screen_free(),
                    now: handoff::unix_now(),
                });
                if due {
                    let handle = app.clone();
                    let _ = app.run_on_main_thread(move || open_window(&handle));
                }
                std::thread::sleep(LOOK_EVERY);
            }
        });
}

#[derive(Serialize)]
pub struct PromptInfo {
    pub current: String,
    pub version: Option<String>,
    pub mode: &'static str,
    pub installed: bool,
    pub busy: bool,
    pub in_app: bool,
    pub lang: String,
    pub theme: String,
    pub error: Option<&'static str>,
}

#[tauri::command]
pub fn prompt_info(app: tauri::AppHandle, ctx: tauri::State<'_, PromptCtx>) -> PromptInfo {
    let prefs = commands::load_user_preferences();
    let (version, mode, installed, svc_busy) = current_offer_for(&app, ctx.in_app);
    let error = if ctx.in_app {
        let info = app.state::<UpdateService>().info();
        if info.state == "error" {
            info.error
        } else {
            None
        }
    } else {
        None
    };
    PromptInfo {
        current: env!("CARGO_PKG_VERSION").to_string(),
        version,
        mode,
        installed,
        busy: ctx.is_busy() || svc_busy,
        in_app: ctx.in_app,
        lang: prefs.lang,
        theme: prefs.theme,
        error,
    }
}

/// "Update now":
/// - In-app: emits `"update-now"` to the main window (follows Tasks 5 & 6) and returns `Ok(None)`.
/// - Standalone: triggers the SYSTEM service install, waits for completion, and returns `Ok(Some(version))`.
#[tauri::command]
pub async fn prompt_update(app: tauri::AppHandle) -> Result<Option<String>, String> {
    let ctx = app.state::<PromptCtx>();
    if ctx.in_app {
        let (_, mode, _, _) = current_offer_for(&app, true);
        if mode == "service" {
            ctx.set_busy(true);
        } else {
            // In self mode, clicking "Update now" closes the reminder and opens the confirmation
            // modal in the main window; snooze immediately so the 3s loop does not re-open it.
            snooze_current(&app);
            if let Some(main_win) = app.get_webview_window("main") {
                let _ = main_win.unminimize();
                let _ = main_win.show();
                let _ = main_win.set_focus();
            }
        }
        app.emit_to("main", "update-now", ())
            .map_err(|e| e.to_string())?;
        return Ok(None);
    }

    ctx.set_busy(true);
    let result = tauri::async_runtime::spawn_blocking(move || {
        let dirs = MachineDirs::system().ok_or("service")?;
        updater::run_service_install_blocking(&dirs, env!("CARGO_PKG_VERSION"))
    })
    .await
    .map_err(|_| "install".to_string())?;

    match result {
        Ok(version) => {
            ctx.done.store(true, Ordering::SeqCst);
            ctx.set_busy(false);
            Ok(Some(version))
        }
        Err(code) => {
            ctx.set_busy(false);
            snooze_current(&app);
            Err(code.to_string())
        }
    }
}

#[tauri::command]
pub fn prompt_later(app: tauri::AppHandle) {
    snooze_current(&app);
    close_window(&app);
}

#[tauri::command]
pub fn prompt_close(app: tauri::AppHandle) {
    let ctx = app.state::<PromptCtx>();
    ctx.set_busy(false);
    close_window(&app);
}

#[tauri::command]
pub fn prompt_open_app(app: tauri::AppHandle) -> Result<(), String> {
    let exe = handoff::startup_exe()
        .or_else(|| std::env::current_exe().ok())
        .ok_or_else(|| "missing_exe".to_string())?;
    Command::new(&exe)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("spawn_failed: {e}"))?;
    app.exit(0);
    Ok(())
}

/// Entry point for `rustpdf.exe update-prompt` when RustPDF is not open.
pub fn main_prompt() -> i32 {
    if !updater::url_enabled() {
        return 0;
    }
    let Some(app_data) = commands::app_data_dir() else {
        return 0;
    };
    if !app_data.is_dir() {
        return 0;
    }
    let Some(_lock) = single_instance::try_hold_mutex(PROMPT_MUTEX) else {
        return 0;
    };
    let Some(dirs) = MachineDirs::system() else {
        return 0;
    };

    let started = Instant::now();
    loop {
        let prefs = commands::load_user_preferences();
        let state = read_state(&dirs);
        let installer_exists = updater::ready_file_present(&dirs, &state);
        let remind = read_remind(&app_data);
        let app_running = single_instance::is_primary_running() || window_ipc::has_live_window();
        let ok = should_prompt(&PromptCheck {
            url_enabled: true,
            app_data_exists: app_data.is_dir(),
            reminders_enabled: prefs.update_reminders,
            app_running,
            state: &state,
            current_version: env!("CARGO_PKG_VERSION"),
            installer_exists,
            remind: remind.as_ref(),
            now: handoff::unix_now(),
        });
        if !ok {
            return 0;
        }
        if screen_free() {
            break;
        }
        if started.elapsed() >= WAIT_FOR_SCREEN {
            return 0;
        }
        std::thread::sleep(SCREEN_POLL);
    }

    let mut context = tauri::generate_context!();
    context.config_mut().app.windows.clear();
    let result = tauri::Builder::default()
        .manage(PromptCtx::standalone(app_data))
        .setup(|app| {
            open_window(app.handle());
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { .. } = event {
                snooze_current(window.app_handle());
            }
        })
        .invoke_handler(tauri::generate_handler![
            prompt_info,
            prompt_ready,
            prompt_update,
            prompt_later,
            prompt_open_app,
            prompt_close,
        ])
        .run(context);
    if let Err(e) = result {
        eprintln!("update-prompt error: {e}");
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update_state::{InstallOutcome, MachineState};
    use crate::updater::Release;

    const NOW: i64 = 1_797_900_000;

    fn sample_release(ver: &str) -> Release {
        Release {
            version: ver.into(),
            file: format!("RustPDF_{ver}_x64-setup.exe"),
            sha256: "a".repeat(64),
            size: 1024,
        }
    }

    #[test]
    fn is_due_covers_missing_snoozed_due_newer_version_and_clock_skew() {
        assert!(is_due(None, "1.0.1", NOW));

        let snoozed = Remind {
            version: "1.0.1".into(),
            until: NOW + REMIND_EVERY_SECS,
        };
        assert!(!is_due(Some(&snoozed), "1.0.1", NOW));
        assert!(!is_due(Some(&snoozed), "1.0.1", NOW + REMIND_EVERY_SECS - 1));
        assert!(is_due(Some(&snoozed), "1.0.1", NOW + REMIND_EVERY_SECS));
        assert!(is_due(Some(&snoozed), "1.0.1", NOW + REMIND_EVERY_SECS + 60));

        // Newer version reminds immediately even while previous version is snoozed.
        assert!(is_due(Some(&snoozed), "1.0.2", NOW + 60));

        // Clock was previously ahead (`until - now > 24h`): treat as due.
        assert!(is_due(Some(&snoozed), "1.0.1", NOW - 1));
        assert!(is_due(Some(&snoozed), "1.0.1", NOW - 7 * 86_400));
    }

    #[test]
    fn should_prompt_checks_every_exit_reason() {
        let ready_state = MachineState {
            last_check: Some(NOW),
            last_ok: Some(NOW),
            ready: Some(sample_release("1.0.1")),
            installed: None,
        };
        let base = PromptCheck {
            url_enabled: true,
            app_data_exists: true,
            reminders_enabled: true,
            app_running: false,
            state: &ready_state,
            current_version: "1.0.0",
            installer_exists: true,
            remind: None,
            now: NOW,
        };
        assert!(should_prompt(&base));

        assert!(!should_prompt(&PromptCheck { url_enabled: false, ..base }));
        assert!(!should_prompt(&PromptCheck { app_data_exists: false, ..base }));
        assert!(!should_prompt(&PromptCheck { reminders_enabled: false, ..base }));
        assert!(!should_prompt(&PromptCheck { app_running: true, ..base }));
        assert!(!should_prompt(&PromptCheck { installer_exists: false, ..base }));
        assert!(!should_prompt(&PromptCheck { current_version: "1.0.1", ..base }));
        assert!(!should_prompt(&PromptCheck { current_version: "1.0.2", ..base }));

        let snoozed = Remind {
            version: "1.0.1".into(),
            until: NOW + 3600,
        };
        assert!(!should_prompt(&PromptCheck { remind: Some(&snoozed), ..base }));

        let no_ready = MachineState::default();
        assert!(!should_prompt(&PromptCheck { state: &no_ready, ..base }));

        let already_installed = MachineState {
            installed: Some(InstallOutcome {
                at: NOW,
                version: "1.0.1".into(),
                ok: true,
            }),
            ..ready_state.clone()
        };
        assert!(!should_prompt(&PromptCheck { state: &already_installed, ..base }));
    }

    #[test]
    fn remind_file_roundtrip_and_corrupt_returns_none() {
        let dir = std::env::temp_dir()
            .join(format!("rustpdf-remind-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        assert_eq!(read_remind(&dir), None);
        save_remind(&dir, "1.0.1", NOW).unwrap();
        assert_eq!(
            read_remind(&dir),
            Some(Remind {
                version: "1.0.1".into(),
                until: NOW + REMIND_EVERY_SECS,
            })
        );

        std::fs::write(dir.join("update_remind.json"), b"{").unwrap();
        assert_eq!(read_remind(&dir), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn in_app_reminder_does_not_reopen_after_self_mode_snooze() {
        let dir = std::env::temp_dir()
            .join(format!("rustpdf-inapp-rem-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        let base = InAppReminderCheck {
            reminders_enabled: true,
            prompt_busy: false,
            service_installing: false,
            window_open: false,
            standalone_held: false,
            manual_check: false,
            ready_version: Some("1.0.1"),
            remind: None,
            screen_free: true,
            now: NOW,
        };
        assert!(should_show_in_app_reminder(&base));
        assert!(!should_show_in_app_reminder(&InAppReminderCheck { reminders_enabled: false, ..base }));
        assert!(!should_show_in_app_reminder(&InAppReminderCheck { prompt_busy: true, ..base }));
        assert!(!should_show_in_app_reminder(&InAppReminderCheck { service_installing: true, ..base }));
        assert!(!should_show_in_app_reminder(&InAppReminderCheck { window_open: true, ..base }));
        assert!(!should_show_in_app_reminder(&InAppReminderCheck { standalone_held: true, ..base }));
        assert!(!should_show_in_app_reminder(&InAppReminderCheck { manual_check: true, ..base }));
        assert!(!should_show_in_app_reminder(&InAppReminderCheck { ready_version: None, ..base }));
        assert!(!should_show_in_app_reminder(&InAppReminderCheck { screen_free: false, ..base }));

        // Self-mode "Update now" saves snooze before closing prompt window so the 3s loop
        // does not pop the reminder right back up over the confirmation modal.
        save_remind(&dir, "1.0.1", NOW).unwrap();
        let saved = read_remind(&dir);
        assert!(!should_show_in_app_reminder(&InAppReminderCheck {
            remind: saved.as_ref(),
            now: NOW + 3,
            ..base
        }));
        // A newer release still prompts immediately.
        assert!(should_show_in_app_reminder(&InAppReminderCheck {
            ready_version: Some("1.0.2"),
            remind: saved.as_ref(),
            now: NOW + 3,
            ..base
        }));

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The watcher looks at the mutex, then at the snooze file. A manual check writes the file, then
    /// releases the mutex, so at no point does the version it found look due.
    #[test]
    fn a_manual_check_never_opens_the_reminder() {
        let dir = std::env::temp_dir().join(format!("rustpdf-manual-{}", uuid::Uuid::new_v4()));
        let name = format!(r"Local\RustPDF_Test_{}", uuid::Uuid::new_v4());
        let shows = |version: &str, now: i64| {
            let manual_check = single_instance::is_mutex_held(&name);
            let remind = read_remind(&dir);
            should_show_in_app_reminder(&InAppReminderCheck {
                reminders_enabled: true,
                prompt_busy: false,
                service_installing: false,
                window_open: false,
                standalone_held: false,
                manual_check,
                ready_version: Some(version),
                remind: remind.as_ref(),
                screen_free: true,
                now,
            })
        };
        assert!(shows("1.0.3", NOW), "an automatic check reminds at once");

        let held = single_instance::try_hold_mutex(&name);
        assert!(held.is_some());
        assert!(!shows("1.0.3", NOW), "found while the user is checking");
        save_remind(&dir, "1.0.3", NOW).unwrap();
        assert!(!shows("1.0.3", NOW));
        drop(held);
        assert!(!shows("1.0.3", NOW + 3), "right after the manual check");
        assert!(shows("1.0.3", NOW + REMIND_EVERY_SECS), "a day later");
        assert!(shows("1.0.4", NOW + 3), "a newer version found automatically");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
