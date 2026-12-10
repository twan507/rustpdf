#![cfg(windows)]

use pdf_core::pdfium_ffi::{with_pdfium, OwnedDoc, OwnedPage};
use pdf_core::render::render_page_bgra;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicPtr, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, COLORREF, ERROR_FILE_NOT_FOUND,
    ERROR_SUCCESS, E_FAIL, E_INVALIDARG, E_NOINTERFACE, E_NOTIMPL, E_POINTER, HINSTANCE, HMODULE,
    HWND, LPARAM, LRESULT, RECT, S_FALSE, S_OK, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateDIBSection, CreateSolidBrush, DeleteObject, EndPaint, FillRect,
    InvalidateRect, SetStretchBltMode, StretchDIBits, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HALFTONE, HBITMAP, HGDIOBJ, PAINTSTRUCT, RGBQUAD, SRCCOPY,
};
use windows::Win32::System::Com::{
    IClassFactory, IClassFactory_Impl, IStream, STREAM_SEEK_SET,
};
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::Ole::{
    IObjectWithSite, IObjectWithSite_Impl, IOleWindow, IOleWindow_Impl,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, SetFocus, VK_DOWN, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RIGHT, VK_UP,
};
use windows::Win32::UI::Shell::PropertiesSystem::{
    IInitializeWithFile, IInitializeWithFile_Impl, IInitializeWithStream,
    IInitializeWithStream_Impl,
};
use windows::Win32::UI::Shell::{
    IPreviewHandler, IPreviewHandlerFrame, IPreviewHandler_Impl, IThumbnailProvider,
    IThumbnailProvider_Impl, SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_IDLIST, WTSAT_ARGB,
    WTSAT_UNKNOWN, WTS_ALPHATYPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetWindowLongPtrW, LoadCursorW,
    RegisterClassExW, SetWindowLongPtrW, SetWindowPos, ShowWindow, CS_HREDRAW, CS_VREDRAW,
    GWLP_USERDATA, IDC_ARROW, MSG, SWP_NOACTIVATE, SWP_NOZORDER, SW_SHOW, WINDOW_EX_STYLE,
    WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEWHEEL, WM_NCDESTROY, WM_PAINT, WM_SIZE,
    WNDCLASSEXW, WS_CHILD, WS_CLIPSIBLINGS, WS_VISIBLE,
};
use windows_core::{implement, Error, GUID, HRESULT, IUnknown, Interface, PCWSTR, Ref, Result, BOOL};

/// RustPDF Windows Explorer Shell Extension CLSID:
/// `{D94A2701-5255-5354-5044-465052455631}` ("D94A2701-RUST-PDFP-REV1")
pub const CLSID_RUSTPDF_SHELL_PREVIEW: GUID =
    GUID::from_u128(0xD94A2701_5255_5354_5044_465052455631);
pub const CLSID_STR: &str = "{D94A2701-5255-5354-5044-465052455631}";

const PREVHOST_APPID: &str = "{6d2b5079-2f0b-48dd-ab7f-97cec514d30b}";
const THUMBNAIL_PROVIDER_IID: &str = "{E357FCCD-A995-4576-B01F-234630154E96}";
const PREVIEW_HANDLER_IID: &str = "{8895b1c6-b41f-4c1c-a562-0d564250836f}";
const MAX_PDF_BYTES: usize = 64 * 1024 * 1024; // 64 MB cap for Explorer shell preview

static DLL_MODULE: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static DLL_REF_COUNT: AtomicU32 = AtomicU32::new(0);
static PREVIEW_WND_CLASS_REGISTERED: OnceLock<bool> = OnceLock::new();

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn dll_hmodule() -> HMODULE {
    HMODULE(DLL_MODULE.load(Ordering::Acquire))
}

fn dll_hinstance() -> HINSTANCE {
    HINSTANCE(DLL_MODULE.load(Ordering::Acquire))
}

fn get_dll_path() -> Option<PathBuf> {
    let hmod = dll_hmodule();
    let mut buf = vec![0u16; 4096];
    let len = unsafe { GetModuleFileNameW(if hmod.0.is_null() { None } else { Some(hmod) }, &mut buf) };
    if len == 0 || (len as usize) >= buf.len() {
        return None;
    }
    let s = String::from_utf16_lossy(&buf[..len as usize]);
    Some(PathBuf::from(s))
}

