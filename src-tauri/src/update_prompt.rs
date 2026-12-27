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
use crate::update_state::{read_state, waiting_since, MachineDirs, MachineState};
use crate::updater::{self, is_newer, is_urgent, UpdateService};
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
pub(crate) const MANUAL_CHECK_MUTEX: &str = r"Local\RustPDF_ManualUpdateCheck";
const REMIND_FILE: &str = "update_remind.json";
pub const REMIND_EVERY_SECS: i64 = 7 * 24 * 60 * 60;
pub const URGENT_REMIND_EVERY_SECS: i64 = 24 * 60 * 60;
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
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::updater::deserialize_urgent_before"
    )]
    pub urgent_before: Option<String>,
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
    pub current_version: &'a str,
    pub ready_version: Option<&'a str>,
    pub urgent_before: Option<&'a str>,
    pub waiting_since: Option<i64>,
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
    if c.ready_version.is_none() {
        return false;
    }
    is_due(
        c.current_version,
        c.urgent_before,
        c.waiting_since,
        c.remind,
        c.now,
    )
}

/// True when the pending update has waited 7 days or is urgent for `current`, ignoring snooze
/// and the reminder toggle.
pub fn is_base_due(
    current: &str,
    urgent_before: Option<&str>,
    waiting: Option<i64>,
    now: i64,
) -> bool {
    if is_urgent(urgent_before, current) {
        return true;
    }
    let Some(since) = waiting else {
        return false;
    };
    now >= since && now.saturating_sub(since) >= REMIND_EVERY_SECS
}

/// Returns true when the user should be reminded at `now`.
/// Ordinary releases wait 7 days from `waiting_since` and snooze for 7 days (even when a newer
/// version arrives). Urgent releases (`current < urgent_before`) remind immediately, snooze for
/// 1 day, and break snooze early only when `urgent_before` increases. A snooze farther ahead than
/// the maximum allowed window (clock moved backwards) is treated as due.
pub fn is_due(
    current: &str,
    urgent_before: Option<&str>,
    waiting: Option<i64>,
    remind: Option<&Remind>,
    now: i64,
) -> bool {
    if !is_base_due(current, urgent_before, waiting, now) {
        return false;
    }
    let Some(r) = remind else {
        return true;
    };
    if is_urgent(urgent_before, current) {
        let raised = match (urgent_before, r.urgent_before.as_deref()) {
            (Some(_), None) => true,
            (Some(cur), Some(prev)) => is_newer(cur, prev),
            _ => false,
        };
        if raised {
            return true;
        }
        return now >= r.until || r.until.saturating_sub(now) > URGENT_REMIND_EVERY_SECS;
    }
    now >= r.until || r.until.saturating_sub(now) > REMIND_EVERY_SECS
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
    let waiting = waiting_since(c.state.waiting.as_ref(), c.current_version);
    is_due(
        c.current_version,
        ready.urgent_before.as_deref(),
        waiting,
        c.remind,
        c.now,
    )
}

pub fn read_remind(app_data: &Path) -> Option<Remind> {
    let raw = fs::read(app_data.join(REMIND_FILE)).ok()?;
    serde_json::from_slice(&raw).ok()
}

