use pdf_core::types::{
    AnnotationInfo, BlankPage, BookmarkNode, CombinePage, CompressPdfReq, CompressPreset,
    CompressResult,
    CreateAnnotationReq, DefaultPdfAppStatus, DocInfo, FitMode, FontFamilyInfo, InsertShapeReq,
    MergeInput, MergeProbe, NormRect, ObjectStyleExtReq, OcrLangInfo, OcrPagesReq, OcrPagesResult,
    OrganizeStep, PageNumberConfig, PageObjectInfo, PageTextMap, ParagraphInfo, PdfMetadataInfo,
    PdfMetadataUpdate, PdfSignatureStatus, PdfSpaceAudit, PhotoScanInfo, PhotoScanItem,
    PhotoScanOptions, PrintConfig, PrinterInfo, ReplaceParagraphReq, ScanCleanOptions,
    ScanCleanResult, ScanPageInfo, SearchMatch, ShapeTextSpec, ShellPreviewStatus, SignPdfReq,
    SigningCertInfo, SmartSearchResponse, WatermarkConfig,
};
use crate::markdown::{MarkdownManager, MdDiskChangeInfo, MdDocInfo};
use crate::md_export::{self, MdPdfExportConfig};
use crate::single_instance::{ForwardState, InstanceMutexGuard};
use crate::window_ipc::{
    self, ImportedTabPayload, PeerWindowTarget, TransferredTabSpec, WindowIpcState,
};
use pdf_core::render::pack_page_bitmap;
use pdf_core::DocumentManager;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::ipc::Response;
use tauri::{AppHandle, Emitter, State};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecentFileEntry {
    pub path: String,
    pub name: String,
    pub opened_at_ms: u64,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserPreferences {
    #[serde(default = "default_pref_theme")]
    pub theme: String,
    #[serde(default = "default_pref_lang")]
    pub lang: String,
    #[serde(default = "default_pref_auto_update")]
    pub auto_update: bool,
    #[serde(default = "default_pref_update_reminders")]
    pub update_reminders: bool,
}

fn default_pref_theme() -> String {
    "light".to_string()
}

fn default_pref_lang() -> String {
    "en".to_string()
}

fn default_pref_auto_update() -> bool {
    true
}

fn default_pref_update_reminders() -> bool {
    true
}

impl Default for UserPreferences {
    fn default() -> Self {
        Self {
            theme: default_pref_theme(),
            lang: default_pref_lang(),
            auto_update: default_pref_auto_update(),
            update_reminders: default_pref_update_reminders(),
        }
    }
}

pub fn normalize_user_preferences(prefs: UserPreferences) -> UserPreferences {
    let theme = if prefs.theme.eq_ignore_ascii_case("dark") {
        "dark".to_string()
    } else {
        "light".to_string()
    };
    let lang = if prefs.lang.eq_ignore_ascii_case("vi") {
        "vi".to_string()
    } else {
        "en".to_string()
    };
    UserPreferences {
        theme,
        lang,
        auto_update: prefs.auto_update,
        update_reminders: prefs.update_reminders,
    }
}

pub(crate) fn app_data_dir() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))?;
    Some(base.join("RustPDF"))
}

fn recent_files_path() -> Option<PathBuf> {
    Some(app_data_dir()?.join("recent_files.json"))
}

pub(crate) fn preferences_path() -> Option<PathBuf> {
    Some(app_data_dir()?.join("preferences.json"))
}

pub fn load_user_preferences_from_path(path: &std::path::Path) -> Option<UserPreferences> {
    let raw = std::fs::read_to_string(path).ok()?;
    let parsed: UserPreferences = serde_json::from_str(&raw).ok()?;
    Some(normalize_user_preferences(parsed))
}

pub fn save_user_preferences_to_path(
    path: &std::path::Path,
    prefs: &UserPreferences,
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create preferences dir: {}", e))?;
    }
    let normalized = normalize_user_preferences(prefs.clone());
    let json = serde_json::to_string_pretty(&normalized)
        .map_err(|e| format!("Failed to serialize preferences: {}", e))?;
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, &json).is_ok() {
        if std::fs::rename(&tmp, path).is_ok() {
            return Ok(());
        }
        let _ = std::fs::remove_file(&tmp);
    }
    std::fs::write(path, json).map_err(|e| format!("Failed to write preferences: {}", e))
}

pub fn load_user_preferences_optional() -> Option<UserPreferences> {
    let path = preferences_path()?;
    load_user_preferences_from_path(&path)
}

pub fn load_user_preferences() -> UserPreferences {
    load_user_preferences_optional().unwrap_or_default()
}

fn load_recent_list() -> Vec<RecentFileEntry> {
    let Some(path) = recent_files_path() else {
        return Vec::new();
    };
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let items: Vec<RecentFileEntry> = serde_json::from_str(&raw).unwrap_or_default();
    items
        .into_iter()
        .filter(|e| std::path::Path::new(&e.path).is_file())
        .take(15)
        .collect()
}

fn save_recent_list(items: &[RecentFileEntry]) {
    let Some(path) = recent_files_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(items) {
        let _ = std::fs::write(path, json);
    }
}

fn record_recent_file(file_path: &str) {
    let p = std::path::Path::new(file_path);
    if !p.is_file() {
        return;
    }
    let size_bytes = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
    let name = p
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| file_path.to_string());
    let opened_at_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    let mut list = load_recent_list();
    list.retain(|e| !e.path.eq_ignore_ascii_case(file_path));
    list.insert(
        0,
        RecentFileEntry {
            path: file_path.to_string(),
            name,
            opened_at_ms,
            size_bytes,
        },
    );
    list.truncate(15);
    save_recent_list(&list);
}

pub struct AppState {
    pub manager: Arc<DocumentManager>,
    pub md_manager: Arc<MarkdownManager>,
    pub md_export_lock: Arc<tokio::sync::Mutex<()>>,
    pub startup_files: Arc<Mutex<Vec<String>>>,
    pub forward_state: Arc<Mutex<ForwardState>>,
    pub window_ipc: Arc<WindowIpcState>,
    pub detached_manifest: Mutex<Option<String>>,
    pub compress_cancel: Arc<AtomicBool>,
    pub scan_clean_cancel: Arc<AtomicBool>,
    pub blank_pages_cancel: Arc<AtomicBool>,
    pub photo_scan_cancel: Arc<AtomicBool>,
    pub instance_guard: Mutex<Option<InstanceMutexGuard>>,
    pub handoff_in_progress: AtomicBool,
    pub resume_tabs: Mutex<Option<crate::handoff::ResumeTabsPayload>>,
    pub resume_place: Mutex<Option<crate::handoff::WindowPlace>>,
    pub window_shown: AtomicBool,
    pub deferred_startup_done: AtomicBool,
}

#[tauri::command]
pub fn force_exit_app(app: tauri::AppHandle) {
    app.exit(0);
}

fn err_str<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