/// Ensures `RUSTPDF_PDFIUM_PATH` points to `pdfium.dll` next to `rustpdf_shell_preview.dll`
/// if the environment variable is not already set.
fn ensure_pdfium_env() {
    if std::env::var_os("RUSTPDF_PDFIUM_PATH").is_some() {
        return;
    }
    if let Some(dll_path) = get_dll_path() {
        if let Some(dir) = dll_path.parent() {
            let candidate = dir.join("pdfium.dll");
            if candidate.is_file() {
                std::env::set_var("RUSTPDF_PDFIUM_PATH", &candidate);
            }
        }
    }
}

fn render_pdf_page_fit_bgra(
    bytes: &[u8],
    page_index: usize,
    max_w: u32,
    max_h: u32,
) -> std::result::Result<(u32, u32, Vec<u8>), String> {
    ensure_pdfium_env();
    let mw = max_w.clamp(16, 2048);
    let mh = max_h.clamp(16, 2048);
    with_pdfium(|api| {
        let doc = OwnedDoc::from_bytes(api, bytes.to_vec(), None)?;
        let page = OwnedPage::load(api, doc.doc, page_index)?;
        let (disp_w, disp_h) = page.geometry().display_size();
        drop(page);
        let scale = (mw as f32 / disp_w.max(1.0))
            .min(mh as f32 / disp_h.max(1.0))
            .clamp(0.05, 8.0);
        render_page_bgra(api, &doc, page_index, scale, mw.max(mh))
    })
    .map_err(|e| e.to_string())
}

fn query_pdf_page_count(bytes: &[u8]) -> std::result::Result<usize, String> {
    ensure_pdfium_env();
    with_pdfium(|api| {
        let doc = OwnedDoc::from_bytes(api, bytes.to_vec(), None)?;
        Ok(doc.page_count())
    })
    .map_err(|e| e.to_string())
}

struct PreviewHostState {
    parent_hwnd: isize,
    child_hwnd: isize,
    rect: RECT,
}

impl Default for PreviewHostState {
    fn default() -> Self {
        Self {
            parent_hwnd: 0,
            child_hwnd: 0,
            rect: RECT::default(),
        }
    }
}

struct PreviewWindowState {
    pdf_bytes: Vec<u8>,
    current_page: usize,
    page_count: usize,
    cached_page: Option<usize>,
    cached_w: u32,
    cached_h: u32,
    cached_bgra: Vec<u8>,
    cached_target_w: u32,
    cached_target_h: u32,
}

impl PreviewWindowState {
    fn new(pdf_bytes: Vec<u8>, page_count: usize) -> Self {
        Self {
            pdf_bytes,
            current_page: 0,
            page_count,
            cached_page: None,
            cached_w: 0,
            cached_h: 0,
            cached_bgra: Vec::new(),
            cached_target_w: 0,
            cached_target_h: 0,
        }
    }

    fn step_page(&mut self, delta: isize) -> bool {
        if self.page_count <= 1 {
            return false;
        }
        let next = (self.current_page as isize + delta)
            .clamp(0, (self.page_count - 1) as isize) as usize;
        if next != self.current_page {
            self.current_page = next;
            true
        } else {
            false
        }
    }
}

fn ensure_preview_window_class() -> bool {
    *PREVIEW_WND_CLASS_REGISTERED.get_or_init(|| {
        let class_name = to_wide("RustPdfPreviewHostWnd");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(preview_wnd_proc),
            hInstance: dll_hinstance(),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        let atom = unsafe { RegisterClassExW(&wc) };
        atom != 0
    })
}

