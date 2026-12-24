use std::path::Path;
use std::sync::{Arc, Mutex};
use tauri::{Emitter, Manager};

pub const SINGLE_INSTANCE_MUTEX: &str = "Local\\RustPDF_SingleInstance_Mutex_v1";
pub const SINGLE_INSTANCE_PIPE: &str = "\\\\.\\pipe\\RustPDF_SingleInstance_v1";

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CliLaunchArgs {
    pub new_window: bool,
    pub window_pos: Option<(i32, i32)>,
    pub files: Vec<String>,
    pub detach_manifest: Option<String>,
    pub resume_file: Option<String>,
}

pub struct ForwardState {
    pub app_handle: Option<tauri::AppHandle>,
    pub frontend_ready: bool,
    pub pending_files: Arc<Mutex<Vec<String>>>,
}

impl ForwardState {
    pub fn new(pending_files: Arc<Mutex<Vec<String>>>) -> Self {
        Self {
            app_handle: None,
            frontend_ready: false,
            pending_files,
        }
    }
}

pub struct InstanceMutexGuard {
    #[cfg(windows)]
    handle: isize,
}

#[cfg(windows)]
unsafe impl Send for InstanceMutexGuard {}
#[cfg(windows)]
unsafe impl Sync for InstanceMutexGuard {}

#[cfg(windows)]
impl Drop for InstanceMutexGuard {
    fn drop(&mut self) {
        if self.handle != 0 && self.handle != win32::INVALID_HANDLE_VALUE {
            unsafe {
                win32::CloseHandle(self.handle);
            }
        }
    }
}

pub enum SingleInstanceOutcome {
    Primary(Option<InstanceMutexGuard>),
    Forwarded,
}

fn parse_window_pos(raw: &str) -> Option<(i32, i32)> {
    let (xs, ys) = raw.split_once(',')?;
    let x = xs.trim().parse::<i32>().ok()?;
    let y = ys.trim().parse::<i32>().ok()?;
    Some((x, y))
}

fn is_supported_file(path: &str) -> bool {
    let p = Path::new(path);
    p.is_file()
        && p.extension()
            .and_then(|e| e.to_str())
            .map(|e| {
                e.eq_ignore_ascii_case("pdf")
                    || e.eq_ignore_ascii_case("md")
                    || e.eq_ignore_ascii_case("markdown")
            })
            .unwrap_or(false)
}

pub fn parse_cli_args(args: &[String]) -> CliLaunchArgs {
    let mut parsed = CliLaunchArgs::default();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--new-window" {
            parsed.new_window = true;
        } else if arg == "--window-pos" {
            if let Some(val) = args.get(i + 1) {
                parsed.window_pos = parse_window_pos(val);
                i += 1;
            }
        } else if let Some(val) = arg.strip_prefix("--window-pos=") {
            parsed.window_pos = parse_window_pos(val);
        } else if arg == "--detach-manifest" {
            if let Some(val) = args.get(i + 1) {
                if !val.is_empty() {
                    parsed.detach_manifest = Some(val.clone());
                }
                i += 1;
            }
        } else if let Some(val) = arg.strip_prefix("--detach-manifest=") {
            if !val.is_empty() {
                parsed.detach_manifest = Some(val.to_string());
            }
        } else if arg == "--resume" {
            if let Some(val) = args.get(i + 1) {
                if !val.is_empty() {
                    parsed.resume_file = Some(val.clone());
                }
                i += 1;
            }
        } else if let Some(val) = arg.strip_prefix("--resume=") {
            if !val.is_empty() {
                parsed.resume_file = Some(val.to_string());
            }
        } else if !arg.starts_with("--") && is_supported_file(arg) {
            parsed.files.push(arg.clone());
        }
        i += 1;
    }
    parsed
}

fn focus_main_window(win: &tauri::WebviewWindow) {
    let was_minimized = win.is_minimized().unwrap_or(false);
    let _ = win.unminimize();
    let _ = win.show();
    let _ = win.set_focus();

    #[cfg(windows)]
    {
        if let Ok(hwnd) = win.hwnd() {
            let raw = hwnd.0 as *mut std::ffi::c_void;
            unsafe {
                if was_minimized {
                    win32::ShowWindow(raw, win32::SW_RESTORE);
                }
                win32::SetForegroundWindow(raw);
            }
        }
    }
}

