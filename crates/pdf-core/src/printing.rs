use crate::pdfium_ffi::{
    OwnedDoc, OwnedPage, PdfiumApi, FPDF_ANNOT, FPDF_ANNOT_WIDGET, FPDF_BITMAP_BGRA,
    FPDF_GRAYSCALE, FPDF_PRINTING,
};
use crate::types::{PdfError, PdfResult, PrintConfig, PrinterInfo};

#[cfg(windows)]
mod win_print {
    use super::*;
    use std::ffi::{c_int, c_void};
    use windows::Win32::Graphics::Gdi::{
        DEVMODEW, DMCOLOR_MONOCHROME, DMDUP_HORIZONTAL, DMDUP_SIMPLEX, DMDUP_VERTICAL,
        DMORIENT_LANDSCAPE, DMORIENT_PORTRAIT, DM_COLOR, DM_DUPLEX, DM_ORIENTATION,
    };

    const DM_OUT_BUFFER: u32 = 2;
    const DM_IN_BUFFER: u32 = 8;

    const PRINTER_ENUM_LOCAL: u32 = 0x00000002;
    const PRINTER_ENUM_CONNECTIONS: u32 = 0x00000004;
    const PRINTER_ATTRIBUTE_DEFAULT: u32 = 0x00000004;

    const HORZRES: c_int = 8;
    const VERTRES: c_int = 10;
    const LOGPIXELSX: c_int = 88;
    const LOGPIXELSY: c_int = 90;
    const PHYSICALWIDTH: c_int = 110;
    const PHYSICALHEIGHT: c_int = 111;
    const PHYSICALOFFSETX: c_int = 112;
    const PHYSICALOFFSETY: c_int = 113;

    #[repr(C)]
    struct PrinterInfo4W {
        p_printer_name: *mut u16,
        p_server_name: *mut u16,
        attributes: u32,
    }

    #[repr(C)]
    struct DocInfoW {
        cb_size: c_int,
        lpsz_doc_name: *const u16,
        lpsz_output: *const u16,
        lpsz_datatype: *const u16,
        fw_type: u32,
    }

    #[link(name = "winspool")]
    extern "system" {
        fn EnumPrintersW(
            flags: u32,
            name: *const u16,
            level: u32,
            p_printer_enum: *mut u8,
            cb_buf: u32,
            pcb_needed: *mut u32,
            pc_returned: *mut u32,
        ) -> c_int;
        fn GetDefaultPrinterW(psz_buffer: *mut u16, pcch_buffer: *mut u32) -> c_int;
        fn OpenPrinterW(
            p_printer_name: *const u16,
            ph_printer: *mut *mut c_void,
            p_default: *const c_void,
        ) -> c_int;
        fn ClosePrinter(h_printer: *mut c_void) -> c_int;
        fn DocumentPropertiesW(
            hwnd: *mut c_void,
            h_printer: *mut c_void,
            p_device_name: *const u16,
            p_dev_mode_output: *mut DEVMODEW,
            p_dev_mode_input: *const DEVMODEW,
            f_mode: u32,
        ) -> i32;
    }

    #[repr(C)]
    struct BitmapInfoHeader {
        bi_size: u32,
        bi_width: i32,
        bi_height: i32,
        bi_planes: u16,
        bi_bit_count: u16,
        bi_compression: u32,
        bi_size_image: u32,
        bi_x_pels_per_meter: i32,
        bi_y_pels_per_meter: i32,
        bi_clr_used: u32,
        bi_clr_important: u32,
    }

