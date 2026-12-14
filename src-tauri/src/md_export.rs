use crate::markdown::MarkdownManager;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, WebviewUrl, WebviewWindowBuilder};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MdPdfExportConfig {
    pub page_size: String,
    pub orientation: String,
    pub margin_top_mm: f64,
    pub margin_bottom_mm: f64,
    pub margin_left_mm: f64,
    pub margin_right_mm: f64,
    pub scale: f64,
    pub print_backgrounds: bool,
    pub show_header_footer: bool,
    pub header_title: String,
    pub footer_text: String,
    pub embed_bookmarks: bool,
    pub pdf_title: String,
    pub pdf_author: String,
    pub headings: Vec<(String, u8)>,
}

fn page_dimensions_inches(page_size: &str, landscape: bool) -> (f64, f64) {
    let (w_mm, h_mm) = match page_size.trim().to_ascii_uppercase().as_str() {
        "A3" => (297.0, 420.0),
        "A5" => (148.0, 210.0),
        "LETTER" => (215.9, 279.4),
        _ => (210.0, 297.0), // A4
    };
    let (w, h) = if landscape {
        (h_mm, w_mm)
    } else {
        (w_mm, h_mm)
    };
    (w / 25.4, h / 25.4)
}

#[cfg(windows)]
fn wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub async fn render_html_to_pdf_bytes(
    app: &AppHandle,
    md_manager: &Arc<MarkdownManager>,
    export_lock: &Arc<tokio::sync::Mutex<()>>,
    html: String,
    cfg: MdPdfExportConfig,
) -> Result<Vec<u8>, String> {
    #[cfg(not(windows))]
    {
        let _ = (app, md_manager, export_lock, html, cfg);
        return Err("WebView2 PDF export is only supported on Windows".to_string());
    }

    #[cfg(windows)]
    {
        use webview2_com::Microsoft::Web::WebView2::Win32::{
            ICoreWebView2Environment6, ICoreWebView2_7, COREWEBVIEW2_PRINT_ORIENTATION_LANDSCAPE,
            COREWEBVIEW2_PRINT_ORIENTATION_PORTRAIT,
        };
        use webview2_com::PrintToPdfCompletedHandler;
        use windows_core::{Interface, PCWSTR};

        let _guard = export_lock.lock().await;
        let job_id = md_manager.register_print_job(html);
        let tmp_pdf = std::env::temp_dir().join(format!("rustpdf-md-export-{job_id}.pdf"));

        struct Cleanup {
            md_manager: Arc<MarkdownManager>,
            job_id: String,
            tmp_pdf: std::path::PathBuf,
        }
        impl Drop for Cleanup {
            fn drop(&mut self) {
                self.md_manager.remove_print_job(&self.job_id);
                let _ = std::fs::remove_file(&self.tmp_pdf);
            }
        }
        let _cleanup = Cleanup {
            md_manager: Arc::clone(md_manager),
            job_id: job_id.clone(),
            tmp_pdf: tmp_pdf.clone(),
        };

        let url: tauri::Url = format!("http://mdlocal.localhost/print/{job_id}")
            .parse()
            .map_err(|e| format!("Invalid internal print URL: {e}"))?;

        let (load_tx, load_rx) = tokio::sync::oneshot::channel::<()>();
        let load_tx_slot = std::sync::Mutex::new(Some(load_tx));

        let label = format!("md-print-{job_id}");
        let win = WebviewWindowBuilder::new(app, &label, WebviewUrl::External(url))
            .visible(false)
            .decorations(false)
            .skip_taskbar(true)
            .inner_size(900.0, 1200.0)
            .on_page_load(move |_webview, payload| {
                if matches!(payload.event(), tauri::webview::PageLoadEvent::Finished) {
                    if let Some(tx) = load_tx_slot.lock().unwrap().take() {
                        let _ = tx.send(());
                    }
                }
            })
            .build()
            .map_err(|e| format!("Failed to create hidden print WebView2: {e}"))?;

        let load_wait = tokio::time::timeout(Duration::from_secs(15), load_rx).await;
        if load_wait.is_err() {
            let _ = win.destroy();
            return Err("Timed out waiting for Markdown print page to load".to_string());
        }
        tokio::time::sleep(Duration::from_millis(160)).await;

        let (print_tx, print_rx) = tokio::sync::oneshot::channel::<Result<(), String>>();
        let tx_slot = Arc::new(std::sync::Mutex::new(Some(print_tx)));
        let tx_slot_cb = Arc::clone(&tx_slot);
        let cfg_clone = cfg.clone();
        let tmp_str = tmp_pdf.to_string_lossy().to_string();

        win.with_webview(move |wv| {
            let res: Result<(), String> = (|| {
                let core = unsafe { wv.controller().CoreWebView2() }
                    .map_err(|e| format!("CoreWebView2 error: {e}"))?;
                let core7: ICoreWebView2_7 = core
                    .cast()
                    .map_err(|e| format!("ICoreWebView2_7 not available: {e}"))?;
                let env6: ICoreWebView2Environment6 = wv
                    .environment()
                    .cast()
                    .map_err(|e| format!("ICoreWebView2Environment6 not available: {e}"))?;
                let settings = unsafe { env6.CreatePrintSettings() }
                    .map_err(|e| format!("CreatePrintSettings failed: {e}"))?;

                let landscape = cfg_clone.orientation.eq_ignore_ascii_case("landscape");
                let (w_in, h_in) = page_dimensions_inches(&cfg_clone.page_size, landscape);
                unsafe {
                    let _ = settings.SetOrientation(if landscape {
                        COREWEBVIEW2_PRINT_ORIENTATION_LANDSCAPE
                    } else {
                        COREWEBVIEW2_PRINT_ORIENTATION_PORTRAIT
                    });
                    let _ = settings.SetPageWidth(w_in);
                    let _ = settings.SetPageHeight(h_in);
                    let _ = settings.SetMarginTop((cfg_clone.margin_top_mm.max(0.0)) / 25.4);
                    let _ = settings.SetMarginBottom((cfg_clone.margin_bottom_mm.max(0.0)) / 25.4);
                    let _ = settings.SetMarginLeft((cfg_clone.margin_left_mm.max(0.0)) / 25.4);
                    let _ = settings.SetMarginRight((cfg_clone.margin_right_mm.max(0.0)) / 25.4);
                    let _ = settings.SetScaleFactor(cfg_clone.scale.clamp(0.1, 2.0));
                    let _ = settings.SetShouldPrintBackgrounds(cfg_clone.print_backgrounds);
                    let _ = settings.SetShouldPrintHeaderAndFooter(cfg_clone.show_header_footer);

                    if cfg_clone.show_header_footer {
                        if !cfg_clone.header_title.trim().is_empty() {
                            let hdr_w = wide_null(&cfg_clone.header_title);
                            let _ = settings.SetHeaderTitle(PCWSTR(hdr_w.as_ptr()));
                        }
                        if !cfg_clone.footer_text.trim().is_empty() {
                            let ftr_w = wide_null(&cfg_clone.footer_text);
                            let _ = settings.SetFooterUri(PCWSTR(ftr_w.as_ptr()));
                        }
                    }
                }

                let tx_handler = Arc::clone(&tx_slot_cb);
                let handler = PrintToPdfCompletedHandler::create(Box::new(move |err, ok| {
                    let outcome = match err {
                        Ok(()) if ok => Ok(()),
                        Ok(()) => Err("WebView2 PrintToPdf returned false".to_string()),
                        Err(e) => Err(format!("WebView2 PrintToPdf error: {e}")),
                    };
                    if let Some(tx) = tx_handler.lock().unwrap().take() {
                        let _ = tx.send(outcome);
                    }
                    Ok(())
                }));

                let out_w = wide_null(&tmp_str);
                unsafe {
                    core7
                        .PrintToPdf(PCWSTR(out_w.as_ptr()), &settings, &handler)
                        .map_err(|e| format!("PrintToPdf invocation failed: {e}"))?;
                }
                Ok(())
            })();

            if let Err(err_msg) = res {
                if let Some(tx) = tx_slot_cb.lock().unwrap().take() {
                    let _ = tx.send(Err(err_msg));
                }
            }
        })
        .map_err(|e| {
            let _ = win.destroy();
            format!("with_webview failed: {e}")
        })?;

        let print_res = tokio::time::timeout(Duration::from_secs(30), print_rx).await;
        let _ = win.destroy();

        match print_res {
            Ok(Ok(Ok(()))) => {}
            Ok(Ok(Err(e))) => return Err(e),
            Ok(Err(_)) => return Err("PrintToPdf completion channel dropped".to_string()),
            Err(_) => return Err("Timed out waiting for WebView2 PrintToPdf".to_string()),
        }

        let raw_bytes = std::fs::read(&tmp_pdf)
            .map_err(|e| format!("Failed to read rendered PDF output: {e}"))?;

        let need_enrich = cfg.embed_bookmarks
            || !cfg.pdf_title.trim().is_empty()
            || !cfg.pdf_author.trim().is_empty();
        if !need_enrich {
            return Ok(raw_bytes);
        }

        let final_bytes = tauri::async_runtime::spawn_blocking(move || {
            let headings_slice: &[(String, u8)] = if cfg.embed_bookmarks {
                &cfg.headings
            } else {
                &[]
            };
            match pdf_core::enrich_pdf_metadata_and_outlines(
                &raw_bytes,
                &cfg.pdf_title,
                &cfg.pdf_author,
                "RustPDF Markdown",
                headings_slice,
            ) {
                Ok(enriched) => enriched,
                Err(_) => raw_bytes,
            }
        })
        .await
        .map_err(|e| format!("PDF post-process join error: {e}"))?;

        Ok(final_bytes)
    }
}