async fn run_blocking<T, F>(state: &State<'_, AppState>, f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(Arc<DocumentManager>) -> Result<T, String> + Send + 'static,
{
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || f(mgr))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

#[tauri::command]
pub fn get_startup_files(state: State<'_, AppState>) -> Vec<String> {
    let mut fs = state.forward_state.lock().unwrap();
    fs.frontend_ready = true;
    let mut guard = state.startup_files.lock().unwrap();
    std::mem::take(&mut *guard)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DetachedManifest {
    temp_pdf: String,
    file_name: String,
    original_path: Option<String>,
    dirty: bool,
    password: Option<String>,
}

static DETACH_COUNTER: AtomicU64 = AtomicU64::new(1);

fn next_detach_id() -> String {
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = DETACH_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{pid}-{nanos:x}-{seq}")
}

fn spawn_detached_window_in_dir(
    exe: &std::path::Path,
    tmp_dir: &std::path::Path,
    snapshot: pdf_core::DetachedSessionSnapshot,
    screen_x: Option<i32>,
    screen_y: Option<i32>,
) -> Result<(), String> {
    spawn_detached_window_in_dir_with_writer(
        exe,
        tmp_dir,
        snapshot,
        screen_x,
        screen_y,
        |p, data| std::fs::write(p, data),
    )
}

fn spawn_detached_window_in_dir_with_writer<W>(
    exe: &std::path::Path,
    tmp_dir: &std::path::Path,
    snapshot: pdf_core::DetachedSessionSnapshot,
    screen_x: Option<i32>,
    screen_y: Option<i32>,
    write_manifest: W,
) -> Result<(), String>
where
    W: FnOnce(&std::path::Path, &[u8]) -> std::io::Result<()>,
{
    let mut args: Vec<String> = vec!["--new-window".to_string()];
    if let (Some(x), Some(y)) = (screen_x, screen_y) {
        args.push("--window-pos".to_string());
        args.push(format!("{x},{y}"));
    }

    let mut created_files: Option<(PathBuf, PathBuf)> = None;

    if !snapshot.dirty && snapshot.file_path.is_some() && snapshot.password.is_none() {
        if let Some(fp) = snapshot.file_path {
            args.push(fp);
        }
    } else {
        let id = next_detach_id();
        let temp_pdf = tmp_dir.join(format!("rustpdf-detach-{id}.pdf"));
        let manifest_path = tmp_dir.join(format!("rustpdf-detach-{id}.json"));

        if let Err(e) = pdf_core::atomic_write_file(&temp_pdf, &snapshot.bytes) {
            let _ = std::fs::remove_file(&temp_pdf);
            return Err(format!("Failed to write detached PDF temp file: {e}"));
        }

        let manifest = DetachedManifest {
            temp_pdf: temp_pdf.to_string_lossy().to_string(),
            file_name: snapshot.file_name,
            original_path: snapshot.file_path,
            dirty: snapshot.dirty,
            password: snapshot.password,
        };
        let json = match serde_json::to_string(&manifest) {
            Ok(j) => j,
            Err(e) => {
                let _ = std::fs::remove_file(&temp_pdf);
                return Err(format!("Failed to serialize detached manifest: {e}"));
            }
        };
        if let Err(e) = write_manifest(&manifest_path, json.as_bytes()) {
            let _ = std::fs::remove_file(&manifest_path);
            let _ = std::fs::remove_file(&temp_pdf);
            return Err(format!("Failed to write detached manifest: {e}"));
        }

        args.push("--detach-manifest".to_string());
        args.push(manifest_path.to_string_lossy().to_string());
        created_files = Some((manifest_path, temp_pdf));
    }

    if let Err(e) = std::process::Command::new(exe).args(&args).spawn() {
        if let Some((manifest_path, temp_pdf)) = created_files {
            let _ = std::fs::remove_file(&manifest_path);
            let _ = std::fs::remove_file(&temp_pdf);
        }
        return Err(format!("Failed to launch new window: {e}"));
    }
    Ok(())
}

fn parse_detach_transfer_creator_pid(lower: &str) -> Option<u32> {
    let rest = lower
        .strip_prefix("rustpdf-detach-")
        .or_else(|| lower.strip_prefix("rustpdf-transfer-"))?;
    let first = rest.split('-').next()?;
    let pid = first.parse::<u32>().ok()?;
    (pid > 0).then_some(pid)
}

#[cfg(windows)]
fn is_process_running(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    if pid == std::process::id() {
        return true;
    }
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const STILL_ACTIVE: u32 = 259;
    const ERROR_ACCESS_DENIED: u32 = 5;
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(dw_desired_access: u32, b_inherit_handle: i32, dw_process_id: u32) -> isize;
        fn GetExitCodeProcess(h_process: isize, lp_exit_code: *mut u32) -> i32;
        fn CloseHandle(h_object: isize) -> i32;
        fn GetLastError() -> u32;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle == 0 {
            return GetLastError() == ERROR_ACCESS_DENIED;
        }
        let mut code: u32 = 0;
        let ok = GetExitCodeProcess(handle, &mut code);
        CloseHandle(handle);
        ok != 0 && code == STILL_ACTIVE
    }
}

#[cfg(not(windows))]
fn is_process_running(pid: u32) -> bool {
    pid == std::process::id()
}

/// Removes stale `rustpdf-detach-*` and `rustpdf-transfer-*` regular files older than 10 minutes
/// from `dir` without following directory junctions or file symlinks, skipping files whose
/// creator PID is still running.
pub(crate) fn cleanup_stale_detach_transfer_files(dir: &std::path::Path, now: SystemTime) {
    const MAX_AGE_SECS: u64 = 10 * 60;
    if !crate::handoff::is_real_dir_no_follow(dir) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        let lower = name_str.to_ascii_lowercase();
        if !lower.starts_with("rustpdf-detach-") && !lower.starts_with("rustpdf-transfer-") {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if !crate::update_state::is_plain_file(&meta) {
            continue;
        }
        let Ok(modified) = meta.modified() else {
            continue;
        };
        if let Ok(age) = now.duration_since(modified) {
            if age.as_secs() >= MAX_AGE_SECS {
                if parse_detach_transfer_creator_pid(&lower).is_some_and(is_process_running) {
                    continue;
                }
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

fn consume_detached_manifest_file(
    mgr: &DocumentManager,
    manifest_path: &str,
) -> Result<DocInfo, String> {
    let raw = std::fs::read_to_string(manifest_path)
        .map_err(|e| format!("Failed to read detached manifest: {e}"));
    let _ = std::fs::remove_file(manifest_path);
    let raw = raw?;

    let manifest: DetachedManifest = serde_json::from_str(&raw)
        .map_err(|e| format!("Failed to parse detached manifest: {e}"))?;

    let bytes_res = std::fs::read(&manifest.temp_pdf)
        .map_err(|e| format!("Failed to read detached PDF temp file: {e}"));
    let _ = std::fs::remove_file(&manifest.temp_pdf);
    let bytes = bytes_res?;

    mgr.open_detached_bytes(
        bytes,
        manifest.file_name,
        manifest.original_path,
        manifest.dirty,
        manifest.password,
    )
    .map_err(err_str)
}

#[tauri::command]
pub async fn detach_tab_to_new_window(
    state: State<'_, AppState>,
    doc_id: String,
    screen_x: Option<i32>,
    screen_y: Option<i32>,
) -> Result<(), String> {
    run_blocking(&state, move |mgr| {
        let snapshot = mgr.export_session_snapshot(&doc_id).map_err(err_str)?;
        let exe = std::env::current_exe()
            .map_err(|e| format!("Failed to locate executable: {e}"))?;
        let tmp_dir = std::env::temp_dir();
        spawn_detached_window_in_dir(&exe, &tmp_dir, snapshot, screen_x, screen_y)
    })
    .await
}

#[tauri::command]
pub async fn get_detached_startup_doc(
    state: State<'_, AppState>,
) -> Result<Option<DocInfo>, String> {
    let manifest_path = state.detached_manifest.lock().unwrap().take();
    let Some(manifest_path) = manifest_path else {
        return Ok(None);
    };

    run_blocking(&state, move |mgr| {
        let info = consume_detached_manifest_file(&mgr, &manifest_path)?;
        Ok(Some(info))
    })
    .await
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferTabInput {
    pub doc_id: String,
    pub current_page: usize,
    pub zoom: f64,
}

fn build_transferred_tab_spec(
    mgr: &DocumentManager,
    input: &TransferTabInput,
) -> Result<TransferredTabSpec, String> {
    let snapshot = mgr.export_session_snapshot(&input.doc_id).map_err(err_str)?;
    if !snapshot.dirty && snapshot.file_path.is_some() && snapshot.password.is_none() {
        Ok(TransferredTabSpec {
            temp_pdf: None,
            file_path: snapshot.file_path,
            file_name: snapshot.file_name,
            dirty: false,
            password: None,
            current_page: input.current_page,
            zoom: input.zoom,
        })
    } else {
        let id = next_detach_id();
        let temp_pdf = std::env::temp_dir().join(format!("rustpdf-transfer-{id}.pdf"));
        pdf_core::atomic_write_file(&temp_pdf, &snapshot.bytes)
            .map_err(|e| format!("Failed to write transfer PDF temp file: {e}"))?;
        Ok(TransferredTabSpec {
            temp_pdf: Some(temp_pdf.to_string_lossy().to_string()),
            file_path: snapshot.file_path,
            file_name: snapshot.file_name,
            dirty: snapshot.dirty,
            password: snapshot.password,
            current_page: input.current_page,
            zoom: input.zoom,
        })
    }
}

#[tauri::command]
pub fn probe_tab_drop_target(
    state: State<'_, AppState>,
    tab_count: Option<usize>,
) -> Result<Option<PeerWindowTarget>, String> {
    let count = tab_count.unwrap_or(1).max(1);
    let peer = window_ipc::find_peer_at_cursor(&state.window_ipc, false);
    window_ipc::update_dock_preview(
        &state.window_ipc,
        peer.as_ref().map(|p| p.pipe_name.as_str()),
        count,
    );
    Ok(peer)
}

#[tauri::command]
pub fn clear_tab_drop_preview(state: State<'_, AppState>) -> Result<(), String> {
    window_ipc::clear_active_dock_preview(&state.window_ipc);
    Ok(())
}

#[tauri::command]
pub async fn transfer_tabs_to_peer_window(
    state: State<'_, AppState>,
    target_pipe: Option<String>,
    tabs: Vec<TransferTabInput>,
) -> Result<bool, String> {
    if tabs.is_empty() {
        window_ipc::clear_active_dock_preview(&state.window_ipc);
        return Ok(false);
    }
    let resolved_pipe = match target_pipe {
        Some(p) if !p.trim().is_empty() => Some(p),
        _ => window_ipc::find_peer_at_cursor(&state.window_ipc, false).map(|t| t.pipe_name),
    };
    window_ipc::clear_active_dock_preview(&state.window_ipc);
    let Some(pipe_name) = resolved_pipe else {
        return Ok(false);
    };

    run_blocking(&state, move |mgr| {
        let mut specs: Vec<TransferredTabSpec> = Vec::with_capacity(tabs.len());
        for tab in &tabs {
            match build_transferred_tab_spec(&mgr, tab) {
                Ok(spec) => specs.push(spec),
                Err(err) => {
                    for s in &specs {
                        if let Some(ref tmp) = s.temp_pdf {
                            let _ = std::fs::remove_file(tmp);
                        }
                    }
                    return Err(err);
                }
            }
        }
        if let Err(err) = window_ipc::send_import_tabs(&pipe_name, &specs) {
            for s in &specs {
                if let Some(ref tmp) = s.temp_pdf {
                    let _ = std::fs::remove_file(tmp);
                }
            }
            return Err(err);
        }
        Ok(true)
    })
    .await
}

#[tauri::command]
pub fn take_pending_imported_tabs(state: State<'_, AppState>) -> Vec<ImportedTabPayload> {
    let mut guard = state.window_ipc.pending_imports.lock().unwrap();
    std::mem::take(&mut *guard)
}

#[tauri::command]
pub async fn open_pdf(
    state: State<'_, AppState>,
    path: String,
    password: Option<String>,
) -> Result<DocInfo, String> {
    let info = run_blocking(&state, move |mgr| {
        let res = mgr.open_pdf(&path, password).map_err(err_str)?;
        if let Some(ref fp) = res.file_path {
            record_recent_file(fp);
        }
        Ok(res)
    })
    .await?;
    Ok(info)
}

#[tauri::command]
pub async fn create_blank_pdf(
    state: State<'_, AppState>,
    width_pt: f32,
    height_pt: f32,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.create_blank_pdf(width_pt, height_pt).map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn close_doc(state: State<'_, AppState>, doc_id: String) -> Result<(), String> {
    run_blocking(&state, move |mgr| {
        mgr.close_doc(&doc_id);
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn save_doc(
    state: State<'_, AppState>,
    doc_id: String,
    target_path: Option<String>,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        let res = mgr
            .save_doc(&doc_id, target_path.as_deref())
            .map_err(err_str)?;
        if let Some(ref fp) = res.file_path {
            record_recent_file(fp);
        }
        Ok(res)
    })
    .await
}

#[tauri::command]
pub async fn get_doc_info(state: State<'_, AppState>, doc_id: String) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| mgr.get_doc_info(&doc_id).map_err(err_str)).await
}

#[tauri::command]
pub async fn undo(state: State<'_, AppState>, doc_id: String) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| mgr.undo(&doc_id).map_err(err_str)).await
}

#[tauri::command]
pub async fn redo(state: State<'_, AppState>, doc_id: String) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| mgr.redo(&doc_id).map_err(err_str)).await
}

#[tauri::command]
pub async fn list_system_fonts(state: State<'_, AppState>) -> Result<Vec<FontFamilyInfo>, String> {
    run_blocking(&state, move |mgr| Ok(mgr.list_system_fonts())).await
}

#[tauri::command]
pub async fn render_page(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
    scale: f32,
) -> Result<Response, String> {
    let bytes = run_blocking(&state, move |mgr| {
        mgr.render_page_bmp(&doc_id, page_index, scale)
            .and_then(|bmp| pack_page_bitmap(&bmp))
            .map_err(err_str)
    })
    .await?;
    Ok(Response::new(bytes))
}

#[tauri::command]
pub async fn render_page_masked(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
    scale: f32,
    hidden_obj_indices: Vec<usize>,
) -> Result<Response, String> {
    let bytes = run_blocking(&state, move |mgr| {
        mgr.render_page_masked_bmp(&doc_id, page_index, scale, &hidden_obj_indices)
            .and_then(|bmp| pack_page_bitmap(&bmp))
            .map_err(err_str)
    })
    .await?;
    Ok(Response::new(bytes))
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn render_page_tile(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
    virtual_w: u32,
    virtual_h: u32,
    tile_x: u32,
    tile_y: u32,
    tile_w: u32,
    tile_h: u32,
) -> Result<Response, String> {
    let bytes = run_blocking(&state, move |mgr| {
        mgr.render_page_tile_bmp(
            &doc_id, page_index, virtual_w, virtual_h, tile_x, tile_y, tile_w, tile_h,
        )
        .and_then(|bmp| pack_page_bitmap(&bmp))
        .map_err(err_str)
    })
    .await?;
    Ok(Response::new(bytes))
}

pub fn apply_win32_titlebar_theme(window: &tauri::WebviewWindow, is_dark: bool) {
    let _ = window.set_theme(Some(if is_dark {
        tauri::Theme::Dark
    } else {
        tauri::Theme::Light
    }));

    #[cfg(target_os = "windows")]
    {
        #[link(name = "dwmapi")]
        extern "system" {
            fn DwmSetWindowAttribute(
                hwnd: *mut std::ffi::c_void,
                dw_attribute: u32,
                pv_attribute: *const std::ffi::c_void,
                cb_attribute: u32,
            ) -> i32;
        }

        if let Ok(hwnd) = window.hwnd() {
            let raw = hwnd.0 as *mut std::ffi::c_void;
            let dark_val: i32 = if is_dark { 1 } else { 0 };
            // Win11 COLORREF (0x00BBGGRR) matching unified --surface, --text & --border
            let caption_color: u32 = if is_dark { 0x002B_221E } else { 0x00FF_FFFF };
            let text_color: u32 = if is_dark { 0x00F4_F0EE } else { 0x0027_1F1B };
            let corner_pref: u32 = 2; // DWMWCP_ROUND
            let border_color: u32 = if is_dark { 0x003D_3430 } else { 0x00D1_D3D6 };
            unsafe {
                let _ = DwmSetWindowAttribute(raw, 20, &dark_val as *const _ as *const _, 4);
                let _ = DwmSetWindowAttribute(raw, 19, &dark_val as *const _ as *const _, 4);
                let _ = DwmSetWindowAttribute(raw, 33, &corner_pref as *const _ as *const _, 4);
                let _ = DwmSetWindowAttribute(raw, 34, &border_color as *const _ as *const _, 4);
                let _ = DwmSetWindowAttribute(raw, 35, &caption_color as *const _ as *const _, 4);
                let _ = DwmSetWindowAttribute(raw, 36, &text_color as *const _ as *const _, 4);
            }
        }
    }
}

#[tauri::command]
pub fn set_window_theme(window: tauri::WebviewWindow, theme: String) -> Result<(), String> {
    apply_win32_titlebar_theme(&window, theme.eq_ignore_ascii_case("dark"));
    Ok(())
}

#[tauri::command]
pub fn get_user_preferences() -> Result<Option<UserPreferences>, String> {
    Ok(load_user_preferences_optional())
}

#[tauri::command]
pub fn set_user_preferences(
    window: tauri::WebviewWindow,
    theme: Option<String>,
    lang: Option<String>,
    auto_update: Option<bool>,
    update_reminders: Option<bool>,
) -> Result<UserPreferences, String> {
    let mut current = load_user_preferences();
    let theme_updated = theme.is_some();
    if let Some(t) = theme {
        current.theme = t;
    }
    if let Some(l) = lang {
        current.lang = l;
    }
    if let Some(a) = auto_update {
        current.auto_update = a;
    }
    if let Some(r) = update_reminders {
        current.update_reminders = r;
    }
    let next = normalize_user_preferences(current);
    if let Some(path) = preferences_path() {
        save_user_preferences_to_path(&path, &next)?;
    }
    if theme_updated {
        apply_win32_titlebar_theme(&window, next.theme == "dark");
    }
    Ok(next)
}

#[tauri::command]
pub async fn render_thumbnail(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
    max_width: u32,
) -> Result<Response, String> {
    let bytes = run_blocking(&state, move |mgr| {
        mgr.render_thumbnail_png(&doc_id, page_index, max_width)
            .map_err(err_str)
    })
    .await?;
    Ok(Response::new(bytes))
}

#[tauri::command]
pub async fn extract_page_text(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
) -> Result<String, String> {
    run_blocking(&state, move |mgr| {
        mgr.extract_page_text(&doc_id, page_index).map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn search_doc(
    state: State<'_, AppState>,
    doc_id: String,
    query: String,
) -> Result<Vec<SearchMatch>, String> {
    run_blocking(&state, move |mgr| {
        mgr.search_doc(&doc_id, &query).map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn search_smart(
    state: State<'_, AppState>,
    doc_ids: Vec<String>,
    query: String,
    enable_ocr: Option<bool>,
) -> Result<SmartSearchResponse, String> {
    let ocr = enable_ocr.unwrap_or(true);
    let md_mgr = Arc::clone(&state.md_manager);
    run_blocking(&state, move |mgr| {
        let (md_ids, pdf_ids): (Vec<String>, Vec<String>) =
            doc_ids.into_iter().partition(|id| id.starts_with("md-"));

        let mut resp = if pdf_ids.is_empty() {
            SmartSearchResponse {
                query: query.trim().to_string(),
                docs: Vec::new(),
                total_matches: 0,
                total_ocr_pages: 0,
                suggestions: Vec::new(),
            }
        } else {
            mgr.search_documents_smart(&pdf_ids, &query, ocr)
                .map_err(err_str)?
        };

        if !md_ids.is_empty() {
            let md_docs = md_mgr.search_docs(&md_ids, &query);
            for d in md_docs {
                resp.total_matches += d.matches.len();
                resp.docs.push(d);
            }
        }
        Ok(resp)
    })
    .await
}

#[tauri::command]
pub async fn get_bookmarks(
    state: State<'_, AppState>,
    doc_id: String,
) -> Result<Vec<BookmarkNode>, String> {
    run_blocking(&state, move |mgr| mgr.get_bookmarks(&doc_id).map_err(err_str)).await
}

#[tauri::command]
pub async fn list_page_objects(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
) -> Result<Vec<PageObjectInfo>, String> {
    run_blocking(&state, move |mgr| {
        mgr.list_page_objects(&doc_id, page_index).map_err(err_str)
    })
    .await
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn transform_object(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
    obj_index: usize,
    dx_norm: f32,
    dy_norm: f32,
    scale_x: f32,
    scale_y: f32,
    rotate_deg: f32,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.transform_object(
            &doc_id, page_index, obj_index, dx_norm, dy_norm, scale_x, scale_y, rotate_deg,
        )
        .map_err(err_str)
    })
    .await
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn transform_objects_batch(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
    obj_indices: Vec<usize>,
    dx_norm: f32,
    dy_norm: f32,
    scale_x: f32,
    scale_y: f32,
    rotate_deg: f32,
    flip_h: bool,
    flip_v: bool,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.transform_objects_batch(
            &doc_id,
            page_index,
            &obj_indices,
            dx_norm,
            dy_norm,
            scale_x,
            scale_y,
            rotate_deg,
            flip_h,
            flip_v,
        )
        .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn set_object_style(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
    obj_index: usize,
    fill_rgba: Option<[u8; 4]>,
    stroke_rgba: Option<[u8; 4]>,
    stroke_width: Option<f32>,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.set_object_style(
            &doc_id,
            page_index,
            obj_index,
            fill_rgba,
            stroke_rgba,
            stroke_width,
        )
        .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn set_object_style_ext(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
    req: ObjectStyleExtReq,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.set_object_style_ext(&doc_id, page_index, &req)
            .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn set_shape_text(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
    obj_index: usize,
    spec: ShapeTextSpec,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.set_shape_text(&doc_id, page_index, obj_index, spec)
            .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn delete_object(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
    obj_index: usize,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.delete_object(&doc_id, page_index, obj_index)
            .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn delete_objects_batch(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
    obj_indices: Vec<usize>,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.delete_objects_batch(&doc_id, page_index, &obj_indices)
            .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn reorder_object_z(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
    obj_index: usize,
    to_front: bool,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.reorder_object_z(&doc_id, page_index, obj_index, to_front)
            .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn reorder_object_z_step(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
    obj_index: usize,
    mode: String,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.reorder_object_z_step(&doc_id, page_index, obj_index, &mode)
            .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn align_objects(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
    obj_indices: Vec<usize>,
    op: String,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.align_objects(&doc_id, page_index, &obj_indices, &op)
            .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn duplicate_objects(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
    obj_indices: Vec<usize>,
    offset_norm_x: f32,
    offset_norm_y: f32,
) -> Result<(DocInfo, Vec<usize>), String> {
    run_blocking(&state, move |mgr| {
        mgr.duplicate_objects(&doc_id, page_index, &obj_indices, offset_norm_x, offset_norm_y)
            .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn ungroup_form_object(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
    form_obj_index: usize,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.ungroup_form_object(&doc_id, page_index, form_obj_index)
            .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn insert_image_object(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
    img_path: String,
    norm_rect: NormRect,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.insert_image_object(&doc_id, page_index, &img_path, norm_rect)
            .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn replace_image_object(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
    obj_index: usize,
    img_path: String,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.replace_image_object(&doc_id, page_index, obj_index, &img_path)
            .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn insert_rect_object(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
    norm_rect: NormRect,
    fill_rgba: [u8; 4],
    stroke_rgba: [u8; 4],
    stroke_width: f32,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.insert_rect_object(
            &doc_id,
            page_index,
            norm_rect,
            fill_rgba,
            stroke_rgba,
            stroke_width,
        )
        .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn insert_shape_object(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
    req: InsertShapeReq,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.insert_shape_object(&doc_id, page_index, &req)
            .map_err(err_str)
    })
    .await
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn replace_text_object(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
    obj_index: usize,
    new_text: String,
    font_family: String,
    bold: bool,
    italic: bool,
    font_size: f32,
    fill_rgba: [u8; 4],
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.replace_text_object(
            &doc_id,
            page_index,
            obj_index,
            &new_text,
            &font_family,
            bold,
            italic,
            font_size,
            fill_rgba,
        )
        .map_err(err_str)
    })
    .await
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn add_text_object(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
    text: String,
    norm_x: f32,
    norm_y: f32,
    font_family: String,
    bold: bool,
    italic: bool,
    font_size: f32,
    fill_rgba: [u8; 4],
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.add_text_object(
            &doc_id,
            page_index,
            &text,
            norm_x,
            norm_y,
            &font_family,
            bold,
            italic,
            font_size,
            fill_rgba,
        )
        .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn crop_pages(
    state: State<'_, AppState>,
    doc_id: String,
    pages: Vec<usize>,
    crop_norm: NormRect,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.crop_pages(&doc_id, &pages, crop_norm).map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn rotate_pages(
    state: State<'_, AppState>,
    doc_id: String,
    pages: Vec<usize>,
    delta_steps_90: i32,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.rotate_pages(&doc_id, &pages, delta_steps_90)
            .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn delete_pages(
    state: State<'_, AppState>,
    doc_id: String,
    pages: Vec<usize>,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.delete_pages(&doc_id, &pages).map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn insert_blank_page(
    state: State<'_, AppState>,
    doc_id: String,
    at: usize,
    like: usize,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.insert_blank_page(&doc_id, at, like).map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn split_page_grid(
    state: State<'_, AppState>,
    doc_id: String,
    pages: Vec<usize>,
    cols: u32,
    rows: u32,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.split_page_grid(&doc_id, &pages, cols, rows)
            .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn resize_pages(
    state: State<'_, AppState>,
    doc_id: String,
    pages: Vec<usize>,
    target_w_pt: f32,
    target_h_pt: f32,
    fit_mode: FitMode,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.resize_pages(&doc_id, &pages, target_w_pt, target_h_pt, fit_mode)
            .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn organize_pages(
    state: State<'_, AppState>,
    doc_id: String,
    steps: Vec<OrganizeStep>,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.organize_pages(&doc_id, &steps).map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn smart_auto_rotate(
    state: State<'_, AppState>,
    doc_id: String,
    apply: bool,
) -> Result<(Vec<(usize, i32)>, Option<DocInfo>), String> {
    run_blocking(&state, move |mgr| {
        mgr.smart_auto_rotate(&doc_id, apply).map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn split_pdf_to_folder(
    state: State<'_, AppState>,
    doc_id: String,
    ranges: Vec<Vec<usize>>,
    output_dir: String,
    base_name: String,
) -> Result<Vec<String>, String> {
    run_blocking(&state, move |mgr| {
        mgr.split_pdf_to_folder(&doc_id, &ranges, &output_dir, &base_name)
            .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn extract_pages_to_file(
    state: State<'_, AppState>,
    doc_id: String,
    pages: Vec<usize>,
    output_path: String,
) -> Result<String, String> {
    run_blocking(&state, move |mgr| {
        mgr.extract_pages_to_file(&doc_id, &pages, &output_path)
            .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn merge_files_to_doc(
    state: State<'_, AppState>,
    inputs: Vec<MergeInput>,
    flatten_dpi: Option<u32>,
    file_name: String,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.merge_files_to_doc(&inputs, flatten_dpi, &file_name)
            .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn probe_merge_input(
    state: State<'_, AppState>,
    input: MergeInput,
) -> Result<MergeProbe, String> {
    run_blocking(&state, move |mgr| mgr.probe_merge_input(&input).map_err(err_str)).await
}

#[tauri::command]
pub async fn merge_input_thumb(
    state: State<'_, AppState>,
    input: MergeInput,
    max_width: u32,
) -> Result<Response, String> {
    run_blocking(&state, move |mgr| {
        mgr.merge_input_thumb(&input, max_width).map_err(err_str)
    })
    .await
    .map(Response::new)
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn build_nup_to_file(
    state: State<'_, AppState>,
    doc_id: String,
    cols: u32,
    rows: u32,
    sheet_w_pt: f32,
    sheet_h_pt: f32,
    margin_pt: f32,
    gap_pt: f32,
    draw_border: bool,
    output_path: String,
) -> Result<String, String> {
    run_blocking(&state, move |mgr| {
        mgr.build_nup_to_file(
            &doc_id,
            cols,
            rows,
            sheet_w_pt,
            sheet_h_pt,
            margin_pt,
            gap_pt,
            draw_border,
            &output_path,
        )
        .map_err(err_str)
    })
    .await
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn build_booklet_to_file(
    state: State<'_, AppState>,
    doc_id: String,
    sheet_w_pt: f32,
    sheet_h_pt: f32,
    gutter_pt: f32,
    draw_fold_line: bool,
    rtl: bool,
    output_path: String,
) -> Result<String, String> {
    run_blocking(&state, move |mgr| {
        mgr.build_booklet_to_file(
            &doc_id,
            sheet_w_pt,
            sheet_h_pt,
            gutter_pt,
            draw_fold_line,
            rtl,
            &output_path,
        )
        .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn extract_pages_to_doc(
    state: State<'_, AppState>,
    doc_id: String,
    pages: Vec<usize>,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.extract_pages_to_doc(&doc_id, &pages).map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn combine_pages_to_doc(
    state: State<'_, AppState>,
    pages: Vec<CombinePage>,
    file_name: String,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.combine_pages_to_doc(&pages, &file_name).map_err(err_str)
    })
    .await
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn build_nup_to_doc(
    state: State<'_, AppState>,
    doc_id: String,
    cols: u32,
    rows: u32,
    sheet_w_pt: f32,
    sheet_h_pt: f32,
    margin_pt: f32,
    gap_pt: f32,
    draw_border: bool,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.build_nup_to_doc(
            &doc_id,
            cols,
            rows,
            sheet_w_pt,
            sheet_h_pt,
            margin_pt,
            gap_pt,
            draw_border,
        )
        .map_err(err_str)
    })
    .await
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn build_booklet_to_doc(
    state: State<'_, AppState>,
    doc_id: String,
    sheet_w_pt: f32,
    sheet_h_pt: f32,
    gutter_pt: f32,
    draw_fold_line: bool,
    rtl: bool,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.build_booklet_to_doc(
            &doc_id,
            sheet_w_pt,
            sheet_h_pt,
            gutter_pt,
            draw_fold_line,
            rtl,
        )
        .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn read_image_thumb_png(
    state: State<'_, AppState>,
    path: String,
    max_width: Option<u32>,
) -> Result<Response, String> {
    let mw = max_width.unwrap_or(240);
    let bytes = run_blocking(&state, move |mgr| {
        mgr.read_image_thumb_png(&path, mw).map_err(err_str)
    })
    .await?;
    Ok(Response::new(bytes))
}

#[tauri::command]
pub async fn apply_page_numbers(
    state: State<'_, AppState>,
    doc_id: String,
    cfg: PageNumberConfig,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.apply_page_numbers(&doc_id, &cfg).map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn apply_watermark(
    state: State<'_, AppState>,
    doc_id: String,
    cfg: WatermarkConfig,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.apply_watermark(&doc_id, &cfg).map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn get_recent_files(state: State<'_, AppState>) -> Result<Vec<RecentFileEntry>, String> {
    run_blocking(&state, |_| Ok(load_recent_list())).await
}

#[tauri::command]
pub async fn remove_recent_file(
    state: State<'_, AppState>,
    path: String,
) -> Result<Vec<RecentFileEntry>, String> {
    run_blocking(&state, move |_| {
        let mut list = load_recent_list();
        list.retain(|e| !e.path.eq_ignore_ascii_case(&path));
        save_recent_list(&list);
        Ok(list)
    })
    .await
}

#[tauri::command]
pub async fn clear_recent_files(state: State<'_, AppState>) -> Result<(), String> {
    run_blocking(&state, |_| {
        save_recent_list(&[]);
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn get_page_text_map(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
) -> Result<PageTextMap, String> {
    run_blocking(&state, move |mgr| {
        mgr.get_page_text_map(&doc_id, page_index).map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn get_page_image_text_map(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
) -> Result<PageTextMap, String> {
    run_blocking(&state, move |mgr| {
        mgr.get_page_image_text_map(&doc_id, page_index)
            .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn list_printers(state: State<'_, AppState>) -> Result<Vec<PrinterInfo>, String> {
    run_blocking(&state, move |mgr| mgr.list_printers().map_err(err_str)).await
}

#[tauri::command]
pub async fn print_doc(
    state: State<'_, AppState>,
    doc_id: String,
    cfg: PrintConfig,
) -> Result<(), String> {
    run_blocking(&state, move |mgr| mgr.print_doc(&doc_id, &cfg).map_err(err_str)).await
}

#[tauri::command]
pub async fn export_pages_to_images(
    state: State<'_, AppState>,
    doc_id: String,
    pages: Vec<usize>,
    output_dir: String,
    format: String,
    dpi: u32,
) -> Result<Vec<String>, String> {
    run_blocking(&state, move |mgr| {
        mgr.export_pages_to_images(&doc_id, &pages, &output_dir, &format, dpi)
            .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn export_doc_to_text(
    state: State<'_, AppState>,
    doc_id: String,
    pages: Vec<usize>,
    output_path: String,
) -> Result<String, String> {
    run_blocking(&state, move |mgr| {
        mgr.export_doc_to_text(&doc_id, &pages, &output_path)
            .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn get_doc_metadata(
    state: State<'_, AppState>,
    doc_id: String,
) -> Result<PdfMetadataInfo, String> {
    run_blocking(&state, move |mgr| mgr.get_doc_metadata(&doc_id).map_err(err_str)).await
}

#[tauri::command]
pub async fn set_doc_metadata(
    state: State<'_, AppState>,
    doc_id: String,
    update: PdfMetadataUpdate,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.set_doc_metadata(&doc_id, &update).map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn set_doc_password(
    state: State<'_, AppState>,
    doc_id: String,
    new_password: Option<String>,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.set_doc_password(&doc_id, new_password).map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn list_page_annotations(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
) -> Result<Vec<AnnotationInfo>, String> {
    run_blocking(&state, move |mgr| {
        mgr.list_page_annotations(&doc_id, page_index)
            .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn add_page_annotation(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
    req: CreateAnnotationReq,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.add_page_annotation(&doc_id, page_index, &req)
            .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn delete_page_annotation(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
    annot_index: usize,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.delete_page_annotation(&doc_id, page_index, annot_index)
            .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn flatten_page_annotations(
    state: State<'_, AppState>,
    doc_id: String,
    pages: Vec<usize>,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.flatten_page_annotations(&doc_id, &pages)
            .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn audit_pdf_space(
    state: State<'_, AppState>,
    doc_id: String,
) -> Result<PdfSpaceAudit, String> {
    run_blocking(&state, move |mgr| {
        mgr.audit_pdf_space(&doc_id).map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn compress_pdf(
    state: State<'_, AppState>,
    doc_id: String,
    preset: CompressPreset,
) -> Result<CompressResult, String> {
    run_blocking(&state, move |mgr| {
        mgr.compress_pdf(&doc_id, preset).map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn compress_pdf_advanced(
    app: AppHandle,
    state: State<'_, AppState>,
    doc_id: String,
    req: CompressPdfReq,
) -> Result<CompressResult, String> {
    let cancel = Arc::clone(&state.compress_cancel);
    cancel.store(false, Ordering::Relaxed);
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || {
        mgr.compress_pdf_advanced(&doc_id, &req, &cancel, |progress| {
            let _ = app.emit("compress-progress", &progress);
        })
        .map_err(err_str)
    })
    .await
    .map_err(|e| format!("Task join error: {e}"))?
}

#[tauri::command]
pub fn cancel_compress_pdf(state: State<'_, AppState>) {
    state.compress_cancel.store(true, Ordering::Relaxed);
}

#[tauri::command]
pub async fn detect_scanned_pages(
    state: State<'_, AppState>,
    doc_id: String,
) -> Result<Vec<ScanPageInfo>, String> {
    run_blocking(&state, move |mgr| mgr.detect_scanned_pages(&doc_id).map_err(err_str)).await
}

/// Binary payload: `[u32 LE json_len][report json][u32 LE before_len][before JPEG][after PNG]`.
#[tauri::command]
pub async fn preview_scan_clean(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
    opts: ScanCleanOptions,
) -> Result<Response, String> {
    let (report, before, after) = run_blocking(&state, move |mgr| {
        mgr.preview_scan_clean(&doc_id, page_index, &opts).map_err(err_str)
    })
    .await?;
    let json = serde_json::to_vec(&report).map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(8 + json.len() + before.len() + after.len());
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(&json);
    out.extend_from_slice(&(before.len() as u32).to_le_bytes());
    out.extend_from_slice(&before);
    out.extend_from_slice(&after);
    Ok(Response::new(out))
}

#[tauri::command]
pub async fn clean_scanned_pages(
    app: AppHandle,
    state: State<'_, AppState>,
    doc_id: String,
    opts: ScanCleanOptions,
) -> Result<ScanCleanResult, String> {
    let cancel = Arc::clone(&state.scan_clean_cancel);
    cancel.store(false, Ordering::Relaxed);
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || {
        mgr.clean_scanned_pages(&doc_id, &opts, &cancel, |progress| {
            let _ = app.emit("scan-clean-progress", &progress);
        })
        .map_err(err_str)
    })
    .await
    .map_err(|e| format!("Task join error: {e}"))?
}

#[tauri::command]
pub fn cancel_clean_scanned_pages(state: State<'_, AppState>) {
    state.scan_clean_cancel.store(true, Ordering::Relaxed);
}

#[tauri::command]
pub async fn analyze_photo(
    state: State<'_, AppState>,
    path: String,
) -> Result<PhotoScanInfo, String> {
    run_blocking(&state, move |mgr| mgr.analyze_photo(&path).map_err(err_str)).await
}

#[tauri::command]
pub async fn photo_display_jpeg(
    state: State<'_, AppState>,
    path: String,
    max_side: Option<u32>,
) -> Result<Response, String> {
    let side = max_side.unwrap_or(1600).clamp(64, 4096);
    let bytes = run_blocking(&state, move |mgr| {
        mgr.photo_display_jpeg(&path, side).map_err(err_str)
    })
    .await?;
    Ok(Response::new(bytes))
}

#[tauri::command]
pub async fn preview_photo_scan(
    state: State<'_, AppState>,
    item: PhotoScanItem,
    opts: PhotoScanOptions,
    max_side: Option<u32>,
) -> Result<Response, String> {
    let side = max_side.unwrap_or(1200).clamp(64, 4096);
    let bytes = run_blocking(&state, move |mgr| {
        mgr.preview_photo_scan(&item, &opts, side).map_err(err_str)
    })
    .await?;
    Ok(Response::new(bytes))
}

#[tauri::command]
pub async fn photos_to_scan_pdf(
    app: AppHandle,
    state: State<'_, AppState>,
    items: Vec<PhotoScanItem>,
    opts: PhotoScanOptions,
) -> Result<DocInfo, String> {
    let cancel = Arc::clone(&state.photo_scan_cancel);
    cancel.store(false, Ordering::Relaxed);
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || {
        mgr.photos_to_scan_pdf(&items, &opts, &cancel, |progress| {
            let _ = app.emit("photo-scan-progress", &progress);
        })
        .map_err(err_str)
    })
    .await
    .map_err(|e| format!("Task join error: {e}"))?
}

#[tauri::command]
pub fn cancel_photos_to_scan_pdf(state: State<'_, AppState>) {
    state.photo_scan_cancel.store(true, Ordering::Relaxed);
}

#[tauri::command]
pub fn clear_photo_scan_cache(state: State<'_, AppState>) {
    state.manager.clear_photo_scan_cache();
}

#[tauri::command]
pub async fn detect_blank_pages(
    app: AppHandle,
    state: State<'_, AppState>,
    doc_id: String,
) -> Result<Vec<BlankPage>, String> {
    let cancel = Arc::clone(&state.blank_pages_cancel);
    cancel.store(false, Ordering::Relaxed);
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || {
        mgr.detect_blank_pages(&doc_id, &cancel, |progress| {
            let _ = app.emit("blank-pages-progress", &progress);
        })
        .map_err(err_str)
    })
    .await
    .map_err(|e| format!("Task join error: {e}"))?
}

#[tauri::command]
pub fn cancel_detect_blank_pages(state: State<'_, AppState>) {
    state.blank_pages_cancel.store(true, Ordering::Relaxed);
}

#[tauri::command]
pub async fn update_page_annotation(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
    annot_index: usize,
    new_rect: Option<NormRect>,
    new_color: Option<[u8; 4]>,
    new_contents: Option<String>,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.update_page_annotation(
            &doc_id,
            page_index,
            annot_index,
            new_rect,
            new_color,
            new_contents,
        )
        .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn list_signing_certs(
    state: State<'_, AppState>,
) -> Result<Vec<SigningCertInfo>, String> {
    run_blocking(&state, move |mgr| {
        mgr.list_signing_certs().map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn sign_pdf(
    state: State<'_, AppState>,
    doc_id: String,
    req: SignPdfReq,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.sign_pdf(&doc_id, &req).map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn verify_pdf_signatures(
    state: State<'_, AppState>,
    doc_id: String,
) -> Result<Vec<PdfSignatureStatus>, String> {
    run_blocking(&state, move |mgr| {
        mgr.verify_pdf_signatures(&doc_id).map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn restore_signed_revision(
    state: State<'_, AppState>,
    doc_id: String,
    signed_revision_end: usize,
    output_path: String,
) -> Result<(), String> {
    run_blocking(&state, move |mgr| {
        mgr.restore_signed_revision(&doc_id, signed_revision_end, &output_path)
            .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn apply_redactions(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
    rects: Vec<NormRect>,
    fill_rgba: [u8; 4],
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.apply_redactions(&doc_id, page_index, &rects, fill_rgba)
            .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn save_doc_variant(
    state: State<'_, AppState>,
    doc_id: String,
    output_path: String,
    flatten_all: bool,
    compress_preset: Option<CompressPreset>,
    password: Option<String>,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        let res = mgr
            .save_doc_variant(&doc_id, &output_path, flatten_all, compress_preset, password)
            .map_err(err_str)?;
        record_recent_file(&output_path);
        Ok(res)
    })
    .await
}

#[tauri::command]
pub async fn list_ocr_languages(
    state: State<'_, AppState>,
) -> Result<Vec<OcrLangInfo>, String> {
    run_blocking(&state, move |mgr| {
        mgr.list_ocr_languages().map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn ocr_pages(
    state: State<'_, AppState>,
    doc_id: String,
    req: OcrPagesReq,
) -> Result<OcrPagesResult, String> {
    run_blocking(&state, move |mgr| {
        mgr.ocr_pages(&doc_id, &req).map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn list_page_paragraphs(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
) -> Result<Vec<ParagraphInfo>, String> {
    run_blocking(&state, move |mgr| {
        mgr.list_page_paragraphs(&doc_id, page_index)
            .map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn replace_paragraph_text(
    state: State<'_, AppState>,
    doc_id: String,
    req: ReplaceParagraphReq,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.replace_paragraph_text(&doc_id, &req).map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn split_text_block(
    state: State<'_, AppState>,
    doc_id: String,
    req: ReplaceParagraphReq,
    chars_before: usize,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.split_text_block(&doc_id, &req, chars_before).map_err(err_str)
    })
    .await
}

#[tauri::command]
pub async fn join_text_blocks(
    state: State<'_, AppState>,
    doc_id: String,
    page_index: usize,
    obj_indices: Vec<usize>,
) -> Result<DocInfo, String> {
    run_blocking(&state, move |mgr| {
        mgr.join_text_blocks(&doc_id, page_index, &obj_indices).map_err(err_str)
    })
    .await
}

fn find_shell_preview_dll() -> PathBuf {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("bin").join("rustpdf_shell_preview.dll"));
            candidates.push(dir.join("rustpdf_shell_preview.dll"));
            candidates.push(
                dir.join("resources")
                    .join("bin")
                    .join("rustpdf_shell_preview.dll"),
            );
            if let Some(p1) = dir.parent() {
                if let Some(p2) = p1.parent() {
                    candidates.push(
                        p2.join("resources")
                            .join("bin")
                            .join("rustpdf_shell_preview.dll"),
                    );
                }
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(
            cwd.join("resources")
                .join("bin")
                .join("rustpdf_shell_preview.dll"),
        );
        candidates.push(
            cwd.join("..")
                .join("resources")
                .join("bin")
                .join("rustpdf_shell_preview.dll"),
        );
    }
    candidates
        .iter()
        .find(|p| p.is_file())
        .cloned()
        .unwrap_or_else(|| {
            candidates
                .into_iter()
                .next()
                .unwrap_or_else(|| PathBuf::from("bin\\rustpdf_shell_preview.dll"))
        })
}

fn find_named_icon(icon_name: &str) -> PathBuf {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("icons").join(icon_name));
            candidates.push(dir.join("resources").join("icons").join(icon_name));
            if let Some(p1) = dir.parent() {
                if let Some(p2) = p1.parent() {
                    candidates.push(p2.join("resources").join("icons").join(icon_name));
                }
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("resources").join("icons").join(icon_name));
        candidates.push(cwd.join("..").join("resources").join("icons").join(icon_name));
    }
    candidates
        .into_iter()
        .find(|p| p.is_file())
        .unwrap_or_else(|| std::env::current_exe().unwrap_or_else(|_| PathBuf::from("rustpdf.exe")))
}

fn find_doc_icon() -> PathBuf {
    find_named_icon("rustpdf-doc.ico")
}

fn find_md_icon() -> PathBuf {
    find_named_icon("rustpdf-md.ico")
}

#[cfg(windows)]
mod shell_reg {
    use super::*;
    use std::ffi::c_void;

    const HKEY_CURRENT_USER: isize = 0x8000_0001_u32 as isize;
    const HKEY_LOCAL_MACHINE: isize = 0x8000_0002_u32 as isize;
    const KEY_READ: u32 = 0x0002_0019;
    const KEY_WRITE: u32 = 0x0002_0006;
    const REG_SZ: u32 = 1;
    const REG_DWORD: u32 = 4;
    const SHCNE_ASSOCCHANGED: i32 = 0x0800_0000;
    const SHCNF_IDLIST: u32 = 0x0000;
    const SW_SHOWNORMAL: i32 = 1;

    const PROG_ID: &str = "RustPDF.Document";
    const MD_PROG_ID: &str = "RustPDF.Markdown";
    const CLSID: &str = "{D94A2701-5255-5354-5044-465052455631}";
    const APP_ID: &str = "{6d2b5079-2f0b-48dd-ab7f-97cec514d30b}";
    const THUMB_GUID: &str = "{e357fccd-a995-4576-b01f-234630154e96}";
    const PREVIEW_GUID: &str = "{8895b1c6-b41f-4c1c-a562-0d564250836f}";

    #[link(name = "advapi32")]
    extern "system" {
        fn RegCreateKeyExW(
            h_key: isize,
            lp_sub_key: *const u16,
            reserved: u32,
            lp_class: *const u16,
            dw_options: u32,
            sam_desired: u32,
            lp_security_attributes: *const c_void,
            phk_result: *mut isize,
            lpdw_disposition: *mut u32,
        ) -> i32;
        fn RegOpenKeyExW(
            h_key: isize,
            lp_sub_key: *const u16,
            ul_options: u32,
            sam_desired: u32,
            phk_result: *mut isize,
        ) -> i32;
        fn RegQueryValueExW(
            h_key: isize,
            lp_value_name: *const u16,
            lp_reserved: *mut u32,
            lp_type: *mut u32,
            lp_data: *mut u8,
            lpcb_data: *mut u32,
        ) -> i32;
        fn RegSetValueExW(
            h_key: isize,
            lp_value_name: *const u16,
            reserved: u32,
            dw_type: u32,
            lp_data: *const u8,
            cb_data: u32,
        ) -> i32;
        fn RegDeleteValueW(h_key: isize, lp_value_name: *const u16) -> i32;
        fn RegDeleteTreeW(h_key: isize, lp_sub_key: *const u16) -> i32;
        fn RegCloseKey(h_key: isize) -> i32;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn SHChangeNotify(
            w_event_id: i32,
            u_flags: u32,
            dw_item1: *const c_void,
            dw_item2: *const c_void,
        );
        fn ShellExecuteW(
            hwnd: isize,
            lp_operation: *const u16,
            lp_file: *const u16,
            lp_parameters: *const u16,
            lp_directory: *const u16,
            n_show_cmd: i32,
        ) -> isize;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn key_exists_in(root: isize, subkey: &str) -> bool {
        let sk = wide(subkey);
        let mut hkey: isize = 0;
        unsafe {
            let rc = RegOpenKeyExW(root, sk.as_ptr(), 0, KEY_READ, &mut hkey);
            if rc == 0 {
                RegCloseKey(hkey);
                true
            } else {
                false
            }
        }
    }

    fn get_sz_in(root: isize, subkey: &str, name: Option<&str>) -> Option<String> {
        let sk = wide(subkey);
        let mut hkey: isize = 0;
        let rc = unsafe { RegOpenKeyExW(root, sk.as_ptr(), 0, KEY_READ, &mut hkey) };
        if rc != 0 {
            return None;
        }
        let n_wide = name.map(wide);
        let n_ptr = n_wide.as_ref().map_or(std::ptr::null(), |v| v.as_ptr());
        let mut reg_type: u32 = 0;
        let mut cb_data: u32 = 0;
        let rc2 = unsafe {
            RegQueryValueExW(
                hkey,
                n_ptr,
                std::ptr::null_mut(),
                &mut reg_type,
                std::ptr::null_mut(),
                &mut cb_data,
            )
        };
        if rc2 != 0 || cb_data < 2 || (reg_type != REG_SZ && reg_type != 2) {
            unsafe { RegCloseKey(hkey) };
            return None;
        }
        let mut buf = vec![0u16; (cb_data as usize + 1) / 2];
        let mut cb_actual = (buf.len() * 2) as u32;
        let rc3 = unsafe {
            RegQueryValueExW(
                hkey,
                n_ptr,
                std::ptr::null_mut(),
                &mut reg_type,
                buf.as_mut_ptr() as *mut u8,
                &mut cb_actual,
            )
        };
        unsafe { RegCloseKey(hkey) };
        if rc3 != 0 {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }

    fn set_sz(subkey: &str, name: Option<&str>, val: &str) -> Result<(), String> {
        let sk = wide(subkey);
        let mut hkey: isize = 0;
        let rc = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                sk.as_ptr(),
                0,
                std::ptr::null(),
                0,
                KEY_WRITE,
                std::ptr::null(),
                &mut hkey,
                std::ptr::null_mut(),
            )
        };
        if rc != 0 {
            return Err(format!("RegCreateKeyExW({}) failed: {}", subkey, rc));
        }
        let v_wide = wide(val);
        let n_wide = name.map(wide);
        let n_ptr = n_wide.as_ref().map_or(std::ptr::null(), |v| v.as_ptr());
        let rc2 = unsafe {
            RegSetValueExW(
                hkey,
                n_ptr,
                0,
                REG_SZ,
                v_wide.as_ptr() as *const u8,
                (v_wide.len() * 2) as u32,
            )
        };
        unsafe { RegCloseKey(hkey) };
        if rc2 != 0 {
            return Err(format!("RegSetValueExW({}) failed: {}", subkey, rc2));
        }
        Ok(())
    }

    fn set_dword(subkey: &str, name: &str, val: u32) -> Result<(), String> {
        let sk = wide(subkey);
        let mut hkey: isize = 0;
        let rc = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                sk.as_ptr(),
                0,
                std::ptr::null(),
                0,
                KEY_WRITE,
                std::ptr::null(),
                &mut hkey,
                std::ptr::null_mut(),
            )
        };
        if rc != 0 {
            return Err(format!("RegCreateKeyExW({}) failed: {}", subkey, rc));
        }
        let n_wide = wide(name);
        let bytes = val.to_le_bytes();
        let rc2 = unsafe {
            RegSetValueExW(
                hkey,
                n_wide.as_ptr(),
                0,
                REG_DWORD,
                bytes.as_ptr(),
                bytes.len() as u32,
            )
        };
        unsafe { RegCloseKey(hkey) };
        if rc2 != 0 {
            return Err(format!("RegSetValueExW({}) failed: {}", subkey, rc2));
        }
        Ok(())
    }

    pub fn get_status() -> ShellPreviewStatus {
        let dll = find_shell_preview_dll();
        let dll_exists = dll.is_file();
        let dll_path = dll.to_string_lossy().to_string();

        let inproc = format!("Software\\Classes\\CLSID\\{}\\InprocServer32", CLSID);
        let registered =
            key_exists_in(HKEY_CURRENT_USER, &inproc) || key_exists_in(HKEY_LOCAL_MACHINE, &inproc);

        ShellPreviewStatus {
            registered,
            dll_path,
            dll_exists,
        }
    }

    pub fn set_registered(enable: bool) -> Result<ShellPreviewStatus, String> {
        let dll = find_shell_preview_dll();
        if enable {
            if !dll.is_file() {
                return Err(format!(
                    "Shell preview DLL not found at {}",
                    dll.display()
                ));
            }
            let dll_str = dll.to_string_lossy().to_string();
            let clsid_root = format!("Software\\Classes\\CLSID\\{}", CLSID);
            set_sz(&clsid_root, None, "RustPDF Shell Preview & Thumbnail Handler")?;
            set_sz(&clsid_root, Some("AppID"), APP_ID)?;
            set_dword(&clsid_root, "DisableLowILProcessIsolation", 1)?;

            let inproc = format!("{}\\InprocServer32", clsid_root);
            set_sz(&inproc, None, &dll_str)?;
            set_sz(&inproc, Some("ThreadingModel"), "Apartment")?;

            set_sz(
                "Software\\Microsoft\\Windows\\CurrentVersion\\PreviewHandlers",
                Some(CLSID),
                "RustPDF Shell Preview",
            )?;
            set_sz(
                &format!("Software\\Classes\\.pdf\\ShellEx\\{}", THUMB_GUID),
                None,
                CLSID,
            )?;
            set_sz(
                &format!("Software\\Classes\\.pdf\\ShellEx\\{}", PREVIEW_GUID),
                None,
                CLSID,
            )?;
        } else {
            for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
                let clsid_root = wide(&format!("Software\\Classes\\CLSID\\{}", CLSID));
                unsafe {
                    let _ = RegDeleteTreeW(root, clsid_root.as_ptr());
                }
                let ph_key = wide("Software\\Microsoft\\Windows\\CurrentVersion\\PreviewHandlers");
                let mut hkey: isize = 0;
                unsafe {
                    if RegOpenKeyExW(root, ph_key.as_ptr(), 0, KEY_WRITE, &mut hkey) == 0 {
                        let v = wide(CLSID);
                        let _ = RegDeleteValueW(hkey, v.as_ptr());
                        RegCloseKey(hkey);
                    }
                    let thumb_k = wide(&format!("Software\\Classes\\.pdf\\ShellEx\\{}", THUMB_GUID));
                    let _ = RegDeleteTreeW(root, thumb_k.as_ptr());
                    let prev_k = wide(&format!("Software\\Classes\\.pdf\\ShellEx\\{}", PREVIEW_GUID));
                    let _ = RegDeleteTreeW(root, prev_k.as_ptr());
                }
            }
            let inproc = format!("Software\\Classes\\CLSID\\{}\\InprocServer32", CLSID);
            if key_exists_in(HKEY_LOCAL_MACHINE, &inproc) {
                return Err(
                    "Explorer Preview is registered system-wide (HKLM). Run RustPDF as Administrator to disable it."
                        .into(),
                );
            }
        }

        unsafe {
            SHChangeNotify(
                SHCNE_ASSOCCHANGED,
                SHCNF_IDLIST,
                std::ptr::null(),
                std::ptr::null(),
            );
        }
        Ok(get_status())
    }

    pub fn get_default_pdf_status() -> DefaultPdfAppStatus {
        let prog_cmd_key = format!("Software\\Classes\\{}\\shell\\open\\command", PROG_ID);
        let registered_user = get_sz_in(
            HKEY_CURRENT_USER,
            "Software\\RegisteredApplications",
            Some("RustPDF"),
        )
        .is_some()
            && get_sz_in(HKEY_CURRENT_USER, &prog_cmd_key, None).is_some();
        let registered_machine = get_sz_in(
            HKEY_LOCAL_MACHINE,
            "Software\\RegisteredApplications",
            Some("RustPDF"),
        )
        .is_some()
            && get_sz_in(HKEY_LOCAL_MACHINE, &prog_cmd_key, None).is_some();
        let registered = registered_user || registered_machine;

        let user_choice = get_sz_in(
            HKEY_CURRENT_USER,
            "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\FileExts\\.pdf\\UserChoice",
            Some("ProgId"),
        );
        let classes_user = get_sz_in(HKEY_CURRENT_USER, "Software\\Classes\\.pdf", None);
        let classes_machine = get_sz_in(HKEY_LOCAL_MACHINE, "Software\\Classes\\.pdf", None);
        let current_prog_id = user_choice
            .filter(|s| !s.trim().is_empty())
            .or_else(|| classes_user.filter(|s| !s.trim().is_empty()))
            .or_else(|| classes_machine.filter(|s| !s.trim().is_empty()))
            .unwrap_or_default();
        let is_default = current_prog_id.eq_ignore_ascii_case(PROG_ID);

        DefaultPdfAppStatus {
            is_default,
            registered,
            current_prog_id,
            opened_system_settings: false,
        }
    }

    pub fn set_default_pdf_app(open_settings_if_needed: bool) -> Result<DefaultPdfAppStatus, String> {
        let exe = std::env::current_exe()
            .map_err(|e| format!("Failed to locate executable: {}", e))?;
        let exe_str = exe.to_string_lossy().to_string();
        let exe_name = exe
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "rustpdf.exe".to_string());
        let icon_str = find_doc_icon().to_string_lossy().to_string();
        let icon_spec = format!("\"{}\",0", icon_str);
        let md_icon_str = find_md_icon().to_string_lossy().to_string();
        let md_icon_spec = format!("\"{}\",0", md_icon_str);
        let app_icon_spec = format!("\"{}\",0", exe_str);
        let open_cmd = format!("\"{}\" \"%1\"", exe_str);

        let prog_cmd_key = format!("Software\\Classes\\{}\\shell\\open\\command", PROG_ID);
        let hklm_matches = get_sz_in(
            HKEY_LOCAL_MACHINE,
            "Software\\RegisteredApplications",
            Some("RustPDF"),
        )
        .is_some()
            && get_sz_in(HKEY_LOCAL_MACHINE, &prog_cmd_key, None)
                .map(|cmd| cmd.eq_ignore_ascii_case(&open_cmd))
                .unwrap_or(false);

        if !hklm_matches {
            // 1. ProgID (elevation-free per-user HKCU fallback for portable/dev/custom paths)
            let prog_root = format!("Software\\Classes\\{}", PROG_ID);
            set_sz(&prog_root, None, "PDF Document (RustPDF)")?;
            set_sz(&prog_root, Some("FriendlyTypeName"), "PDF Document (RustPDF)")?;
            set_sz(&format!("{}\\DefaultIcon", prog_root), None, &icon_spec)?;
            set_sz(&format!("{}\\shell", prog_root), None, "open")?;
            set_sz(
                &format!("{}\\shell\\open", prog_root),
                None,
                "Open with RustPDF",
            )?;
            set_sz(
                &format!("{}\\shell\\open", prog_root),
                Some("FriendlyAppName"),
                "RustPDF",
            )?;
            set_sz(
                &format!("{}\\shell\\open\\command", prog_root),
                None,
                &open_cmd,
            )?;

            // 1b. Markdown ProgID with separate blue Markdown icon
            let md_prog_root = format!("Software\\Classes\\{}", MD_PROG_ID);
            set_sz(&md_prog_root, None, "Markdown Document (RustPDF)")?;
            set_sz(
                &md_prog_root,
                Some("FriendlyTypeName"),
                "Markdown Document (RustPDF)",
            )?;
            set_sz(
                &format!("{}\\DefaultIcon", md_prog_root),
                None,
                &md_icon_spec,
            )?;
            set_sz(&format!("{}\\shell", md_prog_root), None, "open")?;
            set_sz(
                &format!("{}\\shell\\open", md_prog_root),
                None,
                "Open with RustPDF",
            )?;
            set_sz(
                &format!("{}\\shell\\open", md_prog_root),
                Some("FriendlyAppName"),
                "RustPDF",
            )?;
            set_sz(
                &format!("{}\\shell\\open\\command", md_prog_root),
                None,
                &open_cmd,
            )?;

            // 2. Applications\<exe_name> (use main app icon so non-PDF formats do not inherit PDF doc icon)
            let app_root = format!("Software\\Classes\\Applications\\{}", exe_name);
            set_sz(&app_root, Some("FriendlyAppName"), "RustPDF")?;
            set_sz(&format!("{}\\DefaultIcon", app_root), None, &app_icon_spec)?;
            set_sz(&format!("{}\\SupportedTypes", app_root), Some(".pdf"), "")?;
            set_sz(&format!("{}\\SupportedTypes", app_root), Some(".md"), "")?;
            set_sz(
                &format!("{}\\SupportedTypes", app_root),
                Some(".markdown"),
                "",
            )?;
            set_sz(
                &format!("{}\\shell\\open\\command", app_root),
                None,
                &open_cmd,
            )?;

            // 3. .pdf & .md/.markdown OpenWithProgids
            set_sz("Software\\Classes\\.pdf", None, PROG_ID)?;
            set_sz(
                "Software\\Classes\\.pdf",
                Some("Content Type"),
                "application/pdf",
            )?;
            set_sz("Software\\Classes\\.pdf", Some("PerceivedType"), "document")?;
            set_sz(
                "Software\\Classes\\.pdf\\OpenWithProgids",
                Some(PROG_ID),
                "",
            )?;
            set_sz(
                "Software\\Classes\\.md\\OpenWithProgids",
                Some(MD_PROG_ID),
                "",
            )?;
            set_sz(
                "Software\\Classes\\.markdown\\OpenWithProgids",
                Some(MD_PROG_ID),
                "",
            )?;

            // 4. Windows 10/11 Capabilities & RegisteredApplications
            set_sz(
                "Software\\RustPDF\\Capabilities",
                Some("ApplicationName"),
                "RustPDF",
            )?;
            set_sz(
                "Software\\RustPDF\\Capabilities",
                Some("ApplicationDescription"),
                "RustPDF — Native PDF & Markdown Viewer, Editor & CAD Markup Suite",
            )?;
            set_sz(
                "Software\\RustPDF\\Capabilities",
                Some("ApplicationIcon"),
                &app_icon_spec,
            )?;
            set_sz(
                "Software\\RustPDF\\Capabilities\\FileAssociations",
                Some(".pdf"),
                PROG_ID,
            )?;
            set_sz(
                "Software\\RustPDF\\Capabilities\\FileAssociations",
                Some(".md"),
                MD_PROG_ID,
            )?;
            set_sz(
                "Software\\RustPDF\\Capabilities\\FileAssociations",
                Some(".markdown"),
                MD_PROG_ID,
            )?;
            set_sz(
                "Software\\RegisteredApplications",
                Some("RustPDF"),
                "Software\\RustPDF\\Capabilities",
            )?;
        }

        unsafe {
            SHChangeNotify(
                SHCNE_ASSOCCHANGED,
                SHCNF_IDLIST,
                std::ptr::null(),
                std::ptr::null(),
            );
        }

        let mut status = get_default_pdf_status();
        if !status.is_default && open_settings_if_needed {
            let op = wide("open");
            let settings_uri = if hklm_matches {
                "ms-settings:defaultapps?registeredAppMachine=RustPDF"
            } else {
                "ms-settings:defaultapps?registeredAppUser=RustPDF"
            };
            let uri = wide(settings_uri);
            let ret = unsafe {
                ShellExecuteW(
                    0,
                    op.as_ptr(),
                    uri.as_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    SW_SHOWNORMAL,
                )
            };
            if ret > 32 {
                status.opened_system_settings = true;
            }
        }
        Ok(status)
    }
}

#[cfg(not(windows))]
mod shell_reg {
    use super::*;
    pub fn get_status() -> ShellPreviewStatus {
        ShellPreviewStatus {
            registered: false,
            dll_path: String::new(),
            dll_exists: false,
        }
    }
    pub fn set_registered(_enable: bool) -> Result<ShellPreviewStatus, String> {
        Err("Windows Explorer Shell Preview is only supported on Windows".into())
    }
    pub fn get_default_pdf_status() -> DefaultPdfAppStatus {
        DefaultPdfAppStatus {
            is_default: false,
            registered: false,
            current_prog_id: String::new(),
            opened_system_settings: false,
        }
    }
    pub fn set_default_pdf_app(
        _open_settings_if_needed: bool,
    ) -> Result<DefaultPdfAppStatus, String> {
        Err("Default PDF association is only supported on Windows".into())
    }
}

#[tauri::command]
pub async fn get_shell_preview_status(
    state: State<'_, AppState>,
) -> Result<ShellPreviewStatus, String> {
    run_blocking(&state, |_| Ok(shell_reg::get_status())).await
}

#[tauri::command]
pub async fn set_shell_preview_registered(
    state: State<'_, AppState>,
    enable: bool,
) -> Result<ShellPreviewStatus, String> {
    run_blocking(&state, move |_| shell_reg::set_registered(enable)).await
}

#[tauri::command]
pub async fn get_default_pdf_status(
    state: State<'_, AppState>,
) -> Result<DefaultPdfAppStatus, String> {
    run_blocking(&state, |_| Ok(shell_reg::get_default_pdf_status())).await
}

#[tauri::command]
pub async fn set_default_pdf_app(
    state: State<'_, AppState>,
    open_settings_if_needed: Option<bool>,
) -> Result<DefaultPdfAppStatus, String> {
    let open_ui = open_settings_if_needed.unwrap_or(true);
    run_blocking(&state, move |_| shell_reg::set_default_pdf_app(open_ui)).await
}

// =============================================================================
// Native Markdown Commands & WebView2 PDF Export
// =============================================================================

#[tauri::command]
pub async fn open_markdown(state: State<'_, AppState>, path: String) -> Result<MdDocInfo, String> {
    let md_mgr = Arc::clone(&state.md_manager);
    tauri::async_runtime::spawn_blocking(move || {
        let info = md_mgr.open_markdown(&path)?;
        if let Some(ref fp) = info.file_path {
            record_recent_file(fp);
        }
        Ok(info)
    })
    .await
    .map_err(|e| format!("Task join error: {e}"))?
}

#[tauri::command]
pub fn create_blank_markdown(state: State<'_, AppState>) -> MdDocInfo {
    state.md_manager.create_blank_markdown()
}

#[tauri::command]
pub fn update_markdown_content(
    state: State<'_, AppState>,
    doc_id: String,
    content: String,
    dirty: bool,
) -> Result<(), String> {
    state.md_manager.update_content(&doc_id, content, dirty)
}

#[tauri::command]
pub async fn save_markdown(
    state: State<'_, AppState>,
    doc_id: String,
    content: String,
    target_path: Option<String>,
) -> Result<MdDocInfo, String> {
    let md_mgr = Arc::clone(&state.md_manager);
    tauri::async_runtime::spawn_blocking(move || {
        let info = md_mgr.save_markdown(&doc_id, content, target_path.as_deref())?;
        if let Some(ref fp) = info.file_path {
            record_recent_file(fp);
        }
        Ok(info)
    })
    .await
    .map_err(|e| format!("Task join error: {e}"))?
}

#[tauri::command]
pub async fn check_markdown_disk_changed(
    state: State<'_, AppState>,
    doc_id: String,
) -> Result<MdDiskChangeInfo, String> {
    let md_mgr = Arc::clone(&state.md_manager);
    tauri::async_runtime::spawn_blocking(move || md_mgr.check_disk_changed(&doc_id))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

#[tauri::command]
pub async fn reload_markdown(
    state: State<'_, AppState>,
    doc_id: String,
) -> Result<MdDocInfo, String> {
    let md_mgr = Arc::clone(&state.md_manager);
    tauri::async_runtime::spawn_blocking(move || md_mgr.reload_markdown(&doc_id))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

#[tauri::command]
pub fn close_markdown(state: State<'_, AppState>, doc_id: String) {
    state.md_manager.close_markdown(&doc_id);
}

#[tauri::command]
pub async fn resolve_relative_doc_path(
    state: State<'_, AppState>,
    doc_id: String,
    rel_path: String,
) -> Result<String, String> {
    let md_mgr = Arc::clone(&state.md_manager);
    tauri::async_runtime::spawn_blocking(move || md_mgr.resolve_relative_path(&doc_id, &rel_path))
        .await
        .map_err(|e| format!("Task join error: {e}"))?
}

#[tauri::command]
pub fn open_external_url(url: String) -> Result<(), String> {
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    if !(lower.starts_with("https://")
        || lower.starts_with("http://")
        || lower.starts_with("mailto:"))
    {
        return Err("Only http://, https://, and mailto: URLs are allowed".to_string());
    }
    #[cfg(windows)]
    {
        #[link(name = "shell32")]
        extern "system" {
            fn ShellExecuteW(
                hwnd: isize,
                lp_operation: *const u16,
                lp_file: *const u16,
                lp_parameters: *const u16,
                lp_directory: *const u16,
                n_show_cmd: i32,
            ) -> isize;
        }
        let op: Vec<u16> = "open\0".encode_utf16().collect();
        let target: Vec<u16> = trimmed.encode_utf16().chain(std::iter::once(0)).collect();
        let ret = unsafe {
            ShellExecuteW(
                0,
                op.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            )
        };
        if ret <= 32 {
            return Err(format!("Failed to launch URL (code {ret})"));
        }
        return Ok(());
    }
    #[cfg(not(windows))]
    {
        Err("External URL opening is only implemented on Windows".to_string())
    }
}

#[tauri::command]
pub async fn export_markdown_to_html(html: String, output_path: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        pdf_core::atomic_write_file(&output_path, html.as_bytes())
            .map_err(|e| format!("Failed to write HTML file: {e}"))?;
        Ok(output_path)
    })
    .await
    .map_err(|e| format!("Task join error: {e}"))?
}

#[tauri::command]
pub async fn export_markdown_to_pdf(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    html: String,
    config: MdPdfExportConfig,
    output_path: String,
) -> Result<String, String> {
    let md_mgr = Arc::clone(&state.md_manager);
    let lock = Arc::clone(&state.md_export_lock);
    let pdf_bytes = md_export::render_html_to_pdf_bytes(&app, &md_mgr, &lock, html, config).await?;
    let saved = tauri::async_runtime::spawn_blocking(move || {
        pdf_core::atomic_write_file(&output_path, &pdf_bytes)
            .map_err(|e| format!("Failed to save exported PDF: {e}"))?;
        record_recent_file(&output_path);
        Ok::<String, String>(output_path)
    })
    .await
    .map_err(|e| format!("Task join error: {e}"))??;
    Ok(saved)
}

#[tauri::command]
pub async fn convert_markdown_to_pdf_tab(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    html: String,
    config: MdPdfExportConfig,
    suggested_name: String,
) -> Result<DocInfo, String> {
    let md_mgr = Arc::clone(&state.md_manager);
    let lock = Arc::clone(&state.md_export_lock);
    let pdf_bytes = md_export::render_html_to_pdf_bytes(&app, &md_mgr, &lock, html, config).await?;
    run_blocking(&state, move |mgr| {
        mgr.open_detached_bytes(pdf_bytes, suggested_name, None, true, None)
            .map_err(err_str)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_l4_d_point22_detach_spawn_failure_cleans_password_manifest_and_read_deletes() {
        let pid = std::process::id();
        let tmp_dir = std::env::temp_dir().join(format!("rustpdf_l4_d_p22_{pid}"));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();

        // (a) Spawn failure MUST delete BOTH the password-bearing JSON manifest and the temp PDF!
        let snapshot = pdf_core::DetachedSessionSnapshot {
            file_path: Some(r"C:\secret\payroll.pdf".to_string()),
            file_name: "payroll.pdf".to_string(),
            dirty: false,
            bytes: b"%PDF-1.7\n%dummy\n".to_vec(),
            password: Some("SuperSecretDetachPw!".to_string()),
        };
        let bad_exe = tmp_dir.join("definitely-missing-rustpdf-binary.exe");
        let res = spawn_detached_window_in_dir(&bad_exe, &tmp_dir, snapshot, None, None);
        assert!(res.is_err(), "spawn with nonexistent exe must fail");

        let leftovers: Vec<String> = std::fs::read_dir(&tmp_dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert!(
            leftovers.is_empty(),
            "Point 22: spawn failure leaked temp files (including plaintext password manifest): {leftovers:?}"
        );

        // (b) Receiver reading the detached manifest deletes BOTH manifest and temp PDF immediately
        let mgr = DocumentManager::new();
        let blank_info = mgr.create_blank_pdf(595.0, 842.0).unwrap();
        mgr.set_doc_password(&blank_info.doc_id, Some("RecvSecretPw".to_string()))
            .unwrap();
        let enc_snap = mgr.export_session_snapshot(&blank_info.doc_id).unwrap();

        let temp_pdf = tmp_dir.join("recv.pdf");
        let manifest_path = tmp_dir.join("recv.json");
        std::fs::write(&temp_pdf, &enc_snap.bytes).unwrap();
        let manifest = DetachedManifest {
            temp_pdf: temp_pdf.to_string_lossy().to_string(),
            file_name: "recv.pdf".to_string(),
            original_path: None,
            dirty: false,
            password: enc_snap.password.clone(),
        };
        std::fs::write(&manifest_path, serde_json::to_string(&manifest).unwrap()).unwrap();

        let mgr2 = DocumentManager::new();
        let opened = consume_detached_manifest_file(&mgr2, manifest_path.to_str().unwrap())
            .expect("consume_detached_manifest_file must open protected PDF");
        assert_eq!(
            mgr2.get_doc_password(&opened.doc_id).as_deref(),
            Some("RecvSecretPw")
        );
        let leftovers_after_recv: Vec<String> = std::fs::read_dir(&tmp_dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert!(
            leftovers_after_recv.is_empty(),
            "Point 22: receiver did not immediately delete manifest/temp PDF: {leftovers_after_recv:?}"
        );

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn test_l5_a11_manifest_partial_write_cleanup_and_stale_detach_transfer_sweep() {
        let pid = std::process::id();
        let tmp_dir = std::env::temp_dir().join(format!("rustpdf_l5_a11_{pid}"));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();

        // (1) Partial manifest write failure MUST delete BOTH manifest_path and temp_pdf!
        let snapshot = pdf_core::DetachedSessionSnapshot {
            file_path: Some(r"C:\secret\hr.pdf".to_string()),
            file_name: "hr.pdf".to_string(),
            dirty: true,
            bytes: b"%PDF-1.7\n%dummy\n".to_vec(),
            password: Some("PlaintextPwMustNotLeak!".to_string()),
        };
        let exe = tmp_dir.join("dummy.exe");
        let err = spawn_detached_window_in_dir_with_writer(
            &exe,
            &tmp_dir,
            snapshot,
            None,
            None,
            |manifest_p, data| {
                // Simulate partial write leaving plaintext password on disk before failing!
                std::fs::write(manifest_p, &data[..data.len().min(64)])?;
                Err(std::io::Error::other("simulated disk full mid-write"))
            },
        );
        assert!(err.is_err());
        let leftovers: Vec<String> = std::fs::read_dir(&tmp_dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert!(
            leftovers.is_empty(),
            "A11: failed manifest write leaked partial password manifest or temp PDF: {leftovers:?}"
        );

        // (2) Startup cleanup sweeps stale (> 24 h) rustpdf-detach-* and rustpdf-transfer-*
        // regular files, keeps fresh ones & unrelated files & directories, and skips junctions!
        let old_detach_json = tmp_dir.join("rustpdf-detach-old-1.json");
        let old_detach_pdf = tmp_dir.join("rustpdf-detach-old-1.pdf");
        let old_transfer_pdf = tmp_dir.join("rustpdf-transfer-old-2.pdf");
        let fresh_detach = tmp_dir.join("rustpdf-detach-fresh.json");
        let unrelated = tmp_dir.join("other-user-file.pdf");
        let sub_dir = tmp_dir.join("rustpdf-detach-subdir");
        std::fs::write(&old_detach_json, b"{}").unwrap();
        std::fs::write(&old_detach_pdf, b"%PDF").unwrap();
        std::fs::write(&old_transfer_pdf, b"%PDF").unwrap();
        std::fs::write(&fresh_detach, b"{}").unwrap();
        std::fs::write(&unrelated, b"keep").unwrap();
        std::fs::create_dir_all(&sub_dir).unwrap();

        // Simulate `now` = 25 hours in the future for old files, and keep `fresh_detach` within 5 minutes (< 10m)
        let now_plus_25h = SystemTime::now() + std::time::Duration::from_secs(25 * 3600);
        // Set mtime of fresh_detach so its age relative to now_plus_25h is only 5 minutes
        let fresh_f = std::fs::File::options().write(true).open(&fresh_detach).unwrap();
        fresh_f
            .set_modified(now_plus_25h - std::time::Duration::from_secs(5 * 60))
            .unwrap();
        drop(fresh_f);

        cleanup_stale_detach_transfer_files(&tmp_dir, now_plus_25h);
        assert!(!old_detach_json.exists(), "old detach json must be cleaned");
        assert!(!old_detach_pdf.exists(), "old detach pdf must be cleaned");
        assert!(!old_transfer_pdf.exists(), "old transfer pdf must be cleaned");
        assert!(fresh_detach.exists(), "fresh detach json (<10m) must be kept");
        assert!(unrelated.exists(), "unrelated file must never be touched");
        assert!(sub_dir.exists(), "directory named rustpdf-detach-* must not be removed");

        // Junction directory must never be followed
        #[cfg(windows)]
        {
            let junc_target = tmp_dir.join("junc_target");
            let junc_link = tmp_dir.join("junc_link");
            std::fs::create_dir_all(&junc_target).unwrap();
            let victim = junc_target.join("rustpdf-detach-victim.json");
            std::fs::write(&victim, b"{}").unwrap();
            let out = std::process::Command::new("cmd")
                .args([
                    "/c",
                    "mklink",
                    "/J",
                    &junc_link.to_string_lossy(),
                    &junc_target.to_string_lossy(),
                ])
                .output()
                .unwrap();
            assert!(out.status.success());
            cleanup_stale_detach_transfer_files(&junc_link, now_plus_25h);
            assert!(victim.exists(), "A11: junction target must never be touched");
            let _ = std::fs::remove_dir(&junc_link);
        }

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn test_l6_minor6_cleanup_10m_and_skip_live_creator_pid() {
        let my_pid = std::process::id();
        let tmp_dir = std::env::temp_dir().join(format!("rustpdf_l6_m6_{my_pid}"));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();

        // Spawn a real short-lived child process so we test BOTH live-PID preservation and
        // post-exit cleanup cleanly!
        #[cfg(windows)]
        let mut child = {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            std::process::Command::new("cmd")
                .args(["/d", "/q"])
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap()
        };
        #[cfg(windows)]
        let child_pid = child.id();

        let stale_dead_detach = tmp_dir.join("rustpdf-detach-99999999-aaa-1.json");
        let stale_dead_transfer = tmp_dir.join("rustpdf-transfer-99999999-bbb-2.pdf");
        let stale_self_live = tmp_dir.join(format!("rustpdf-detach-{my_pid}-ccc-3.json"));
        #[cfg(windows)]
        let stale_child_live = tmp_dir.join(format!("rustpdf-transfer-{child_pid}-ddd-4.pdf"));
        let fresh_dead_detach = tmp_dir.join("rustpdf-detach-99999999-eee-5.json");

        std::fs::write(&stale_dead_detach, b"{\"password\":\"s\"}").unwrap();
        std::fs::write(&stale_dead_transfer, b"%PDF").unwrap();
        std::fs::write(&stale_self_live, b"{\"password\":\"live\"}").unwrap();
        #[cfg(windows)]
        std::fs::write(&stale_child_live, b"%PDF").unwrap();
        std::fs::write(&fresh_dead_detach, b"{\"password\":\"fresh\"}").unwrap();

        // Simulate `now` = 11 minutes in the future so stale files are 11 min old (> 10 min),
        // while `fresh_dead_detach` is 5 min old (< 10 min).
        let now_plus_11m = SystemTime::now() + std::time::Duration::from_secs(11 * 60);
        let fresh_f = std::fs::File::options()
            .write(true)
            .open(&fresh_dead_detach)
            .unwrap();
        fresh_f
            .set_modified(now_plus_11m - std::time::Duration::from_secs(5 * 60))
            .unwrap();
        drop(fresh_f);

        cleanup_stale_detach_transfer_files(&tmp_dir, now_plus_11m);

        assert!(
            !stale_dead_detach.exists(),
            "L6 Minor 6: >10m detach json from dead PID must be deleted"
        );
        assert!(
            !stale_dead_transfer.exists(),
            "L6 Minor 6: >10m transfer pdf from dead PID must be deleted"
        );
        assert!(
            stale_self_live.exists(),
            "L6 Minor 6: >10m file whose creator PID (self) is still running must be kept"
        );
        #[cfg(windows)]
        assert!(
            stale_child_live.exists(),
            "L6 Minor 6: >10m file whose creator child PID is still running must be kept"
        );
        assert!(
            fresh_dead_detach.exists(),
            "L6 Minor 6: <10m file must be kept even if PID is dead"
        );

        #[cfg(windows)]
        {
            let _ = child.kill();
            let _ = child.wait();
            cleanup_stale_detach_transfer_files(&tmp_dir, now_plus_11m);
            assert!(
                !stale_child_live.exists(),
                "L6 Minor 6: once creator child PID exits, >10m transfer file must be deleted"
            );
        }

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