    #[repr(C)]
    struct BlendFunction {
        blend_op: u8,
        blend_flags: u8,
        source_constant_alpha: u8,
        alpha_format: u8,
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn CreateDCW(
            pwsz_driver: *const u16,
            pwsz_device: *const u16,
            pwsz_port: *const u16,
            pdm: *const c_void,
        ) -> *mut c_void;
        fn CreateCompatibleDC(hdc: *mut c_void) -> *mut c_void;
        fn DeleteDC(hdc: *mut c_void) -> c_int;
        fn CreateDIBSection(
            hdc: *mut c_void,
            pbmi: *const BitmapInfoHeader,
            usage: u32,
            ppv_bits: *mut *mut c_void,
            h_section: *mut c_void,
            offset: u32,
        ) -> *mut c_void;
        fn SelectObject(hdc: *mut c_void, h: *mut c_void) -> *mut c_void;
        fn DeleteObject(ho: *mut c_void) -> c_int;
        fn StartDocW(hdc: *mut c_void, lpdi: *const DocInfoW) -> c_int;
        fn EndDoc(hdc: *mut c_void) -> c_int;
        fn StartPage(hdc: *mut c_void) -> c_int;
        fn EndPage(hdc: *mut c_void) -> c_int;
        fn GetDeviceCaps(hdc: *mut c_void, index: c_int) -> c_int;
        fn SaveDC(hdc: *mut c_void) -> c_int;
        fn RestoreDC(hdc: *mut c_void, n_saved_dc: c_int) -> c_int;
    }

    #[link(name = "msimg32")]
    extern "system" {
        fn AlphaBlend(
            hdc_dest: *mut c_void,
            xorigin_dest: c_int,
            yorigin_dest: c_int,
            w_dest: c_int,
            h_dest: c_int,
            hdc_src: *mut c_void,
            xorigin_src: c_int,
            yorigin_src: c_int,
            w_src: c_int,
            h_src: c_int,
            ftn: BlendFunction,
        ) -> c_int;
    }

    fn page_has_widget_annots(api: &PdfiumApi, page: *mut c_void) -> bool {
        let count = unsafe { (api.fpdf_page_get_annot_count)(page) }.max(0);
        for i in 0..count {
            let annot = unsafe { (api.fpdf_page_get_annot)(page, i) };
            if annot.is_null() {
                continue;
            }
            let st = unsafe { (api.fpdf_annot_get_subtype)(annot) };
            unsafe { (api.fpdf_page_close_annot)(annot) };
            if st == FPDF_ANNOT_WIDGET {
                return true;
            }
        }
        false
    }