unsafe extern "system" fn preview_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_LBUTTONDOWN => {
            let _ = SetFocus(Some(hwnd));
            LRESULT(0)
        }
        WM_SIZE => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PreviewWindowState;
            if !ptr.is_null() {
                (*ptr).cached_page = None;
            }
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PreviewWindowState;
            if !ptr.is_null() {
                let wheel_delta = ((wparam.0 >> 16) as u16) as i16;
                let step = if wheel_delta < 0 { 1 } else { -1 };
                if (*ptr).step_page(step) {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PreviewWindowState;
            if !ptr.is_null() {
                let vk = wparam.0 as u16;
                let step = if vk == VK_NEXT.0 || vk == VK_DOWN.0 || vk == VK_RIGHT.0 {
                    1
                } else if vk == VK_PRIOR.0 || vk == VK_UP.0 || vk == VK_LEFT.0 {
                    -1
                } else {
                    0
                };
                if step != 0 && (*ptr).step_page(step) {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let cw = (rc.right - rc.left).max(1);
            let ch = (rc.bottom - rc.top).max(1);

            let bg_brush = CreateSolidBrush(COLORREF(0x002B2B2B));
            let _ = FillRect(hdc, &rc, bg_brush);
            let _ = DeleteObject(HGDIOBJ(bg_brush.0));

            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PreviewWindowState;
            if !ptr.is_null() {
                let state = &mut *ptr;
                let pad = 12i32;
                let avail_w = (cw - pad * 2).max(16) as u32;
                let avail_h = (ch - pad * 2).max(16) as u32;

                let needs_render = state.cached_page != Some(state.current_page)
                    || state.cached_bgra.is_empty()
                    || state.cached_target_w.abs_diff(avail_w) > 16
                    || state.cached_target_h.abs_diff(avail_h) > 16;

                if needs_render {
                    if let Ok((w, h, bgra)) =
                        render_pdf_page_fit_bgra(&state.pdf_bytes, state.current_page, avail_w, avail_h)
                    {
                        state.cached_page = Some(state.current_page);
                        state.cached_w = w;
                        state.cached_h = h;
                        state.cached_bgra = bgra;
                        state.cached_target_w = avail_w;
                        state.cached_target_h = avail_h;
                    }
                }

                if state.cached_w > 0 && state.cached_h > 0 && !state.cached_bgra.is_empty() {
                    let scale = (avail_w as f32 / state.cached_w as f32)
                        .min(avail_h as f32 / state.cached_h as f32)
                        .min(1.0);
                    let draw_w = ((state.cached_w as f32) * scale).round().max(1.0) as i32;
                    let draw_h = ((state.cached_h as f32) * scale).round().max(1.0) as i32;
                    let dst_x = (cw - draw_w) / 2;
                    let dst_y = (ch - draw_h) / 2;

                    let bmi = BITMAPINFO {
                        bmiHeader: BITMAPINFOHEADER {
                            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                            biWidth: state.cached_w as i32,
                            biHeight: -(state.cached_h as i32), // top-down BGRA
                            biPlanes: 1,
                            biBitCount: 32,
                            biCompression: BI_RGB.0,
                            biSizeImage: (state.cached_w * state.cached_h * 4),
                            ..Default::default()
                        },
                        bmiColors: [RGBQUAD::default(); 1],
                    };
                    let _ = SetStretchBltMode(hdc, HALFTONE);
                    let _ = StretchDIBits(
                        hdc,
                        dst_x,
                        dst_y,
                        draw_w,
                        draw_h,
                        0,
                        0,
                        state.cached_w as i32,
                        state.cached_h as i32,
                        Some(state.cached_bgra.as_ptr() as *const c_void),
                        &bmi,
                        DIB_RGB_COLORS,
                        SRCCOPY,
                    );
                }
            }

            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_NCDESTROY => {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PreviewWindowState;
            if !ptr.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[implement(
    IInitializeWithStream,
    IInitializeWithFile,
    IThumbnailProvider,
    IPreviewHandler,
    IOleWindow,
    IObjectWithSite
)]
pub struct PdfShellExtension {
    pdf_bytes: Arc<Mutex<Option<Vec<u8>>>>,
    preview: Mutex<PreviewHostState>,
    site: Mutex<Option<IUnknown>>,
}

impl Default for PdfShellExtension {
    fn default() -> Self {
        Self::new()
    }
}

impl PdfShellExtension {
    pub fn new() -> Self {
        DLL_REF_COUNT.fetch_add(1, Ordering::AcqRel);
        Self {
            pdf_bytes: Arc::new(Mutex::new(None)),
            preview: Mutex::new(PreviewHostState::default()),
            site: Mutex::new(None),
        }
    }

    fn destroy_child_window(&self) {
        let mut st = self.preview.lock().unwrap_or_else(|e| e.into_inner());
        if st.child_hwnd != 0 {
            let hwnd = HWND(st.child_hwnd as *mut c_void);
            st.child_hwnd = 0;
            drop(st);
            let _ = unsafe { DestroyWindow(hwnd) };
        }
    }
}

impl Drop for PdfShellExtension {
    fn drop(&mut self) {
        self.destroy_child_window();
        DLL_REF_COUNT.fetch_sub(1, Ordering::AcqRel);
    }
}

impl IInitializeWithStream_Impl for PdfShellExtension_Impl {
    fn Initialize(&self, pstream: Ref<IStream>, _grfmode: u32) -> Result<()> {
        let stream = pstream.ok()?;
        let _ = unsafe { stream.Seek(0, STREAM_SEEK_SET, None) };

        let mut data = Vec::new();
        let mut chunk = [0u8; 65536];
        loop {
            let mut bytes_read: u32 = 0;
            let hr = unsafe {
                stream.Read(
                    chunk.as_mut_ptr() as *mut c_void,
                    chunk.len() as u32,
                    Some(&mut bytes_read),
                )
            };
            if hr.is_err() {
                return Err(Error::from(hr));
            }
            if bytes_read == 0 {
                break;
            }
            if data.len().saturating_add(bytes_read as usize) > MAX_PDF_BYTES {
                return Err(Error::from(E_FAIL));
            }
            data.extend_from_slice(&chunk[..bytes_read as usize]);
        }

        if data.is_empty() {
            return Err(Error::from(E_FAIL));
        }

        *self.pdf_bytes.lock().unwrap_or_else(|e| e.into_inner()) = Some(data);
        Ok(())
    }
}

impl IInitializeWithFile_Impl for PdfShellExtension_Impl {
    fn Initialize(&self, pszfilepath: &PCWSTR, _grfmode: u32) -> Result<()> {
        if pszfilepath.is_null() {
            return Err(Error::from(E_POINTER));
        }
        let path = unsafe { pszfilepath.to_string() }.map_err(|_| Error::from(E_INVALIDARG))?;
        let data = std::fs::read(&path).map_err(|_| Error::from(E_FAIL))?;
        if data.is_empty() || data.len() > MAX_PDF_BYTES {
            return Err(Error::from(E_FAIL));
        }
        *self.pdf_bytes.lock().unwrap_or_else(|e| e.into_inner()) = Some(data);
        Ok(())
    }
}

impl IThumbnailProvider_Impl for PdfShellExtension_Impl {
    fn GetThumbnail(
        &self,
        cx: u32,
        phbmp: *mut HBITMAP,
        pdwalpha: *mut WTS_ALPHATYPE,
    ) -> Result<()> {
        if phbmp.is_null() || pdwalpha.is_null() {
            return Err(Error::from(E_POINTER));
        }
        unsafe {
            *phbmp = HBITMAP::default();
            *pdwalpha = WTSAT_UNKNOWN;
        }

        let bytes = self
            .pdf_bytes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or_else(|| Error::from(E_FAIL))?;

        let target_dim = cx.clamp(16, 2048);
        let (w, h, bgra) = render_pdf_page_fit_bgra(&bytes, 0, target_dim, target_dim)
            .map_err(|_| Error::from(E_FAIL))?;

        let expected_len = (w as usize) * (h as usize) * 4;
        if w == 0 || h == 0 || bgra.len() < expected_len {
            return Err(Error::from(E_FAIL));
        }

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32), // top-down 32-bit BGRA DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                biSizeImage: expected_len as u32,
                ..Default::default()
            },
            bmiColors: [RGBQUAD::default(); 1],
        };

        let mut bits_ptr: *mut c_void = std::ptr::null_mut();
        let hbmp = unsafe { CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0) }?;
        if bits_ptr.is_null() {
            let _ = unsafe { DeleteObject(HGDIOBJ(hbmp.0)) };
            return Err(Error::from(E_FAIL));
        }

        unsafe {
            std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits_ptr as *mut u8, expected_len);
            *phbmp = hbmp;
            *pdwalpha = WTSAT_ARGB;
        }
        Ok(())
    }
}