fn handle_incoming_files(forward_state: &Arc<Mutex<ForwardState>>, files: Vec<String>) {
    let (app_handle, emit_now) = {
        let fs = forward_state.lock().unwrap();
        if fs.frontend_ready && fs.app_handle.is_some() {
            (fs.app_handle.clone(), true)
        } else {
            if !files.is_empty() {
                let mut pending = fs.pending_files.lock().unwrap();
                pending.extend(files.iter().cloned());
            }
            (fs.app_handle.clone(), false)
        }
    };

    if let Some(app) = app_handle {
        if let Some(win) = app.get_webview_window("main") {
            if emit_now && !files.is_empty() {
                let _ = win.emit("open-external-files", files);
            }
            focus_main_window(&win);
        }
    }
}

#[cfg(windows)]
pub fn acquire_or_forward(
    cli: &CliLaunchArgs,
    forward_state: Arc<Mutex<ForwardState>>,
) -> SingleInstanceOutcome {
    if cli.new_window {
        return SingleInstanceOutcome::Primary(None);
    }

    let mutex_name = win32::wide(SINGLE_INSTANCE_MUTEX);
    let handle = unsafe { win32::CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr()) };
    let last_err = unsafe { win32::GetLastError() };

    if handle != 0 && handle != win32::INVALID_HANDLE_VALUE && last_err == win32::ERROR_ALREADY_EXISTS
    {
        unsafe {
            win32::CloseHandle(handle);
        }
        if win32::send_files_to_pipe(SINGLE_INSTANCE_PIPE, &cli.files, 25, 100) {
            return SingleInstanceOutcome::Forwarded;
        }
        // Primary unreachable after 2.5s — fall back to launching normally.
        return SingleInstanceOutcome::Primary(None);
    }

    if handle != 0 && handle != win32::INVALID_HANDLE_VALUE {
        win32::start_pipe_server(SINGLE_INSTANCE_PIPE.to_string(), forward_state);
        return SingleInstanceOutcome::Primary(Some(InstanceMutexGuard { handle }));
    }

    SingleInstanceOutcome::Primary(None)
}

/// Attempts to claim the primary-window mutex and named pipe without forwarding or exiting if
/// another primary window already holds them. Used by `--resume` processes after their predecessor exits.
#[cfg(windows)]
pub fn acquire_primary_no_forward(
    forward_state: Arc<Mutex<ForwardState>>,
) -> Option<InstanceMutexGuard> {
    let guard = try_hold_mutex(SINGLE_INSTANCE_MUTEX)?;
    win32::start_pipe_server(SINGLE_INSTANCE_PIPE.to_string(), forward_state);
    Some(guard)
}

#[cfg(not(windows))]
pub fn acquire_primary_no_forward(
    _forward_state: Arc<Mutex<ForwardState>>,
) -> Option<InstanceMutexGuard> {
    None
}

/// Acquires a named Windows mutex if no process currently holds it.
#[cfg(windows)]
pub fn try_hold_mutex(name: &str) -> Option<InstanceMutexGuard> {
    let mutex_name = win32::wide(name);
    let handle = unsafe { win32::CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr()) };
    let last_err = unsafe { win32::GetLastError() };
    if handle == 0 || handle == win32::INVALID_HANDLE_VALUE {
        return None;
    }
    if last_err == win32::ERROR_ALREADY_EXISTS {
        unsafe {
            win32::CloseHandle(handle);
        }
        return None;
    }
    Some(InstanceMutexGuard { handle })
}

#[cfg(not(windows))]
pub fn try_hold_mutex(_name: &str) -> Option<InstanceMutexGuard> {
    Some(InstanceMutexGuard {})
}

/// Holds a named Windows mutex handle even when other processes already hold it.
/// The kernel object remains alive until every holder drops its handle or exits.
#[cfg(windows)]
pub fn hold_shared_mutex(name: &str) -> Option<InstanceMutexGuard> {
    let mutex_name = win32::wide(name);
    let handle = unsafe { win32::CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr()) };
    if handle == 0 || handle == win32::INVALID_HANDLE_VALUE {
        return None;
    }
    Some(InstanceMutexGuard { handle })
}