pub fn save_remind(
    app_data: &Path,
    version: &str,
    current: &str,
    urgent_before: Option<&str>,
    now: i64,
) -> std::io::Result<()> {
    fs::create_dir_all(app_data)?;
    let delay = if is_urgent(urgent_before, current) {
        URGENT_REMIND_EVERY_SECS
    } else {
        REMIND_EVERY_SECS
    };
    let remind = Remind {
        version: version.to_string(),
        until: now + delay,
        urgent_before: urgent_before
            .filter(|u| updater::parse_version(u).is_some())
            .map(str::to_string),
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

struct Offer {
    version: Option<String>,
    urgent_before: Option<String>,
    mode: &'static str,
    installed: bool,
    busy: bool,
}

fn current_offer_for(app: &tauri::AppHandle, in_app: bool) -> Offer {
    if in_app {
        let svc = app.state::<UpdateService>();
        let info = svc.info();
        let (_, urgent_before, _) = svc.ready_meta();
        let installed = info.state == "installed";
        let busy = info.state == "installing" || svc.is_installing();
        return Offer {
            version: info.new_version,
            urgent_before,
            mode: info.mode,
            installed,
            busy,
        };
    }
    let Some(dirs) = MachineDirs::system() else {
        return Offer {
            version: None,
            urgent_before: None,
            mode: "service",
            installed: false,
            busy: false,
        };
    };
    let state = read_state(&dirs);
    let current = env!("CARGO_PKG_VERSION");
    if let Some(inst) = state
        .installed
        .as_ref()
        .filter(|i| i.ok && is_newer(&i.version, current))
    {
        return Offer {
            version: Some(inst.version.clone()),
            urgent_before: None,
            mode: "service",
            installed: true,
            busy: false,
        };
    }
    let ready = state
        .ready
        .as_ref()
        .filter(|r| is_newer(&r.version, current) && updater::ready_file_present(&dirs, &state));
    Offer {
        version: ready.map(|r| r.version.clone()),
        urgent_before: ready.and_then(|r| r.urgent_before.clone()),
        mode: "service",
        installed: false,
        busy: false,
    }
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
    let offer = current_offer_for(app, ctx.in_app);
    if let Some(ver) = offer.version {
        let _ = save_remind(
            app_data,
            &ver,
            env!("CARGO_PKG_VERSION"),
            offer.urgent_before.as_deref(),
            handoff::unix_now(),
        );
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
pub(crate) fn close_idle_reminder(app: &tauri::AppHandle) {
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
                let svc = app.state::<UpdateService>();
                let info = svc.info();
                let (ready_ver, urgent_before, waiting) = if info.state == "ready" {
                    svc.ready_meta()
                } else {
                    (None, None, None)
                };
                let remind = ctx.app_data.as_deref().and_then(read_remind);
                let due = should_show_in_app_reminder(&InAppReminderCheck {
                    reminders_enabled: prefs.update_reminders,
                    prompt_busy: ctx.is_busy(),
                    service_installing: svc.is_installing(),
                    window_open: app.get_webview_window(WINDOW_LABEL).is_some(),
                    standalone_held: single_instance::is_mutex_held(PROMPT_MUTEX),
                    manual_check,
                    current_version: env!("CARGO_PKG_VERSION"),
                    ready_version: ready_ver.as_deref(),
                    urgent_before: urgent_before.as_deref(),
                    waiting_since: waiting,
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
    let offer = current_offer_for(&app, ctx.in_app);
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
        version: offer.version,
        mode: offer.mode,
        installed: offer.installed,
        busy: ctx.is_busy() || offer.busy,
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
        let offer = current_offer_for(&app, true);
        if offer.mode == "service" {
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
            urgent_before: None,
        }
    }

    #[test]
    fn is_due_covers_waiting_snooze_urgent_clock_skew_and_legacy_file() {
        const WEEK: i64 = 7 * 24 * 60 * 60;
        const DAY: i64 = 24 * 60 * 60;

        // Ordinary release without waiting timestamp is NOT due.
        assert!(!is_due("1.0.3", None, None, None, NOW));

        // Ordinary release waiting < 7 days is NOT due; at 7 days is due.
        assert!(!is_due("1.0.3", None, Some(NOW - WEEK + 1), None, NOW));
        assert!(is_due("1.0.3", None, Some(NOW - WEEK), None, NOW));
        // Clock moved backwards before waiting timestamp -> not due.
        assert!(!is_due("1.0.3", None, Some(NOW + 10), None, NOW));

        // Ordinary release snoozed for 7 days: stays quiet even if a newer version arrives.
        let snoozed_week = Remind {
            version: "1.0.4".into(),
            until: NOW + WEEK,
            urgent_before: None,
        };
        assert!(!is_due("1.0.3", None, Some(NOW - WEEK), Some(&snoozed_week), NOW));
        assert!(!is_due(
            "1.0.3",
            None,
            Some(NOW - WEEK),
            Some(&snoozed_week),
            NOW + WEEK - 1
        ));
        assert!(is_due(
            "1.0.3",
            None,
            Some(NOW - WEEK),
            Some(&snoozed_week),
            NOW + WEEK
        ));
        // Clock skew backwards while snoozed (> 7d ahead) -> due.
        assert!(is_due(
            "1.0.3",
            None,
            Some(NOW - 2 * WEEK),
            Some(&snoozed_week),
            NOW - 1
        ));

        // Urgent release (`current < urgent_before`): due immediately even without waiting timestamp.
        assert!(is_due("1.0.3", Some("1.0.4"), None, None, NOW));
        // Urgent release breaks an existing non-urgent 7-day snooze.
        assert!(is_due(
            "1.0.3",
            Some("1.0.4"),
            Some(NOW - WEEK),
            Some(&snoozed_week),
            NOW + 60
        ));

        // Urgent release snoozed for 1 day: stays quiet for 1 day unless urgent_before rises.
        let snoozed_urgent = Remind {
            version: "1.0.4".into(),
            until: NOW + DAY,
            urgent_before: Some("1.0.4".into()),
        };
        assert!(!is_due(
            "1.0.3",
            Some("1.0.4"),
            None,
            Some(&snoozed_urgent),
            NOW + DAY - 1
        ));
        assert!(is_due(
            "1.0.3",
            Some("1.0.4"),
            None,
            Some(&snoozed_urgent),
            NOW + DAY
        ));
        // urgent_before rises -> breaks snooze immediately.
        assert!(is_due(
            "1.0.3",
            Some("1.0.5"),
            None,
            Some(&snoozed_urgent),
            NOW + 60
        ));
        // Clock skew backwards while urgent snooze is active (> 1d ahead) -> due.
        assert!(is_due(
            "1.0.3",
            Some("1.0.4"),
            None,
            Some(&snoozed_urgent),
            NOW - 1
        ));

        // urgent_before equal to running version is NOT urgent (falls back to 7-day rule).
        assert!(!is_due("1.0.4", Some("1.0.4"), None, None, NOW));
        assert!(!is_due(
            "1.0.4",
            Some("1.0.4"),
            Some(NOW - WEEK + 1),
            None,
            NOW
        ));
        assert!(is_due(
            "1.0.4",
            Some("1.0.4"),
            Some(NOW - WEEK),
            None,
            NOW
        ));

        // Legacy 1.0.3 remind file (no urgent_before field, 1-day snooze).
        let legacy: Remind =
            serde_json::from_str(&format!(r#"{{"version":"1.0.4","until":{}}}"#, NOW + DAY))
                .expect("legacy remind JSON");
        assert_eq!(legacy.urgent_before, None);
        assert!(!is_due(
            "1.0.3",
            None,
            Some(NOW - WEEK),
            Some(&legacy),
            NOW + 60
        ));
        assert!(is_due(
            "1.0.3",
            None,
            Some(NOW - WEEK),
            Some(&legacy),
            NOW + DAY
        ));
        // Legacy snooze is still broken immediately by an urgent release.
        assert!(is_due(
            "1.0.3",
            Some("1.0.4"),
            Some(NOW - WEEK),
            Some(&legacy),
            NOW + 60
        ));
    }

    #[test]
    fn should_prompt_checks_every_exit_reason() {
        use crate::update_state::Waiting;

        let ready_state = MachineState {
            last_check: Some(NOW),
            last_ok: Some(NOW),
            ready: Some(sample_release("1.0.1")),
            installed: None,
            waiting: Some(Waiting {
                since: NOW - REMIND_EVERY_SECS,
                from: "1.0.0".into(),
            }),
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

        // Waiting < 7 days does not prompt.
        let early_state = MachineState {
            waiting: Some(Waiting {
                since: NOW - REMIND_EVERY_SECS + 1,
                from: "1.0.0".into(),
            }),
            ..ready_state.clone()
        };
        assert!(!should_prompt(&PromptCheck { state: &early_state, ..base }));

        // Urgent release prompts immediately when reminders are enabled, but NEVER when disabled.
        let mut urgent_rel = sample_release("1.0.1");
        urgent_rel.urgent_before = Some("1.0.1".into());
        let urgent_state = MachineState {
            ready: Some(urgent_rel),
            waiting: None,
            ..ready_state.clone()
        };
        assert!(should_prompt(&PromptCheck { state: &urgent_state, ..base }));
        assert!(!should_prompt(&PromptCheck {
            state: &urgent_state,
            reminders_enabled: false,
            ..base
        }));

        let snoozed = Remind {
            version: "1.0.1".into(),
            until: NOW + 3600,
            urgent_before: None,
        };
        assert!(!should_prompt(&PromptCheck { remind: Some(&snoozed), ..base }));

        let no_ready = MachineState::default();
        assert!(!should_prompt(&PromptCheck { state: &no_ready, ..base }));

        let already_installed = MachineState {
            installed: Some(InstallOutcome {
                at: NOW,
                version: "1.0.1".into(),
                ok: true,
                auto: false,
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
        save_remind(&dir, "1.0.1", "1.0.0", None, NOW).unwrap();
        assert_eq!(
            read_remind(&dir),
            Some(Remind {
                version: "1.0.1".into(),
                until: NOW + REMIND_EVERY_SECS,
                urgent_before: None,
            })
        );

        save_remind(&dir, "1.0.2", "1.0.0", Some("1.0.2"), NOW).unwrap();
        assert_eq!(
            read_remind(&dir),
            Some(Remind {
                version: "1.0.2".into(),
                until: NOW + URGENT_REMIND_EVERY_SECS,
                urgent_before: Some("1.0.2".into()),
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
            current_version: "1.0.0",
            ready_version: Some("1.0.1"),
            urgent_before: None,
            waiting_since: Some(NOW - REMIND_EVERY_SECS),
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
        assert!(!should_show_in_app_reminder(&InAppReminderCheck {
            reminders_enabled: false,
            urgent_before: Some("1.0.1"),
            ..base
        }));

        // Self-mode "Update now" saves snooze before closing prompt window so the 3s loop
        // does not pop the reminder right back up over the confirmation modal.
        save_remind(&dir, "1.0.1", "1.0.0", None, NOW).unwrap();
        let saved = read_remind(&dir);
        assert!(!should_show_in_app_reminder(&InAppReminderCheck {
            remind: saved.as_ref(),
            now: NOW + 3,
            ..base
        }));
        // A newer non-urgent release does NOT break the 7-day snooze.
        assert!(!should_show_in_app_reminder(&InAppReminderCheck {
            ready_version: Some("1.0.2"),
            remind: saved.as_ref(),
            now: NOW + 3,
            ..base
        }));
        // An urgent release DOES break the snooze.
        assert!(should_show_in_app_reminder(&InAppReminderCheck {
            ready_version: Some("1.0.2"),
            urgent_before: Some("1.0.2"),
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
        let shows = |version: &str, urgent_before: Option<&str>, now: i64| {
            let manual_check = single_instance::is_mutex_held(&name);
            let remind = read_remind(&dir);
            should_show_in_app_reminder(&InAppReminderCheck {
                reminders_enabled: true,
                prompt_busy: false,
                service_installing: false,
                window_open: false,
                standalone_held: false,
                manual_check,
                current_version: "1.0.2",
                ready_version: Some(version),
                urgent_before,
                waiting_since: Some(NOW - REMIND_EVERY_SECS),
                remind: remind.as_ref(),
                screen_free: true,
                now,
            })
        };
        assert!(shows("1.0.3", None, NOW), "after 7 days waiting, reminds at once");

        let held = single_instance::try_hold_mutex(&name);
        assert!(held.is_some());
        assert!(!shows("1.0.3", None, NOW), "found while the user is checking");
        save_remind(&dir, "1.0.3", "1.0.2", None, NOW).unwrap();
        assert!(!shows("1.0.3", None, NOW));
        drop(held);
        assert!(!shows("1.0.3", None, NOW + 3), "right after the manual check");
        assert!(!shows("1.0.4", None, NOW + 3), "newer non-urgent waits for snooze");
        assert!(shows("1.0.3", None, NOW + REMIND_EVERY_SECS), "7 days later");
        assert!(shows("1.0.4", Some("1.0.4"), NOW + 3), "urgent breaks snooze");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