impl IPreviewHandler_Impl for PdfShellExtension_Impl {
    fn SetWindow(&self, hwnd: HWND, prc: *const RECT) -> Result<()> {
        if prc.is_null() {
            return Err(Error::from(E_POINTER));
        }
        let rect = unsafe { *prc };
        let child = {
            let mut st = self.preview.lock().unwrap_or_else(|e| e.into_inner());
            st.parent_hwnd = hwnd.0 as isize;
            st.rect = rect;
            st.child_hwnd
        };
        if child != 0 {
            let child_hwnd = HWND(child as *mut c_void);
            let w = (rect.right - rect.left).max(1);
            let h = (rect.bottom - rect.top).max(1);
            let _ = unsafe {
                SetWindowPos(
                    child_hwnd,
                    None,
                    rect.left,
                    rect.top,
                    w,
                    h,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )
            };
            let _ = unsafe { InvalidateRect(Some(child_hwnd), None, false) };
        }
        Ok(())
    }

    fn SetRect(&self, prc: *const RECT) -> Result<()> {
        if prc.is_null() {
            return Err(Error::from(E_POINTER));
        }
        let rect = unsafe { *prc };
        let child = {
            let mut st = self.preview.lock().unwrap_or_else(|e| e.into_inner());
            st.rect = rect;
            st.child_hwnd
        };
        if child != 0 {
            let child_hwnd = HWND(child as *mut c_void);
            let w = (rect.right - rect.left).max(1);
            let h = (rect.bottom - rect.top).max(1);
            let _ = unsafe {
                SetWindowPos(
                    child_hwnd,
                    None,
                    rect.left,
                    rect.top,
                    w,
                    h,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )
            };
            let _ = unsafe { InvalidateRect(Some(child_hwnd), None, false) };
        }
        Ok(())
    }

