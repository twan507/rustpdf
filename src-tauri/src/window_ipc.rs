use pdf_core::types::DocInfo;
use pdf_core::DocumentManager;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{Emitter, Manager};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerRecord {
    pub pid: u32,
    pub hwnd: isize,
    pub pipe_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerWindowTarget {
    pub pid: u32,
    pub pipe_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferredTabSpec {
    pub temp_pdf: Option<String>,
    pub file_path: Option<String>,
    pub file_name: String,
    pub dirty: bool,
    pub password: Option<String>,
    pub current_page: usize,
    pub zoom: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WindowPeerMessage {
    ImportTabs {
        tabs: Vec<TransferredTabSpec>,
    },
    DockPreview {
        active: bool,
        tab_count: usize,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportedTabPayload {
    pub doc: DocInfo,
    pub current_page: usize,
    pub zoom: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DockPreviewEvent {
    pub active: bool,
    pub tab_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowMergeAllEvent {
    pub target_pipe: String,
}

pub struct WindowIpcState {
    pub self_pid: u32,
    pub self_pipe: String,
    pub pending_imports: Mutex<Vec<ImportedTabPayload>>,
    pub hovered_peer_pipe: Mutex<Option<String>>,
    pub cached_peers: Mutex<(Instant, Vec<PeerRecord>)>,
    pub drag_watcher_active: AtomicBool,
    pub app_handle: Mutex<Option<tauri::AppHandle>>,
}

impl WindowIpcState {
    pub fn new() -> Self {
        let pid = std::process::id();
        Self {
            self_pid: pid,
            self_pipe: format!("\\\\.\\pipe\\RustPDF_Win_{pid}"),
            pending_imports: Mutex::new(Vec::new()),
            hovered_peer_pipe: Mutex::new(None),
            cached_peers: Mutex::new((
                Instant::now() - Duration::from_secs(10),
                Vec::new(),
            )),
            drag_watcher_active: AtomicBool::new(false),
            app_handle: Mutex::new(None),
        }
    }
}

fn peers_dir() -> PathBuf {
    std::env::temp_dir().join("rustpdf-windows")
}

fn self_record_path(pid: u32) -> PathBuf {
    peers_dir().join(format!("win-{pid}.json"))
}

pub fn unregister_self() {
    let path = self_record_path(std::process::id());
    let _ = std::fs::remove_file(path);
}

/// Returns true if any registered RustPDF GUI window (primary or secondary) is currently open.
pub fn has_live_window() -> bool {
    #[cfg(windows)]
    {
        win32_ipc::has_any_live_window()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn load_imported_tabs(
    manager: &DocumentManager,
    specs: Vec<TransferredTabSpec>,
) -> Vec<ImportedTabPayload> {
    let mut out = Vec::with_capacity(specs.len());
    for spec in specs {
        let doc_res = if let Some(ref tmp) = spec.temp_pdf {
            let bytes_res = std::fs::read(tmp);
            let _ = std::fs::remove_file(tmp);
            match bytes_res {
                Ok(bytes) => manager.open_detached_bytes(
                    bytes,
                    spec.file_name.clone(),
                    spec.file_path.clone(),
                    spec.dirty,
                    spec.password.clone(),
                ),
                Err(_) => continue,
            }
        } else if let Some(ref fp) = spec.file_path {
            manager.open_pdf(fp, spec.password.clone())
        } else {
            continue;
        };

        if let Ok(doc) = doc_res {
            out.push(ImportedTabPayload {
                doc,
                current_page: spec.current_page,
                zoom: spec.zoom,
            });
        }
    }
    out
}

#[cfg(windows)]
pub(crate) mod win32_ipc {
    use super::*;
    use crate::single_instance::win32::{
        create_pipe_instance, read_line, try_send_once, write_all, CloseHandle, ConnectNamedPipe,
        DisconnectNamedPipe, GetLastError, SetForegroundWindow, ShowWindow, ERROR_PIPE_CONNECTED,
        INVALID_HANDLE_VALUE, SW_RESTORE,
    };
    use std::ffi::c_void;

    const GW_HWNDNEXT: u32 = 2;
    const VK_LBUTTON: i32 = 0x01;
    const MAX_PEER_MSG_BYTES: usize = 8 * 1024 * 1024;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetWindowRect(h_wnd: *mut c_void, lp_rect: *mut Rect) -> i32;
        fn IsWindow(h_wnd: *mut c_void) -> i32;
        fn GetWindowThreadProcessId(h_wnd: *mut c_void, lpdw_process_id: *mut u32) -> u32;
        fn IsWindowVisible(h_wnd: *mut c_void) -> i32;
        fn IsIconic(h_wnd: *mut c_void) -> i32;
        fn GetCursorPos(lp_point: *mut Point) -> i32;
        fn GetAsyncKeyState(v_key: i32) -> i16;
        fn GetTopWindow(h_wnd: *mut c_void) -> *mut c_void;
        fn GetWindow(h_wnd: *mut c_void, u_cmd: u32) -> *mut c_void;
        fn GetDpiForWindow(h_wnd: *mut c_void) -> u32;
    }

    pub fn is_left_button_down() -> bool {
        unsafe { (GetAsyncKeyState(VK_LBUTTON) as u16 & 0x8000) != 0 }
    }

    pub fn send_peer_message(pipe_name: &str, msg: &WindowPeerMessage) -> Result<(), String> {
        let mut json =
            serde_json::to_string(msg).map_err(|e| format!("Failed to serialize peer msg: {e}"))?;
        json.push('\n');
        if try_send_once(pipe_name, json.as_bytes()) {
            Ok(())
        } else {
            Err("Target RustPDF window is not reachable".to_string())
        }
    }

    #[cfg(test)]
    pub fn accept_one_peer_message(pipe: isize) -> Option<WindowPeerMessage> {
        let connected = unsafe {
            ConnectNamedPipe(pipe, std::ptr::null_mut()) != 0
                || GetLastError() == ERROR_PIPE_CONNECTED
        };
        if !connected {
            unsafe {
                CloseHandle(pipe);
            }
            return None;
        }
        let raw = read_line(pipe, MAX_PEER_MSG_BYTES);
        let msg = std::str::from_utf8(&raw)
            .ok()
            .and_then(|s| serde_json::from_str::<WindowPeerMessage>(s.trim()).ok());
        // Acknowledge only after caller handles or immediately for test helper
        let _ = write_all(pipe, b"OK\n");
        unsafe {
            DisconnectNamedPipe(pipe);
            CloseHandle(pipe);
        }
        msg
    }

    fn focus_window(win: &tauri::WebviewWindow) {
        let was_min = win.is_minimized().unwrap_or(false);
        let _ = win.unminimize();
        let _ = win.show();
        let _ = win.set_focus();
        if let Ok(hwnd) = win.hwnd() {
            let raw = hwnd.0 as *mut c_void;
            unsafe {
                if was_min {
                    ShowWindow(raw, SW_RESTORE);
                }
                SetForegroundWindow(raw);
            }
        }
    }

    pub fn register_and_start_server(
        app: tauri::AppHandle,
        hwnd: isize,
        ipc_state: Arc<WindowIpcState>,
        manager: Arc<DocumentManager>,
    ) {
        *ipc_state.app_handle.lock().unwrap() = Some(app.clone());

        let dir = peers_dir();
        let _ = std::fs::create_dir_all(&dir);
        let record = PeerRecord {
            pid: ipc_state.self_pid,
            hwnd,
            pipe_name: ipc_state.self_pipe.clone(),
        };
        if let Ok(json) = serde_json::to_string(&record) {
            let _ = std::fs::write(self_record_path(ipc_state.self_pid), json);
        }

        let pipe_name = ipc_state.self_pipe.clone();
        let _ = std::thread::Builder::new()
            .name("rustpdf-window-ipc".to_string())
            .spawn(move || {
                // Windows that were killed or crashed never removed their own record
                read_live_peers(&ipc_state);
                loop {
                    let pipe = create_pipe_instance(&pipe_name);
                    if pipe == INVALID_HANDLE_VALUE || pipe == 0 {
                        std::thread::sleep(Duration::from_millis(100));
                        continue;
                    }
                    let connected = unsafe {
                        ConnectNamedPipe(pipe, std::ptr::null_mut()) != 0
                            || GetLastError() == ERROR_PIPE_CONNECTED
                    };
                    if !connected {
                        unsafe {
                            CloseHandle(pipe);
                        }
                        continue;
                    }

                    let raw = read_line(pipe, MAX_PEER_MSG_BYTES);
                    let parsed = std::str::from_utf8(&raw)
                        .ok()
                        .and_then(|s| serde_json::from_str::<WindowPeerMessage>(s.trim()).ok());

                    if let Some(msg) = parsed {
                        match msg {
                            WindowPeerMessage::DockPreview { active, tab_count } => {
                                if let Some(win) = app.get_webview_window("main") {
                                    let _ = win.emit(
                                        "dock-preview",
                                        DockPreviewEvent { active, tab_count },
                                    );
                                }
                            }
                            WindowPeerMessage::ImportTabs { tabs } => {
                                let imported = load_imported_tabs(&manager, tabs);
                                if !imported.is_empty() {
                                    if let Some(win) = app.get_webview_window("main") {
                                        let _ = win.emit("import-transferred-tabs", imported);
                                        let _ = win.emit(
                                            "dock-preview",
                                            DockPreviewEvent {
                                                active: false,
                                                tab_count: 0,
                                            },
                                        );
                                        focus_window(&win);
                                    } else {
                                        ipc_state
                                            .pending_imports
                                            .lock()
                                            .unwrap()
                                            .extend(imported);
                                    }
                                }
                            }
                        }
                    }

                    let _ = write_all(pipe, b"OK\n");
                    unsafe {
                        DisconnectNamedPipe(pipe);
                        CloseHandle(pipe);
                    }
                }
            });
    }

    pub fn has_any_live_window() -> bool {
        let dir = peers_dir();
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return false;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Ok(raw) = std::fs::read_to_string(&path) else {
                continue;
            };
            let Ok(rec) = serde_json::from_str::<PeerRecord>(&raw) else {
                continue;
            };
            // Records of killed processes stay behind, and Windows reuses window handles
            let mut owner = 0u32;
            unsafe { GetWindowThreadProcessId(rec.hwnd as *mut c_void, &mut owner) };
            if owner != 0 && owner == rec.pid {
                return true;
            }
        }
        false
    }

    fn read_live_peers(ipc_state: &WindowIpcState) -> Vec<PeerRecord> {
        {
            let guard = ipc_state.cached_peers.lock().unwrap();
            if guard.0.elapsed() < Duration::from_millis(300) {
                return guard.1.clone();
            }
        }

        let mut peers = Vec::new();
        let dir = peers_dir();
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("json") {
                    continue;
                }
                let Ok(raw) = std::fs::read_to_string(&path) else {
                    continue;
                };
                let Ok(rec) = serde_json::from_str::<PeerRecord>(&raw) else {
                    continue;
                };
                if rec.pid == ipc_state.self_pid {
                    continue;
                }
                let alive = unsafe { IsWindow(rec.hwnd as *mut c_void) != 0 };
                if alive {
                    peers.push(rec);
                } else {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }

        let mut guard = ipc_state.cached_peers.lock().unwrap();
        *guard = (Instant::now(), peers.clone());
        peers
    }

    pub fn find_peer_at_cursor(
        ipc_state: &WindowIpcState,
        dock_band_only: bool,
    ) -> Option<PeerWindowTarget> {
        let peers = read_live_peers(ipc_state);
        if peers.is_empty() {
            return None;
        }

        let mut pt = Point::default();
        if unsafe { GetCursorPos(&mut pt) } == 0 {
            return None;
        }

        // Map hwnd -> PeerRecord for fast Z-order lookup
        let mut by_hwnd = std::collections::HashMap::with_capacity(peers.len());
        for p in peers {
            by_hwnd.insert(p.hwnd, p);
        }

        // Walk top-to-bottom in Windows Z-order so overlapping windows pick the topmost peer
        let mut cur = unsafe { GetTopWindow(std::ptr::null_mut()) };
        while !cur.is_null() {
            let h_key = cur as isize;
            if let Some(peer) = by_hwnd.get(&h_key) {
                let visible =
                    unsafe { IsWindowVisible(cur) != 0 && IsIconic(cur) == 0 };
                if visible {
                    let mut rect = Rect::default();
                    if unsafe { GetWindowRect(cur, &mut rect) } != 0 {
                        let max_y = if dock_band_only {
                            let dpi = unsafe { GetDpiForWindow(cur) };
                            let scale = if dpi >= 96 { dpi as f32 / 96.0 } else { 1.0 };
                            let band_px = (180.0 * scale).round() as i32;
                            (rect.top + band_px).min(rect.bottom)
                        } else {
                            rect.bottom
                        };
                        if pt.x >= rect.left
                            && pt.x <= rect.right
                            && pt.y >= rect.top
                            && pt.y <= max_y
                        {
                            return Some(PeerWindowTarget {
                                pid: peer.pid,
                                pipe_name: peer.pipe_name.clone(),
                            });
                        }
                    }
                }
            }
            cur = unsafe { GetWindow(cur, GW_HWNDNEXT) };
        }
        None
    }
}

pub fn register_window_and_start_server(
    app: tauri::AppHandle,
    win: &tauri::WebviewWindow,
    ipc_state: Arc<WindowIpcState>,
    manager: Arc<DocumentManager>,
) {
    #[cfg(windows)]
    {
        if let Ok(hwnd) = win.hwnd() {
            win32_ipc::register_and_start_server(app, hwnd.0 as isize, ipc_state, manager);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (app, win, ipc_state, manager);
    }
}

pub fn find_peer_at_cursor(
    ipc_state: &WindowIpcState,
    dock_band_only: bool,
) -> Option<PeerWindowTarget> {
    #[cfg(windows)]
    {
        win32_ipc::find_peer_at_cursor(ipc_state, dock_band_only)
    }
    #[cfg(not(windows))]
    {
        let _ = (ipc_state, dock_band_only);
        None
    }
}

pub fn update_dock_preview(
    ipc_state: &WindowIpcState,
    target_pipe: Option<&str>,
    tab_count: usize,
) {
    let prev = {
        let mut g = ipc_state.hovered_peer_pipe.lock().unwrap();
        let next = target_pipe.map(str::to_string);
        if *g == next {
            return;
        }
        std::mem::replace(&mut *g, next)
    };

    #[cfg(windows)]
    {
        if let Some(old_pipe) = prev {
            let _ = win32_ipc::send_peer_message(
                &old_pipe,
                &WindowPeerMessage::DockPreview {
                    active: false,
                    tab_count: 0,
                },
            );
        }
        if let Some(new_pipe) = target_pipe {
            let _ = win32_ipc::send_peer_message(
                new_pipe,
                &WindowPeerMessage::DockPreview {
                    active: true,
                    tab_count,
                },
            );
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (prev, tab_count);
    }
}

pub fn clear_active_dock_preview(ipc_state: &WindowIpcState) {
    update_dock_preview(ipc_state, None, 0);
}

pub fn send_import_tabs(pipe_name: &str, tabs: &[TransferredTabSpec]) -> Result<(), String> {
    #[cfg(windows)]
    {
        win32_ipc::send_peer_message(
            pipe_name,
            &WindowPeerMessage::ImportTabs {
                tabs: tabs.to_vec(),
            },
        )
    }
    #[cfg(not(windows))]
    {
        let _ = (pipe_name, tabs);
        Err("Cross-window tab transfer is only supported on Windows".to_string())
    }
}

pub fn on_window_moved(app: &tauri::AppHandle, _window: &tauri::Window) {
    #[cfg(windows)]
    {
        if !win32_ipc::is_left_button_down() {
            return;
        }
        let state = app.state::<crate::commands::AppState>();
        let (open_count, _) = state.manager.open_summary();
        if open_count == 0 {
            return;
        }

        let ipc = Arc::clone(&state.window_ipc);
        let peer = win32_ipc::find_peer_at_cursor(&ipc, true);

        let target_pipe = peer.as_ref().map(|p| p.pipe_name.as_str());
        let prev_hovered = ipc.hovered_peer_pipe.lock().unwrap().clone();
        let changed = prev_hovered.as_deref() != target_pipe;

        if changed {
            update_dock_preview(&ipc, target_pipe, open_count);
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.emit(
                    "window-merge-hover",
                    DockPreviewEvent {
                        active: target_pipe.is_some(),
                        tab_count: if target_pipe.is_some() { open_count } else { 0 },
                    },
                );
            }
        }

        if peer.is_some() && !ipc.drag_watcher_active.swap(true, Ordering::SeqCst) {
            let app_clone = app.clone();
            let ipc_clone = Arc::clone(&ipc);
            let _ = std::thread::Builder::new()
                .name("rustpdf-win-drag-watch".to_string())
                .spawn(move || {
                    while win32_ipc::is_left_button_down() {
                        std::thread::sleep(Duration::from_millis(25));
                    }
                    ipc_clone.drag_watcher_active.store(false, Ordering::SeqCst);

                    let final_peer = win32_ipc::find_peer_at_cursor(&ipc_clone, true);
                    clear_active_dock_preview(&ipc_clone);

                    if let Some(win) = app_clone.get_webview_window("main") {
                        let _ = win.emit(
                            "window-merge-hover",
                            DockPreviewEvent {
                                active: false,
                                tab_count: 0,
                            },
                        );
                        if let Some(target) = final_peer {
                            let _ = win.emit(
                                "window-merge-all-request",
                                WindowMergeAllEvent {
                                    target_pipe: target.pipe_name,
                                },
                            );
                        }
                    }
                });
        }
    }
    #[cfg(not(windows))]
    {
        let _ = app;
    }
}