#[cfg(not(windows))]
pub fn hold_shared_mutex(_name: &str) -> Option<InstanceMutexGuard> {
    Some(InstanceMutexGuard {})
}

/// Exclusive lock guard backed by a named Windows mutex (`WaitForSingleObject` / `ReleaseMutex`).
pub struct NamedMutexLock {
    #[cfg(windows)]
    handle: isize,
    #[cfg(not(windows))]
    _guard: std::sync::MutexGuard<'static, ()>,
}

#[cfg(windows)]
unsafe impl Send for NamedMutexLock {}

#[cfg(windows)]
impl Drop for NamedMutexLock {
    fn drop(&mut self) {
        if self.handle != 0 && self.handle != win32::INVALID_HANDLE_VALUE {
            unsafe {
                win32::ReleaseMutex(self.handle);
                win32::CloseHandle(self.handle);
            }
        }
    }
}

/// Acquires exclusive ownership of a named Windows mutex, waiting up to `timeout_ms`.
#[cfg(windows)]
pub fn lock_named_mutex(name: &str, timeout_ms: u32) -> Option<NamedMutexLock> {
    let mutex_name = win32::wide(name);
    let handle = unsafe { win32::CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr()) };
    if handle == 0 || handle == win32::INVALID_HANDLE_VALUE {
        return None;
    }
    let wait = unsafe { win32::WaitForSingleObject(handle, timeout_ms) };
    if wait == win32::WAIT_OBJECT_0 || wait == win32::WAIT_ABANDONED {
        Some(NamedMutexLock { handle })
    } else {
        unsafe {
            win32::CloseHandle(handle);
        }
        None
    }
}

#[cfg(not(windows))]
pub fn lock_named_mutex(_name: &str, _timeout_ms: u32) -> Option<NamedMutexLock> {
    static FALLBACK: std::sync::OnceLock<Mutex<()>> = std::sync::OnceLock::new();
    let guard = FALLBACK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    Some(NamedMutexLock { _guard: guard })
}

/// Returns true if a named mutex is currently held by any process (does not create it).
#[cfg(windows)]
pub fn is_mutex_held(name: &str) -> bool {
    let mutex_name = win32::wide(name);
    let handle = unsafe { win32::OpenMutexW(win32::SYNCHRONIZE, 0, mutex_name.as_ptr()) };
    if handle != 0 && handle != win32::INVALID_HANDLE_VALUE {
        unsafe {
            win32::CloseHandle(handle);
        }
        true
    } else {
        false
    }
}

#[cfg(not(windows))]
pub fn is_mutex_held(_name: &str) -> bool {
    false
}

pub fn is_primary_running() -> bool {
    is_mutex_held(SINGLE_INSTANCE_MUTEX)
}

#[cfg(not(windows))]
pub fn acquire_or_forward(
    _cli: &CliLaunchArgs,
    _forward_state: Arc<Mutex<ForwardState>>,
) -> SingleInstanceOutcome {
    SingleInstanceOutcome::Primary(None)
}

#[cfg(windows)]
pub(crate) mod win32 {
    use super::{handle_incoming_files, ForwardState};
    use std::ffi::c_void;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    pub const INVALID_HANDLE_VALUE: isize = -1;
    pub const ERROR_ALREADY_EXISTS: u32 = 183;
    pub const ERROR_PIPE_CONNECTED: u32 = 535;
    pub const SW_RESTORE: i32 = 9;
    pub const SYNCHRONIZE: u32 = 0x0010_0000;
    pub const WAIT_OBJECT_0: u32 = 0x0000_0000;
    pub const WAIT_ABANDONED: u32 = 0x0000_0080;

    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const OPEN_EXISTING: u32 = 3;

    const PIPE_ACCESS_DUPLEX: u32 = 0x0000_0003;
    const PIPE_TYPE_BYTE: u32 = 0x0000_0000;
    const PIPE_READMODE_BYTE: u32 = 0x0000_0000;
    const PIPE_WAIT: u32 = 0x0000_0000;
    const PIPE_UNLIMITED_INSTANCES: u32 = 255;