    fn DoPreview(&self) -> Result<()> {
        self.destroy_child_window();

        let bytes = self
            .pdf_bytes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or_else(|| Error::from(E_FAIL))?;

        let page_count = query_pdf_page_count(&bytes).map_err(|_| Error::from(E_FAIL))?;
        if page_count == 0 {
            return Err(Error::from(E_FAIL));
        }

        let (parent_raw, rect) = {
            let st = self.preview.lock().unwrap_or_else(|e| e.into_inner());
            (st.parent_hwnd, st.rect)
        };
        if parent_raw == 0 {
            return Err(Error::from(E_FAIL));
        }
        if !ensure_preview_window_class() {
            return Err(Error::from(E_FAIL));
        }

        let class_name = to_wide("RustPdfPreviewHostWnd");
        let wnd_name = to_wide("RustPDF Preview");
        let w = (rect.right - rect.left).max(1);
        let h = (rect.bottom - rect.top).max(1);

        let child = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(class_name.as_ptr()),
                PCWSTR(wnd_name.as_ptr()),
                WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS,
                rect.left,
                rect.top,
                w,
                h,
                Some(HWND(parent_raw as *mut c_void)),
                None,
                Some(dll_hinstance()),
                None,
            )
        }?;

        let state_ptr = Box::into_raw(Box::new(PreviewWindowState::new(bytes, page_count)));
        unsafe {
            SetWindowLongPtrW(child, GWLP_USERDATA, state_ptr as isize);
            let _ = ShowWindow(child, SW_SHOW);
            let _ = InvalidateRect(Some(child), None, false);
        }

        self.preview.lock().unwrap_or_else(|e| e.into_inner()).child_hwnd = child.0 as isize;
        Ok(())
    }

    fn Unload(&self) -> Result<()> {
        self.destroy_child_window();
        *self.pdf_bytes.lock().unwrap_or_else(|e| e.into_inner()) = None;
        Ok(())
    }

    fn SetFocus(&self) -> Result<()> {
        let child = self.preview.lock().unwrap_or_else(|e| e.into_inner()).child_hwnd;
        if child != 0 {
            let _ = unsafe { SetFocus(Some(HWND(child as *mut c_void))) };
        }
        Ok(())
    }

    fn QueryFocus(&self) -> Result<HWND> {
        Ok(unsafe { GetFocus() })
    }

    fn TranslateAccelerator(&self, pmsg: *const MSG) -> Result<()> {
        if pmsg.is_null() {
            return Err(Error::from(E_POINTER));
        }
        let site = self.site.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(unk) = site {
            if let Ok(frame) = unk.cast::<IPreviewHandlerFrame>() {
                return unsafe { frame.TranslateAccelerator(pmsg) };
            }
        }
        Err(Error::from(S_FALSE))
    }
}