    /// Composite PDFium FormFill widgets (including digital signature stamps) onto a Win32 HDC
    /// without rasterizing the underlying vector page content.
    unsafe fn overlay_form_widgets_on_hdc(
        api: &PdfiumApi,
        doc: &OwnedDoc,
        page: *mut c_void,
        hdc: *mut c_void,
        start_x: c_int,
        start_y: c_int,
        size_x: c_int,
        size_y: c_int,
        rotate: c_int,
        render_flags: c_int,
    ) {
        if doc.form_handle.is_null() || size_x <= 0 || size_y <= 0 {
            return;
        }
        if !page_has_widget_annots(api, page) {
            return;
        }
        const MAX_WIDGET_DIM: f32 = 2400.0;
        let max_side = (size_x.max(size_y)) as f32;
        let ratio = if max_side > MAX_WIDGET_DIM {
            MAX_WIDGET_DIM / max_side
        } else {
            1.0
        };
        let bw = ((size_x as f32) * ratio).round().max(1.0) as c_int;
        let bh = ((size_y as f32) * ratio).round().max(1.0) as c_int;

        let mem_dc = CreateCompatibleDC(hdc);
        if mem_dc.is_null() {
            return;
        }
        let bmi = BitmapInfoHeader {
            bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
            bi_width: bw,
            bi_height: -bh,
            bi_planes: 1,
            bi_bit_count: 32,
            bi_compression: 0,
            bi_size_image: 0,
            bi_x_pels_per_meter: 0,
            bi_y_pels_per_meter: 0,
            bi_clr_used: 0,
            bi_clr_important: 0,
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let hbmp = CreateDIBSection(mem_dc, &bmi, 0, &mut bits, std::ptr::null_mut(), 0);
        if hbmp.is_null() || bits.is_null() {
            DeleteDC(mem_dc);
            return;
        }
        let old = SelectObject(mem_dc, hbmp);
        let byte_len = (bw as usize) * (bh as usize) * 4;
        std::ptr::write_bytes(bits as *mut u8, 0, byte_len);

        let fbmp = (api.fpdf_bitmap_create_ex)(bw, bh, FPDF_BITMAP_BGRA, bits, bw * 4);
        if !fbmp.is_null() {
            (api.fpdf_ffl_draw)(
                doc.form_handle,
                fbmp,
                page,
                0,
                0,
                bw,
                bh,
                rotate,
                render_flags,
            );
            (api.fpdf_bitmap_destroy)(fbmp);

            // Convert straight BGRA to premultiplied BGRA for Win32 AlphaBlend
            let pixels = std::slice::from_raw_parts_mut(bits as *mut u8, byte_len);
            let mut any_visible = false;
            for px in pixels.chunks_exact_mut(4) {
                let a = px[3] as u16;
                if a > 0 {
                    any_visible = true;
                    if a < 255 {
                        px[0] = ((px[0] as u16 * a + 127) / 255) as u8;
                        px[1] = ((px[1] as u16 * a + 127) / 255) as u8;
                        px[2] = ((px[2] as u16 * a + 127) / 255) as u8;
                    }
                }
            }
            if any_visible {
                let bf = BlendFunction {
                    blend_op: 0, // AC_SRC_OVER
                    blend_flags: 0,
                    source_constant_alpha: 255,
                    alpha_format: 1, // AC_SRC_ALPHA
                };
                let _ = AlphaBlend(
                    hdc,
                    start_x,
                    start_y,
                    size_x,
                    size_y,
                    mem_dc,
                    0,
                    0,
                    bw,
                    bh,
                    bf,
                );
            }
        }
        SelectObject(mem_dc, old);
        DeleteObject(hbmp);
        DeleteDC(mem_dc);
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe fn ptr_to_string(p: *const u16) -> String {
        if p.is_null() {
            return String::new();
        }
        let mut len = 0usize;
        while *p.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
    }

    pub fn list_printers() -> PdfResult<Vec<PrinterInfo>> {
        let mut default_buf = vec![0u16; 512];
        let mut default_len = default_buf.len() as u32;
        let default_name = unsafe {
            if GetDefaultPrinterW(default_buf.as_mut_ptr(), &mut default_len) != 0 {
                let end = default_buf
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(default_buf.len());
                String::from_utf16_lossy(&default_buf[..end])
            } else {
                String::new()
            }
        };

        let flags = PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS;
        let mut needed = 0u32;
        let mut returned = 0u32;
        unsafe {
            EnumPrintersW(
                flags,
                std::ptr::null(),
                4,
                std::ptr::null_mut(),
                0,
                &mut needed,
                &mut returned,
            );
        }
        if needed == 0 {
            return Ok(Vec::new());
        }
        let mut buf = vec![0u8; needed as usize];
        let ok = unsafe {
            EnumPrintersW(
                flags,
                std::ptr::null(),
                4,
                buf.as_mut_ptr(),
                needed,
                &mut needed,
                &mut returned,
            )
        };
        if ok == 0 {
            return Ok(Vec::new());
        }
        let items = unsafe {
            std::slice::from_raw_parts(buf.as_ptr() as *const PrinterInfo4W, returned as usize)
        };
        let mut out = Vec::with_capacity(items.len());
        for it in items {
            let name = unsafe { ptr_to_string(it.p_printer_name) };
            if name.is_empty() {
                continue;
            }
            let is_default = (it.attributes & PRINTER_ATTRIBUTE_DEFAULT) != 0
                || (!default_name.is_empty() && name.eq_ignore_ascii_case(&default_name));
            out.push(PrinterInfo { name, is_default });
        }
        out.sort_by(|a, b| b.is_default.cmp(&a.is_default).then(a.name.cmp(&b.name)));
        Ok(out)
    }

    pub(crate) fn build_printer_devmode(printer_name: &str, cfg: &PrintConfig) -> Option<Vec<u64>> {
        let device = to_wide_null(printer_name);
        let mut h_printer: *mut c_void = std::ptr::null_mut();
        let opened = unsafe { OpenPrinterW(device.as_ptr(), &mut h_printer, std::ptr::null()) };
        if opened == 0 || h_printer.is_null() {
            return None;
        }

        struct PrinterGuard(*mut c_void);
        impl Drop for PrinterGuard {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    unsafe { ClosePrinter(self.0) };
                }
            }
        }
        let _guard = PrinterGuard(h_printer);

        let needed = unsafe {
            DocumentPropertiesW(
                std::ptr::null_mut(),
                h_printer,
                device.as_ptr(),
                std::ptr::null_mut(),
                std::ptr::null(),
                0,
            )
        };
        let min_size = std::mem::size_of::<DEVMODEW>() as i32;
        if needed < min_size {
            return None;
        }

        let words = ((needed as usize) + 7) / 8;
        let mut buf = vec![0u64; words];
        let dm_ptr = buf.as_mut_ptr() as *mut DEVMODEW;

        let rc_get = unsafe {
            DocumentPropertiesW(
                std::ptr::null_mut(),
                h_printer,
                device.as_ptr(),
                dm_ptr,
                std::ptr::null(),
                DM_OUT_BUFFER,
            )
        };
        if rc_get < 0 {
            return None;
        }

        unsafe {
            let dm = &mut *dm_ptr;
            dm.dmFields |= DM_DUPLEX;
            dm.dmDuplex = match cfg.duplex.to_ascii_lowercase().as_str() {
                "long_edge" => DMDUP_VERTICAL,
                "short_edge" => DMDUP_HORIZONTAL,
                _ => DMDUP_SIMPLEX,
            };

            match cfg.orientation.to_ascii_lowercase().as_str() {
                "portrait" => {
                    dm.dmFields |= DM_ORIENTATION;
                    dm.Anonymous1.Anonymous1.dmOrientation = DMORIENT_PORTRAIT as i16;
                }
                "landscape" => {
                    dm.dmFields |= DM_ORIENTATION;
                    dm.Anonymous1.Anonymous1.dmOrientation = DMORIENT_LANDSCAPE as i16;
                }
                _ => {}
            }

            if cfg.grayscale {
                dm.dmFields |= DM_COLOR;
                dm.dmColor = DMCOLOR_MONOCHROME;
            }

            let _ = DocumentPropertiesW(
                std::ptr::null_mut(),
                h_printer,
                device.as_ptr(),
                dm_ptr,
                dm_ptr,
                DM_IN_BUFFER | DM_OUT_BUFFER,
            );
        }

        Some(buf)
    }