    const MAX_PAYLOAD_BYTES: usize = 4 * 1024 * 1024;

    #[link(name = "kernel32")]
    extern "system" {
        pub fn CreateMutexW(
            lp_mutex_attributes: *const c_void,
            b_initial_owner: i32,
            lp_name: *const u16,
        ) -> isize;
        pub fn OpenMutexW(
            dw_desired_access: u32,
            b_inherit_handle: i32,
            lp_name: *const u16,
        ) -> isize;
        pub fn WaitForSingleObject(h_handle: isize, dw_milliseconds: u32) -> u32;
        pub fn ReleaseMutex(h_mutex: isize) -> i32;
        pub fn GetLastError() -> u32;
        pub fn CreateNamedPipeW(
            lp_name: *const u16,
            dw_open_mode: u32,
            dw_pipe_mode: u32,
            n_max_instances: u32,
            n_out_buffer_size: u32,
            n_in_buffer_size: u32,
            n_default_time_out: u32,
            lp_security_attributes: *const c_void,
        ) -> isize;
        pub fn ConnectNamedPipe(h_named_pipe: isize, lp_overlapped: *mut c_void) -> i32;
        pub fn DisconnectNamedPipe(h_named_pipe: isize) -> i32;
        pub fn CreateFileW(
            lp_file_name: *const u16,
            dw_desired_access: u32,
            dw_share_mode: u32,
            lp_security_attributes: *const c_void,
            dw_creation_disposition: u32,
            dw_flags_and_attributes: u32,
            h_template_file: isize,
        ) -> isize;
        pub fn ReadFile(
            h_file: isize,
            lp_buffer: *mut u8,
            n_number_of_bytes_to_read: u32,
            lp_number_of_bytes_read: *mut u32,
            lp_overlapped: *mut c_void,
        ) -> i32;
        pub fn WriteFile(
            h_file: isize,
            lp_buffer: *const u8,
            n_number_of_bytes_to_write: u32,
            lp_number_of_bytes_written: *mut u32,
            lp_overlapped: *mut c_void,
        ) -> i32;
        pub fn FlushFileBuffers(h_file: isize) -> i32;
        pub fn CloseHandle(h_object: isize) -> i32;
        pub fn WaitNamedPipeW(lp_named_pipe_name: *const u16, n_time_out: u32) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        pub fn ShowWindow(h_wnd: *mut c_void, n_cmd_show: i32) -> i32;
        pub fn SetForegroundWindow(h_wnd: *mut c_void) -> i32;
    }