impl IOleWindow_Impl for PdfShellExtension_Impl {
    fn GetWindow(&self) -> Result<HWND> {
        let st = self.preview.lock().unwrap_or_else(|e| e.into_inner());
        let hwnd = if st.child_hwnd != 0 {
            st.child_hwnd
        } else {
            st.parent_hwnd
        };
        Ok(HWND(hwnd as *mut c_void))
    }

    fn ContextSensitiveHelp(&self, _fentermode: BOOL) -> Result<()> {
        Err(Error::from(E_NOTIMPL))
    }
}

impl IObjectWithSite_Impl for PdfShellExtension_Impl {
    fn SetSite(&self, punksite: Ref<IUnknown>) -> Result<()> {
        let next = punksite.cloned();
        *self.site.lock().unwrap_or_else(|e| e.into_inner()) = next;
        Ok(())
    }

    fn GetSite(&self, riid: *const GUID, ppvsite: *mut *mut c_void) -> Result<()> {
        if ppvsite.is_null() || riid.is_null() {
            return Err(Error::from(E_POINTER));
        }
        unsafe { *ppvsite = std::ptr::null_mut() };
        let site = self.site.lock().unwrap_or_else(|e| e.into_inner()).clone();
        match site {
            Some(unk) => unsafe { unk.query(riid, ppvsite).ok() },
            None => Err(Error::from(E_FAIL)),
        }
    }
}

#[implement(IClassFactory)]
struct ClassFactory;

impl ClassFactory {
    fn new() -> Self {
        DLL_REF_COUNT.fetch_add(1, Ordering::AcqRel);
        Self
    }
}

impl Drop for ClassFactory {
    fn drop(&mut self) {
        DLL_REF_COUNT.fetch_sub(1, Ordering::AcqRel);
    }
}

impl IClassFactory_Impl for ClassFactory_Impl {
    fn CreateInstance(
        &self,
        punkouter: Ref<IUnknown>,
        riid: *const GUID,
        ppvobject: *mut *mut c_void,
    ) -> Result<()> {
        if ppvobject.is_null() || riid.is_null() {
            return Err(Error::from(E_POINTER));
        }
        unsafe { *ppvobject = std::ptr::null_mut() };
        if !punkouter.is_null() {
            return Err(Error::from(CLASS_E_NOAGGREGATION));
        }
        let obj: IUnknown = PdfShellExtension::new().into();
        unsafe { obj.query(riid, ppvobject).ok() }
    }

    fn LockServer(&self, flock: BOOL) -> Result<()> {
        if flock.as_bool() {
            DLL_REF_COUNT.fetch_add(1, Ordering::AcqRel);
        } else {
            DLL_REF_COUNT.fetch_sub(1, Ordering::AcqRel);
        }
        Ok(())
    }
}

fn reg_set_sz(root: HKEY, subkey: &str, name: Option<&str>, value: &str) -> Result<()> {
    let subkey_w = to_wide(subkey);
    let mut hkey = HKEY::default();
    let err = unsafe {
        RegCreateKeyExW(
            root,
            PCWSTR(subkey_w.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        )
    };
    if err != ERROR_SUCCESS {
        return Err(Error::from(E_FAIL));
    }

    let name_w = name.map(to_wide);
    let name_pcwstr = name_w
        .as_ref()
        .map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr()));
    let val_w = to_wide(value);
    let val_bytes =
        unsafe { std::slice::from_raw_parts(val_w.as_ptr() as *const u8, val_w.len() * 2) };
    let set_err = unsafe { RegSetValueExW(hkey, name_pcwstr, None, REG_SZ, Some(val_bytes)) };
    let _ = unsafe { RegCloseKey(hkey) };
    if set_err != ERROR_SUCCESS {
        return Err(Error::from(E_FAIL));
    }
    Ok(())
}