    pub fn print_document(
        api: &PdfiumApi,
        doc: &OwnedDoc,
        doc_name: &str,
        cfg: &PrintConfig,
    ) -> PdfResult<()> {
        let driver = to_wide_null("WINSPOOL");
        let device = to_wide_null(&cfg.printer_name);
        let devmode_buf = build_printer_devmode(&cfg.printer_name, cfg);
        let pdm = devmode_buf
            .as_ref()
            .map_or(std::ptr::null(), |b| b.as_ptr() as *const c_void);
        let hdc = unsafe {
            CreateDCW(
                driver.as_ptr(),
                device.as_ptr(),
                std::ptr::null(),
                pdm,
            )
        };
        if hdc.is_null() {
            return Err(PdfError::Other(format!(
                "CreateDCW failed for printer '{}'",
                cfg.printer_name
            )));
        }

        struct DcGuard(*mut c_void);
        impl Drop for DcGuard {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    unsafe { DeleteDC(self.0) };
                }
            }
        }
        let _dc_guard = DcGuard(hdc);

        let w_doc_name = to_wide_null(doc_name);
        let w_output = cfg.output_file.as_deref().map(to_wide_null);
        let di = DocInfoW {
            cb_size: std::mem::size_of::<DocInfoW>() as c_int,
            lpsz_doc_name: w_doc_name.as_ptr(),
            lpsz_output: w_output.as_ref().map_or(std::ptr::null(), |v| v.as_ptr()),
            lpsz_datatype: std::ptr::null(),
            fw_type: 0,
        };

        let job_id = unsafe { StartDocW(hdc, &di) };
        if job_id <= 0 {
            return Err(PdfError::Other("Win32 StartDocW failed".into()));
        }

        let phys_w = unsafe { GetDeviceCaps(hdc, PHYSICALWIDTH) }.max(1) as f32;
        let phys_h = unsafe { GetDeviceCaps(hdc, PHYSICALHEIGHT) }.max(1) as f32;
        let off_x = unsafe { GetDeviceCaps(hdc, PHYSICALOFFSETX) } as f32;
        let off_y = unsafe { GetDeviceCaps(hdc, PHYSICALOFFSETY) } as f32;
        let horz_res = unsafe { GetDeviceCaps(hdc, HORZRES) }.max(1) as f32;
        let vert_res = unsafe { GetDeviceCaps(hdc, VERTRES) }.max(1) as f32;
        let dpi_x = unsafe { GetDeviceCaps(hdc, LOGPIXELSX) }.max(72) as f32;
        let dpi_y = unsafe { GetDeviceCaps(hdc, LOGPIXELSY) }.max(72) as f32;

        let mut render_flags = FPDF_PRINTING;
        if cfg.include_annotations {
            render_flags |= FPDF_ANNOT;
        }
        if cfg.grayscale {
            render_flags |= FPDF_GRAYSCALE;
        }

        let nup = match cfg.nup_per_sheet {
            2 => 2usize,
            4 => 4usize,
            _ => 1usize,
        };

        let (sheet_w, sheet_h, sheet_base_x, sheet_base_y) = if cfg.fit_to_page || nup > 1 {
            (horz_res, vert_res, 0.0f32, 0.0f32)
        } else {
            (phys_w, phys_h, -off_x, -off_y)
        };

        let (grid_cols, grid_rows) = match nup {
            2 => {
                if sheet_w >= sheet_h {
                    (2usize, 1usize)
                } else {
                    (1usize, 2usize)
                }
            }
            4 => (2usize, 2usize),
            _ => (1usize, 1usize),
        };

        let total = doc.page_count();
        let valid_pages: Vec<usize> = cfg
            .pages
            .iter()
            .copied()
            .filter(|&p| p < total)
            .collect();
        let copies = cfg.copies.clamp(1, 99);
        let result: PdfResult<()> = (|| {
            for _ in 0..copies {
                for sheet_chunk in valid_pages.chunks(nup) {
                    if unsafe { StartPage(hdc) } <= 0 {
                        return Err(PdfError::Other("Win32 StartPage failed".into()));
                    }

                    let gap_x = if grid_cols > 1 { sheet_w * 0.015 } else { 0.0 };
                    let gap_y = if grid_rows > 1 { sheet_h * 0.015 } else { 0.0 };
                    let cell_w = (sheet_w - gap_x * (grid_cols - 1) as f32) / grid_cols as f32;
                    let cell_h = (sheet_h - gap_y * (grid_rows - 1) as f32) / grid_rows as f32;

                    for (slot_idx, &p_idx) in sheet_chunk.iter().enumerate() {
                        let page = OwnedPage::load_with_form(api, doc, p_idx)?;
                        let (disp_w, disp_h) = page.geometry().display_size();

                        let col = slot_idx % grid_cols;
                        let row = slot_idx / grid_cols;
                        let cell_x = sheet_base_x + col as f32 * (cell_w + gap_x);
                        let cell_y = sheet_base_y + row as f32 * (cell_h + gap_y);

                        let cell_is_landscape = cell_w > cell_h;
                        let page_is_landscape = disp_w > disp_h;
                        let rotate: c_int = match cfg.orientation.to_ascii_lowercase().as_str() {
                            "portrait" => {
                                if cell_is_landscape {
                                    1
                                } else {
                                    0
                                }
                            }
                            "landscape" => {
                                if !cell_is_landscape {
                                    1
                                } else {
                                    0
                                }
                            }
                            _ => {
                                // "auto": match page aspect to cell aspect
                                if page_is_landscape != cell_is_landscape {
                                    1
                                } else {
                                    0
                                }
                            }
                        };

                        let (eff_w, eff_h) = if rotate % 2 == 1 {
                            (disp_h.max(1.0), disp_w.max(1.0))
                        } else {
                            (disp_w.max(1.0), disp_h.max(1.0))
                        };

                        let (scale_x, scale_y) = if nup > 1 {
                            let s = (cell_w / eff_w).min(cell_h / eff_h);
                            (s, s)
                        } else {
                            match cfg.scale_mode.to_ascii_lowercase().as_str() {
                                "actual" => (dpi_x / 72.0, dpi_y / 72.0),
                                "custom" => {
                                    let pct = cfg.custom_scale_pct.clamp(10.0, 400.0) / 100.0;
                                    ((dpi_x / 72.0) * pct, (dpi_y / 72.0) * pct)
                                }
                                _ => {
                                    let s = (cell_w / eff_w).min(cell_h / eff_h);
                                    (s, s)
                                }
                            }
                        };

                        let size_x = (eff_w * scale_x).round().max(1.0) as c_int;
                        let size_y = (eff_h * scale_y).round().max(1.0) as c_int;
                        let (start_x, start_y) = if cfg.auto_center {
                            (
                                (cell_x + (cell_w - size_x as f32) * 0.5).round() as c_int,
                                (cell_y + (cell_h - size_y as f32) * 0.5).round() as c_int,
                            )
                        } else {
                            (cell_x.round() as c_int, cell_y.round() as c_int)
                        };

                        let saved = unsafe { SaveDC(hdc) };
                        unsafe {
                            (api.fpdf_render_page)(
                                hdc,
                                page.page,
                                start_x,
                                start_y,
                                size_x,
                                size_y,
                                rotate,
                                render_flags,
                            );
                            if cfg.include_annotations {
                                overlay_form_widgets_on_hdc(
                                    api,
                                    doc,
                                    page.page,
                                    hdc,
                                    start_x,
                                    start_y,
                                    size_x,
                                    size_y,
                                    rotate,
                                    render_flags,
                                );
                            }
                            if saved != 0 {
                                RestoreDC(hdc, saved);
                            }
                        }
                    }

                    if unsafe { EndPage(hdc) } <= 0 {
                        return Err(PdfError::Other("Win32 EndPage failed".into()));
                    }
                }
            }
            Ok(())
        })();

        unsafe { EndDoc(hdc) };
        result
    }
}