    pub fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn write_all(handle: isize, data: &[u8]) -> bool {
        let mut offset = 0;
        while offset < data.len() {
            let mut written: u32 = 0;
            let remaining = (data.len() - offset).min(u32::MAX as usize) as u32;
            let ok = unsafe {
                WriteFile(
                    handle,
                    data.as_ptr().add(offset),
                    remaining,
                    &mut written,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 || written == 0 {
                return false;
            }
            offset += written as usize;
        }
        unsafe {
            FlushFileBuffers(handle);
        }
        true
    }

    pub fn read_line(handle: isize, max_bytes: usize) -> Vec<u8> {
        let mut out = Vec::new();
        let mut chunk = [0u8; 4096];
        while out.len() < max_bytes {
            let mut read_n: u32 = 0;
            let to_read = chunk.len().min(max_bytes - out.len()) as u32;
            let ok = unsafe {
                ReadFile(
                    handle,
                    chunk.as_mut_ptr(),
                    to_read,
                    &mut read_n,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 || read_n == 0 {
                break;
            }
            let slice = &chunk[..read_n as usize];
            if let Some(pos) = slice.iter().position(|&b| b == b'\n') {
                out.extend_from_slice(&slice[..pos]);
                break;
            }
            out.extend_from_slice(slice);
        }
        out
    }

    pub fn try_send_once(pipe_name: &str, payload: &[u8]) -> bool {
        let wname = wide(pipe_name);
        let handle = unsafe {
            CreateFileW(
                wname.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                0,
            )
        };
        if handle == INVALID_HANDLE_VALUE || handle == 0 {
            return false;
        }

        let sent = write_all(handle, payload);
        let ack = if sent {
            let line = read_line(handle, 64);
            std::str::from_utf8(&line)
                .map(|s| s.trim() == "OK")
                .unwrap_or(false)
        } else {
            false
        };

        unsafe {
            CloseHandle(handle);
        }
        ack
    }

    pub fn send_files_to_pipe(
        pipe_name: &str,
        files: &[String],
        max_attempts: usize,
        backoff_ms: u64,
    ) -> bool {
        let Ok(mut json) = serde_json::to_string(files) else {
            return false;
        };
        json.push('\n');
        let payload = json.as_bytes();
        let wname = wide(pipe_name);

        for attempt in 0..max_attempts {
            if try_send_once(pipe_name, payload) {
                return true;
            }
            if attempt + 1 < max_attempts {
                let waited = unsafe { WaitNamedPipeW(wname.as_ptr(), backoff_ms as u32) };
                if waited == 0 {
                    std::thread::sleep(Duration::from_millis(backoff_ms));
                }
            }
        }
        false
    }

    pub fn create_pipe_instance(pipe_name: &str) -> isize {
        let wname = wide(pipe_name);
        unsafe {
            CreateNamedPipeW(
                wname.as_ptr(),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                PIPE_UNLIMITED_INSTANCES,
                65536,
                65536,
                0,
                std::ptr::null(),
            )
        }
    }

    pub fn accept_and_read_one(pipe: isize) -> Option<Vec<String>> {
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

        let raw = read_line(pipe, MAX_PAYLOAD_BYTES);
        let _ = write_all(pipe, b"OK\n");
        unsafe {
            DisconnectNamedPipe(pipe);
            CloseHandle(pipe);
        }

        let trimmed = std::str::from_utf8(&raw).ok()?.trim();
        serde_json::from_str::<Vec<String>>(trimmed).ok()
    }

    pub fn start_pipe_server(pipe_name: String, forward_state: Arc<Mutex<ForwardState>>) {
        let _ = std::thread::Builder::new()
            .name("rustpdf-single-instance".to_string())
            .spawn(move || loop {
                let pipe = create_pipe_instance(&pipe_name);
                if pipe == INVALID_HANDLE_VALUE || pipe == 0 {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
                if let Some(files) = accept_and_read_one(pipe) {
                    handle_incoming_files(&forward_state, files);
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn shared_mutex_stays_held_until_all_holders_drop() {
        let name = format!(r"Local\RustPDF_TestShared_{}", uuid::Uuid::new_v4());
        assert!(!is_mutex_held(&name));

        let g1 = hold_shared_mutex(&name).expect("first holder");
        assert!(is_mutex_held(&name));

        let g2 = hold_shared_mutex(&name).expect("second holder");
        assert!(is_mutex_held(&name));

        drop(g1);
        assert!(is_mutex_held(&name), "must stay held while g2 exists");

        drop(g2);
        assert!(!is_mutex_held(&name), "must be released once all holders drop");
    }

    #[cfg(windows)]
    #[test]
    fn named_mutex_lock_serializes_threads() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Arc, Barrier};

        let name = format!(r"Local\RustPDF_TestLock_{}", uuid::Uuid::new_v4());
        let barrier = Arc::new(Barrier::new(2));
        let in_section = Arc::new(AtomicUsize::new(0));
        let max_concurrent = Arc::new(AtomicUsize::new(0));

        let handles: Vec<_> = (0..2)
            .map(|_| {
                let n = name.clone();
                let b = Arc::clone(&barrier);
                let cur = Arc::clone(&in_section);
                let max = Arc::clone(&max_concurrent);
                std::thread::spawn(move || {
                    b.wait();
                    let _lock = lock_named_mutex(&n, 5_000).expect("acquire lock");
                    let prev = cur.fetch_add(1, Ordering::SeqCst) + 1;
                    max.fetch_max(prev, Ordering::SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis(40));
                    cur.fetch_sub(1, Ordering::SeqCst);
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(max_concurrent.load(Ordering::SeqCst), 1);
    }
}