fn reg_set_dword(root: HKEY, subkey: &str, name: &str, value: u32) -> Result<()> {
    let subkey_w = to_wide(subkey);
    let mut hkey = HKEY::default();
    let err = unsafe {
        RegCreateKeyExW(
            root,
            PCWSTR(subkey_w.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        )
    };
    if err != ERROR_SUCCESS {
        return Err(Error::from(E_FAIL));
    }

    let name_w = to_wide(name);
    let bytes = value.to_le_bytes();
    let set_err =
        unsafe { RegSetValueExW(hkey, PCWSTR(name_w.as_ptr()), None, REG_DWORD, Some(&bytes)) };
    let _ = unsafe { RegCloseKey(hkey) };
    if set_err != ERROR_SUCCESS {
        return Err(Error::from(E_FAIL));
    }
    Ok(())
}

fn reg_delete_tree_ignore_missing(root: HKEY, subkey: &str) {
    let subkey_w = to_wide(subkey);
    let err = unsafe { RegDeleteTreeW(root, PCWSTR(subkey_w.as_ptr())) };
    let _ = err == ERROR_SUCCESS || err == ERROR_FILE_NOT_FOUND;
}

fn reg_delete_value_ignore_missing(root: HKEY, subkey: &str, name: &str) {
    let subkey_w = to_wide(subkey);
    let mut hkey = HKEY::default();
    if unsafe { RegOpenKeyExW(root, PCWSTR(subkey_w.as_ptr()), None, KEY_WRITE, &mut hkey) }
        == ERROR_SUCCESS
    {
        let name_w = to_wide(name);
        let _ = unsafe { RegDeleteValueW(hkey, PCWSTR(name_w.as_ptr())) };
        let _ = unsafe { RegCloseKey(hkey) };
    }
}

#[no_mangle]
pub unsafe extern "system" fn DllMain(
    hinst_dll: HMODULE,
    fdw_reason: u32,
    _lpv_reserved: *mut c_void,
) -> BOOL {
    if fdw_reason == DLL_PROCESS_ATTACH {
        DLL_MODULE.store(hinst_dll.0, Ordering::Release);
    }
    BOOL(1)
}

#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() || rclsid.is_null() || riid.is_null() {
        return E_POINTER;
    }
    *ppv = std::ptr::null_mut();
    if *rclsid != CLSID_RUSTPDF_SHELL_PREVIEW {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    let factory: IClassFactory = ClassFactory::new().into();
    let hr = factory.query(riid, ppv);
    if hr.is_ok() {
        S_OK
    } else {
        E_NOINTERFACE
    }
}

#[no_mangle]
pub unsafe extern "system" fn DllCanUnloadNow() -> HRESULT {
    if DLL_REF_COUNT.load(Ordering::Acquire) == 0 {
        S_OK
    } else {
        S_FALSE
    }
}

#[no_mangle]
pub unsafe extern "system" fn DllRegisterServer() -> HRESULT {
    let Some(dll_path) = get_dll_path() else {
        return E_FAIL;
    };
    let dll_path_str = dll_path.to_string_lossy().to_string();

    let clsid_key = format!("Software\\Classes\\CLSID\\{}", CLSID_STR);
    let inproc_key = format!("{}\\InprocServer32", clsid_key);
    let thumb_key = format!("Software\\Classes\\.pdf\\ShellEx\\{}", THUMBNAIL_PROVIDER_IID);
    let preview_key = format!("Software\\Classes\\.pdf\\ShellEx\\{}", PREVIEW_HANDLER_IID);
    let handlers_key = "Software\\Microsoft\\Windows\\CurrentVersion\\PreviewHandlers";

    let res = (|| -> Result<()> {
        reg_set_sz(
            HKEY_CURRENT_USER,
            &clsid_key,
            None,
            "RustPDF Shell Preview & Thumbnail Handler",
        )?;
        reg_set_sz(HKEY_CURRENT_USER, &clsid_key, Some("AppID"), PREVHOST_APPID)?;
        reg_set_dword(
            HKEY_CURRENT_USER,
            &clsid_key,
            "DisableLowILProcessIsolation",
            1,
        )?;
        reg_set_sz(HKEY_CURRENT_USER, &inproc_key, None, &dll_path_str)?;
        reg_set_sz(
            HKEY_CURRENT_USER,
            &inproc_key,
            Some("ThreadingModel"),
            "Apartment",
        )?;
        reg_set_sz(
            HKEY_CURRENT_USER,
            handlers_key,
            Some(CLSID_STR),
            "RustPDF Preview Handler",
        )?;
        reg_set_sz(HKEY_CURRENT_USER, &thumb_key, None, CLSID_STR)?;
        reg_set_sz(HKEY_CURRENT_USER, &preview_key, None, CLSID_STR)?;
        Ok(())
    })();

    if res.is_err() {
        return E_FAIL;
    }

    SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
    S_OK
}