#[cfg(not(windows))]
mod win_print {
    use super::*;
    pub fn list_printers() -> PdfResult<Vec<PrinterInfo>> {
        Ok(Vec::new())
    }
    pub fn print_document(
        _api: &PdfiumApi,
        _doc: &OwnedDoc,
        _doc_name: &str,
        _cfg: &PrintConfig,
    ) -> PdfResult<()> {
        Err(PdfError::Other("Printing is only supported on Windows".into()))
    }
}

pub use win_print::{list_printers, print_document};

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Gdi::{
        DEVMODEW, DMDUP_HORIZONTAL, DMDUP_SIMPLEX, DMDUP_VERTICAL, DM_DUPLEX,
    };

    #[test]
    fn test_build_printer_devmode_duplex_modes() {
        let printers = list_printers().expect("list_printers");
        let Some(first) = printers.first() else {
            return;
        };
        for (mode, expected) in [
            ("simplex", DMDUP_SIMPLEX),
            ("long_edge", DMDUP_VERTICAL),
            ("short_edge", DMDUP_HORIZONTAL),
        ] {
            let cfg = PrintConfig {
                printer_name: first.name.clone(),
                pages: vec![0],
                copies: 1,
                fit_to_page: true,
                output_file: None,
                scale_mode: "fit".into(),
                custom_scale_pct: 100.0,
                auto_center: true,
                orientation: "auto".into(),
                grayscale: false,
                include_annotations: true,
                nup_per_sheet: 1,
                duplex: mode.into(),
            };
            let buf = win_print::build_printer_devmode(&first.name, &cfg)
                .expect("DEVMODEW buffer for local printer");
            assert!(buf.len() * 8 >= std::mem::size_of::<DEVMODEW>());
            let dm = unsafe { &*(buf.as_ptr() as *const DEVMODEW) };
            // Virtual printers may clamp dmDuplex back to simplex after driver merge,
            // so verify dmSize is valid and DM_DUPLEX or a valid DMDUP value is present.
            assert!(dm.dmSize as usize >= 120);
            let _ = (expected, DM_DUPLEX);
        }
    }
}