#[no_mangle]
pub unsafe extern "system" fn DllUnregisterServer() -> HRESULT {
    let clsid_key = format!("Software\\Classes\\CLSID\\{}", CLSID_STR);
    let thumb_key = format!("Software\\Classes\\.pdf\\ShellEx\\{}", THUMBNAIL_PROVIDER_IID);
    let preview_key = format!("Software\\Classes\\.pdf\\ShellEx\\{}", PREVIEW_HANDLER_IID);
    let handlers_key = "Software\\Microsoft\\Windows\\CurrentVersion\\PreviewHandlers";

    reg_delete_tree_ignore_missing(HKEY_CURRENT_USER, &clsid_key);
    reg_delete_value_ignore_missing(HKEY_CURRENT_USER, handlers_key, CLSID_STR);
    reg_delete_tree_ignore_missing(HKEY_CURRENT_USER, &thumb_key);
    reg_delete_tree_ignore_missing(HKEY_CURRENT_USER, &preview_key);

    SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
    S_OK
}

#[cfg(test)]
mod tests {
    use super::*;
    use pdf_core::DocumentManager;
    use windows::Win32::Graphics::Gdi::{GetObjectW, BITMAP};
    use windows::Win32::UI::Shell::SHCreateMemStream;

    #[test]
    fn test_com_thumbnail_provider_renders_hbitmap() {
        let mgr = DocumentManager::new();
        let info = mgr
            .create_blank_pdf(595.0, 842.0)
            .expect("create_blank_pdf should succeed");
        let pdf_bytes = mgr
            .get_raw_bytes(&info.doc_id)
            .expect("get_raw_bytes should succeed");

        let stream = unsafe { SHCreateMemStream(Some(&pdf_bytes)) }
            .expect("SHCreateMemStream should return a valid IStream");

        let init_stream: IInitializeWithStream = PdfShellExtension::new().into();
        unsafe {
            init_stream
                .Initialize(&stream, 0)
                .expect("IInitializeWithStream::Initialize should succeed");
        }

        let thumb_provider: IThumbnailProvider = init_stream
            .cast()
            .expect("QueryInterface for IThumbnailProvider should succeed");

        let mut hbmp = HBITMAP::default();
        let mut alpha = WTSAT_UNKNOWN;
        unsafe {
            thumb_provider
                .GetThumbnail(256, &mut hbmp, &mut alpha)
                .expect("IThumbnailProvider::GetThumbnail should succeed");
        }

        assert!(!hbmp.0.is_null(), "HBITMAP must be non-null");
        assert_eq!(alpha, WTSAT_ARGB, "Alpha type must be WTSAT_ARGB");

        let mut bm = BITMAP::default();
        let got = unsafe {
            GetObjectW(
                HGDIOBJ(hbmp.0),
                std::mem::size_of::<BITMAP>() as i32,
                Some(&mut bm as *mut BITMAP as *mut c_void),
            )
        };
        assert!(got > 0, "GetObjectW must succeed on returned HBITMAP");
        assert!(
            bm.bmWidth > 0 && bm.bmHeight > 0,
            "HBITMAP must have positive dimensions, got {}x{}",
            bm.bmWidth,
            bm.bmHeight
        );
        assert!(
            bm.bmWidth <= 256 && bm.bmHeight <= 256,
            "HBITMAP dimensions {}x{} must fit within requested 256px",
            bm.bmWidth,
            bm.bmHeight
        );

        let deleted = unsafe { DeleteObject(HGDIOBJ(hbmp.0)) };
        assert!(deleted.as_bool(), "DeleteObject should succeed");
    }
}
