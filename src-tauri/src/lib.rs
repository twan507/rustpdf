mod commands;
mod handoff;
mod idle;
mod markdown;
mod md_export;
mod single_instance;
#[cfg(test)]
mod test_dir;
#[cfg(test)]
mod test_site;
mod update_prompt;
mod update_service;
mod update_state;
mod updater;
mod window_ipc;

use commands::AppState;
use markdown::MarkdownManager;
use pdf_core::DocumentManager;
use single_instance::{ForwardState, SingleInstanceOutcome};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use tauri::{Emitter, Manager};
use window_ipc::WindowIpcState;

fn url_decode_component(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn build_mdlocal_response(status: u16, content_type: &str, body: Vec<u8>) -> http::Response<Vec<u8>> {
    http::Response::builder()
        .status(status)
        .header("Content-Type", content_type)
        .header("Access-Control-Allow-Origin", "*")
        .header("Cache-Control", "no-store")
        .body(body)
        .unwrap_or_else(|_| http::Response::new(Vec::new()))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    handoff::remember_startup_exe();
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(first) = raw_args.first().map(String::as_str) {
        if first == "--version" && raw_args.len() == 1 {
            println!("rustpdf {}", env!("CARGO_PKG_VERSION"));
            let _ = std::io::Write::flush(&mut std::io::stdout());
            return;
        }
        if first == "update-service" {
            // Reject any extra arguments so callers cannot pass paths, URLs, or flags.
            let code = if raw_args.len() == 1 {
                update_service::main_service()
            } else {
                2
            };
            std::process::exit(code);
        }
        if first == "update-prompt" {
            let code = if raw_args.len() == 1 {
                update_prompt::main_prompt()
            } else {
                2
            };
            std::process::exit(code);
        }
    }
    let cli = single_instance::parse_cli_args(&raw_args);

    let startup_files = Arc::new(Mutex::new(cli.files.clone()));
    let forward_state = Arc::new(Mutex::new(ForwardState::new(Arc::clone(&startup_files))));

    let (instance_guard, resumed) = if let Some(ref resume_path) = cli.resume_file {
        let outcome = handoff::take_over_checked(std::path::Path::new(resume_path), || {
            pdf_core::pdfium_ffi::with_pdfium(|_| Ok(())).is_ok()
        });
        match outcome {
            handoff::TakeResumeOutcome::Ready(r) => {
                let guard =
                    single_instance::acquire_primary_no_forward(Arc::clone(&forward_state));
                (guard, Some(r))
            }
            handoff::TakeResumeOutcome::Expired => {
                let guard =
                    single_instance::acquire_primary_no_forward(Arc::clone(&forward_state));
                (guard, None)
            }
            handoff::TakeResumeOutcome::Invalid => {
                std::process::exit(5);
            }
        }
    } else {
        match single_instance::acquire_or_forward(&cli, Arc::clone(&forward_state)) {
            SingleInstanceOutcome::Forwarded => return,
            SingleInstanceOutcome::Primary(guard) => (guard, None),
        }
    };

    let is_resuming = resumed.is_some();
    let (resume_place, resume_tabs) = match resumed {
        Some(r) => (
            r.window,
            Some(handoff::ResumeTabsPayload {
                tabs: r.tabs,
                active: r.active,
            }),
        ),
        None => (None, None),
    };

    let mut context = tauri::generate_context!();
    if is_resuming && !resume_place.as_ref().is_some_and(|p| p.foreground) {
        // WebView2 takes the keyboard as soon as it is created, even in a hidden window. The user is
        // working in another program, so leave the keyboard there.
        for window in &mut context.config_mut().app.windows {
            window.focus = false;
        }
    }

    let window_pos = cli.window_pos;
    let forward_state_for_setup = Arc::clone(&forward_state);
    let manager = Arc::new(DocumentManager::new());
    let md_manager = Arc::new(MarkdownManager::new());
    let md_export_lock = Arc::new(tokio::sync::Mutex::new(()));
    let window_ipc = Arc::new(WindowIpcState::new());

    let state = AppState {
        manager,
        md_manager,
        md_export_lock,
        startup_files,
        forward_state,
        window_ipc,
        detached_manifest: Mutex::new(cli.detach_manifest),
        compress_cancel: Arc::new(AtomicBool::new(false)),
        scan_clean_cancel: Arc::new(AtomicBool::new(false)),
        blank_pages_cancel: Arc::new(AtomicBool::new(false)),
        photo_scan_cancel: Arc::new(AtomicBool::new(false)),
        instance_guard: Mutex::new(instance_guard),
        handoff_in_progress: AtomicBool::new(false),
        resume_tabs: Mutex::new(resume_tabs),
        resume_place: Mutex::new(resume_place),
        window_shown: AtomicBool::new(false),
        deferred_startup_done: AtomicBool::new(false),
    };

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .register_uri_scheme_protocol("mdlocal", |ctx, req| {
            let state = ctx.app_handle().state::<AppState>();
            let uri = req.uri();
            let path = uri.path();
            if let Some(job_id) = path.strip_prefix("/print/") {
                let job_id = job_id.trim_matches('/');
                if let Some(html) = state.md_manager.get_print_job(job_id) {
                    return build_mdlocal_response(200, "text/html; charset=utf-8", html.into_bytes());
                }
                return build_mdlocal_response(404, "text/plain; charset=utf-8", b"Print job not found".to_vec());
            }
            if path == "/asset" {
                let mut doc_id = String::new();
                let mut rel_path = String::new();
                if let Some(query) = uri.query() {
                    for pair in query.split('&') {
                        if let Some((k, v)) = pair.split_once('=') {
                            let val = url_decode_component(v);
                            if k == "doc" {
                                doc_id = val;
                            } else if k == "path" {
                                rel_path = val;
                            }
                        }
                    }
                }
                if !doc_id.is_empty() && !rel_path.is_empty() {
                    if let Ok((bytes, mime)) = state.md_manager.resolve_asset_bytes(&doc_id, &rel_path) {
                        return build_mdlocal_response(200, mime, bytes);
                    }
                }
                return build_mdlocal_response(404, "text/plain; charset=utf-8", b"Asset not found".to_vec());
            }
            build_mdlocal_response(404, "text/plain; charset=utf-8", b"Not found".to_vec())
        })
        .manage(state)
        .manage(updater::UpdateService::new())
        .manage(update_prompt::PromptCtx::in_app(commands::app_data_dir()))
        .setup(move |app| {
            {
                let mut fs = forward_state_for_setup.lock().unwrap();
                fs.app_handle = Some(app.handle().clone());
            }
            if let Some(win) = app.get_webview_window("main") {
                let prefs = commands::load_user_preferences();
                commands::apply_win32_titlebar_theme(&win, prefs.theme == "dark");
                if !is_resuming {
                    if let Some((x, y)) = window_pos {
                        let _ = win.set_position(tauri::LogicalPosition::new(
                            (x - 160).max(20) as f64,
                            (y - 30).max(20) as f64,
                        ));
                    }
                }
                // The page asks for the window once it has something to show: showing it here would
                // flash an empty window and the start page before every file opened from Explorer.
                let fallback_handle = app.handle().clone();
                let wait = if is_resuming {
                    handoff::RESUME_SHOW_FALLBACK
                } else {
                    handoff::LAUNCH_SHOW_FALLBACK
                };
                let _ = std::thread::Builder::new()
                    .name("show-fallback".into())
                    .spawn(move || {
                        std::thread::sleep(wait);
                        handoff::show_main_window(&fallback_handle);
                    });
            }
            if !is_resuming {
                app.state::<AppState>()
                    .deferred_startup_done
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                let _ = std::thread::Builder::new()
                    .name("resume-cleanup".into())
                    .spawn(|| {
                        if let Some(dir) = handoff::resume_dir() {
                            handoff::cleanup_stale_resume_files(&dir, handoff::unix_now());
                        }
                        commands::cleanup_stale_detach_transfer_files(
                            &std::env::temp_dir(),
                            std::time::SystemTime::now(),
                        );
                    });
                updater::start(app.handle().clone());
                update_prompt::spawn_reminder(app.handle().clone());
            }
            Ok(())
        })
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::CloseRequested { api, .. } => {
                if window.label() == "main" {
                    let state = window.state::<AppState>();
                    let (pdf_count, pdf_dirty) = state.manager.open_summary();
                    let (md_count, md_dirty) = state.md_manager.open_summary();
                    if (pdf_dirty || md_dirty) || (pdf_count + md_count) >= 2 {
                        api.prevent_close();
                        let _ = window.emit("app-close-requested", ());
                    }
                } else if window.label() == update_prompt::WINDOW_LABEL {
                    update_prompt::snooze_current(window.app_handle());
                }
            }
            tauri::WindowEvent::Destroyed => {
                if window.label() == "main" {
                    window.app_handle().exit(0);
                }
            }
            tauri::WindowEvent::Moved(_) => {
                window_ipc::on_window_moved(window.app_handle(), window);
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            commands::force_exit_app,
            commands::get_startup_files,
            commands::detach_tab_to_new_window,
            commands::get_detached_startup_doc,
            commands::probe_tab_drop_target,
            commands::clear_tab_drop_preview,
            commands::transfer_tabs_to_peer_window,
            commands::take_pending_imported_tabs,
            commands::set_window_theme,
            commands::get_user_preferences,
            commands::set_user_preferences,
            updater::get_update_info,
            updater::check_for_update,
            updater::install_update,
            updater::set_auto_update,
            updater::set_update_reminders,
            updater::set_window_busy,
            idle::get_machine_idle,
            updater::get_auto_install_due,
            updater::take_update_notice,
            handoff::switch_to_new_version,
            handoff::get_resume_tabs,
            handoff::window_ready,
            update_prompt::prompt_info,
            update_prompt::prompt_update,
            update_prompt::prompt_ready,
            update_prompt::prompt_later,
            update_prompt::prompt_open_app,
            update_prompt::prompt_close,
            commands::open_pdf,
            commands::create_blank_pdf,
            commands::close_doc,
            commands::save_doc,
            commands::get_doc_info,
            commands::undo,
            commands::redo,
            commands::list_system_fonts,
            commands::render_page,
            commands::render_page_tile,
            commands::render_page_masked,
            commands::render_thumbnail,
            commands::extract_page_text,
            commands::search_doc,
            commands::search_smart,
            commands::get_bookmarks,
            commands::list_page_objects,
            commands::transform_object,
            commands::transform_objects_batch,
            commands::set_object_style,
            commands::set_object_style_ext,
            commands::set_shape_text,
            commands::delete_object,
            commands::delete_objects_batch,
            commands::reorder_object_z,
            commands::reorder_object_z_step,
            commands::align_objects,
            commands::duplicate_objects,
            commands::ungroup_form_object,
            commands::insert_image_object,
            commands::replace_image_object,
            commands::insert_rect_object,
            commands::insert_shape_object,
            commands::replace_text_object,
            commands::add_text_object,
            commands::crop_pages,
            commands::rotate_pages,
            commands::delete_pages,
            commands::insert_blank_page,
            commands::split_page_grid,
            commands::resize_pages,
            commands::organize_pages,
            commands::smart_auto_rotate,
            commands::split_pdf_to_folder,
            commands::extract_pages_to_file,
            commands::extract_pages_to_doc,
            commands::combine_pages_to_doc,
            commands::merge_files_to_doc,
            commands::probe_merge_input,
            commands::merge_input_thumb,
            commands::build_nup_to_file,
            commands::build_nup_to_doc,
            commands::build_booklet_to_file,
            commands::build_booklet_to_doc,
            commands::read_image_thumb_png,
            commands::apply_page_numbers,
            commands::apply_watermark,
            commands::get_recent_files,
            commands::remove_recent_file,
            commands::clear_recent_files,
            commands::get_page_text_map,
            commands::get_page_image_text_map,
            commands::list_printers,
            commands::print_doc,
            commands::export_pages_to_images,
            commands::export_doc_to_text,
            commands::get_doc_metadata,
            commands::set_doc_metadata,
            commands::set_doc_password,
            commands::list_page_annotations,
            commands::add_page_annotation,
            commands::update_page_annotation,
            commands::delete_page_annotation,
            commands::flatten_page_annotations,
            commands::audit_pdf_space,
            commands::compress_pdf,
            commands::compress_pdf_advanced,
            commands::cancel_compress_pdf,
            commands::detect_scanned_pages,
            commands::preview_scan_clean,
            commands::clean_scanned_pages,
            commands::cancel_clean_scanned_pages,
            commands::analyze_photo,
            commands::photo_display_jpeg,
            commands::preview_photo_scan,
            commands::photos_to_scan_pdf,
            commands::cancel_photos_to_scan_pdf,
            commands::clear_photo_scan_cache,
            commands::detect_blank_pages,
            commands::cancel_detect_blank_pages,
            commands::list_signing_certs,
            commands::sign_pdf,
            commands::verify_pdf_signatures,
            commands::restore_signed_revision,
            commands::apply_redactions,
            commands::save_doc_variant,
            commands::list_ocr_languages,
            commands::ocr_pages,
            commands::list_page_paragraphs,
            commands::replace_paragraph_text,
            commands::split_text_block,
            commands::join_text_blocks,
            commands::get_shell_preview_status,
            commands::set_shell_preview_registered,
            commands::get_default_pdf_status,
            commands::set_default_pdf_app,
            commands::open_markdown,
            commands::create_blank_markdown,
            commands::update_markdown_content,
            commands::save_markdown,
            commands::check_markdown_disk_changed,
            commands::reload_markdown,
            commands::close_markdown,
            commands::resolve_relative_doc_path,
            commands::open_external_url,
            commands::export_markdown_to_html,
            commands::export_markdown_to_pdf,
            commands::convert_markdown_to_pdf_tab,
        ])
        .build(context)
        .expect("error while building RustPDF");

    app.run(|_app_handle, event| {
        if matches!(event, tauri::RunEvent::Exit) {
            window_ipc::unregister_self();
        }
    });
}

#[cfg(test)]
mod tests {
    use pdf_core::types::PrintConfig;

    #[test]
    fn test_extended_print_config_backward_compat_and_full_serde() {
        // Legacy payload without extended print fields must deserialize with defaults
        let legacy_json = r#"{
            "printer_name": "Microsoft Print to PDF",
            "pages": [0, 1],
            "copies": 1,
            "fit_to_page": true,
            "output_file": null
        }"#;
        let legacy: PrintConfig = serde_json::from_str(legacy_json).expect("legacy PrintConfig");
        assert_eq!(legacy.scale_mode, "fit");
        assert_eq!(legacy.custom_scale_pct, 100.0);
        assert!(legacy.auto_center);
        assert_eq!(legacy.orientation, "auto");
        assert!(!legacy.grayscale);
        assert!(legacy.include_annotations);
        assert_eq!(legacy.nup_per_sheet, 1);
        assert_eq!(legacy.duplex, "simplex");

        // Extended print config payload
        let full_json = r#"{
            "printer_name": "HP LaserJet",
            "pages": [0, 1, 2, 3],
            "copies": 2,
            "fit_to_page": true,
            "output_file": null,
            "scale_mode": "custom",
            "custom_scale_pct": 85.0,
            "auto_center": false,
            "orientation": "landscape",
            "grayscale": true,
            "include_annotations": false,
            "nup_per_sheet": 4,
            "duplex": "long_edge"
        }"#;
        let full: PrintConfig = serde_json::from_str(full_json).expect("full PrintConfig");
        assert_eq!(full.scale_mode, "custom");
        assert_eq!(full.custom_scale_pct, 85.0);
        assert!(!full.auto_center);
        assert_eq!(full.orientation, "landscape");
        assert!(full.grayscale);
        assert!(!full.include_annotations);
        assert_eq!(full.nup_per_sheet, 4);
        assert_eq!(full.duplex, "long_edge");
    }

    #[test]
    fn test_photo_scan_options_serde_snake_case_roundtrip() {
        use pdf_core::types::{PhotoPageStyle, PhotoScanItem, PhotoScanOptions};
        let opts = PhotoScanOptions {
            style: PhotoPageStyle::Photo,
            keep_color: false,
            text_weight: -1,
        };
        let json = serde_json::to_string(&opts).expect("serialize PhotoScanOptions");
        assert!(json.contains("\"style\":\"photo\""), "got {json}");
        let parsed: PhotoScanOptions =
            serde_json::from_str(r#"{"style":"scan","keep_color":true,"text_weight":2}"#)
                .expect("deserialize PhotoScanOptions");
        assert_eq!(parsed.style, PhotoPageStyle::Scan);
        assert!(parsed.keep_color);
        assert_eq!(parsed.text_weight, 2);

        let item: PhotoScanItem = serde_json::from_str(
            r#"{"path":"a.jpg","quad":[[0,0],[1,0],[1,1],[0,1]],"rotate_quarter":1}"#,
        )
        .expect("deserialize PhotoScanItem");
        assert_eq!(item.rotate_quarter, 1);
    }

    #[test]
    fn test_combine_page_serde_roundtrip() {
        use pdf_core::types::CombinePage;
        let p: CombinePage =
            serde_json::from_str(r#"{"doc_id":"d1","page_index":3,"rotate_delta":1}"#)
                .expect("deserialize CombinePage");
        assert_eq!(p.doc_id, "d1");
        assert_eq!(p.page_index, 3);
        assert_eq!(p.rotate_delta, 1);
        let p_default: CombinePage =
            serde_json::from_str(r#"{"doc_id":"d2","page_index":0}"#)
                .expect("deserialize CombinePage default rotate_delta");
        assert_eq!(p_default.rotate_delta, 0);
    }

    #[test]
    fn test_default_pdf_app_status_serde_roundtrip() {
        use pdf_core::types::DefaultPdfAppStatus;
        let st = DefaultPdfAppStatus {
            is_default: true,
            registered: true,
            current_prog_id: "RustPDF.Document".to_string(),
            opened_system_settings: false,
        };
        let json = serde_json::to_string(&st).expect("serialize DefaultPdfAppStatus");
        let parsed: DefaultPdfAppStatus =
            serde_json::from_str(&json).expect("deserialize DefaultPdfAppStatus");
        assert!(parsed.is_default);
        assert!(parsed.registered);
        assert_eq!(parsed.current_prog_id, "RustPDF.Document");
        assert!(!parsed.opened_system_settings);
    }

    #[test]
    fn test_user_preferences_defaults_normalize_and_roundtrip() {
        use super::commands;
        let dir = std::env::temp_dir().join(format!(
            "rustpdf-prefs-test-{}",
            std::process::id()
        ));
        let path = dir.join("preferences.json");
        let _ = std::fs::remove_dir_all(&dir);

        // Missing file -> None, default is Light + English
        assert!(commands::load_user_preferences_from_path(&path).is_none());
        let def = commands::UserPreferences::default();
        assert_eq!(def.theme, "light");
        assert_eq!(def.lang, "en");

        // Save Dark + Vietnamese and reload
        let saved = commands::UserPreferences {
            theme: "DARK".to_string(),
            lang: "VI".to_string(),
            auto_update: false,
            update_reminders: false,
        };
        commands::save_user_preferences_to_path(&path, &saved).expect("save prefs");
        let loaded = commands::load_user_preferences_from_path(&path).expect("reload prefs");
        assert_eq!(loaded.theme, "dark");
        assert_eq!(loaded.lang, "vi");
        assert!(!loaded.auto_update);
        assert!(!loaded.update_reminders);

        // Files written before auto-update and update-reminders existed keep both on
        std::fs::write(&path, r#"{"theme":"dark","lang":"vi"}"#).expect("write old prefs");
        let old = commands::load_user_preferences_from_path(&path).expect("reload old prefs");
        assert!(old.auto_update);
        assert!(old.update_reminders);

        // Invalid values normalize safely back to defaults (light + en)
        let invalid = commands::UserPreferences {
            theme: "sepia".to_string(),
            lang: "fr".to_string(),
            auto_update: true,
            update_reminders: true,
        };
        commands::save_user_preferences_to_path(&path, &invalid).expect("save invalid");
        let norm = commands::load_user_preferences_from_path(&path).expect("reload normalized");
        assert_eq!(norm.theme, "light");
        assert_eq!(norm.lang, "en");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_parse_cli_args_variants() {
        use super::single_instance::parse_cli_args;

        let dir = std::env::temp_dir().join(format!("rustpdf-cli-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");

        let pdf1 = dir.join("alpha.pdf");
        let pdf2 = dir.join("BETA.PDF");
        let md1 = dir.join("readme.md");
        let md2 = dir.join("NOTES.MARKDOWN");
        let txt = dir.join("notes.txt");
        std::fs::write(&pdf1, b"%PDF-1.4\n").expect("write pdf1");
        std::fs::write(&pdf2, b"%PDF-1.4\n").expect("write pdf2");
        std::fs::write(&md1, b"# Hi\n").expect("write md1");
        std::fs::write(&md2, b"# Notes\n").expect("write md2");
        std::fs::write(&txt, b"hello").expect("write txt");

        let p1 = pdf1.to_string_lossy().to_string();
        let p2 = pdf2.to_string_lossy().to_string();
        let pm1 = md1.to_string_lossy().to_string();
        let pm2 = md2.to_string_lossy().to_string();
        let pt = txt.to_string_lossy().to_string();
        let missing = dir.join("missing.pdf").to_string_lossy().to_string();

        // Supported files (.pdf, .md, .markdown) are kept; non-supported (.txt) and missing are ignored
        let normal = parse_cli_args(&[
            p1.clone(),
            pt,
            missing,
            pm1.clone(),
            p2.clone(),
            pm2.clone(),
        ]);
        assert!(!normal.new_window);
        assert_eq!(normal.window_pos, None);
        assert_eq!(normal.detach_manifest, None);
        assert_eq!(normal.files, vec![p1.clone(), pm1, p2.clone(), pm2]);

        // --new-window --window-pos 300,200
        let torn = parse_cli_args(&[
            "--new-window".to_string(),
            "--window-pos".to_string(),
            "300,200".to_string(),
            p1.clone(),
        ]);
        assert!(torn.new_window);
        assert_eq!(torn.window_pos, Some((300, 200)));
        assert_eq!(torn.detach_manifest, None);
        assert_eq!(torn.files, vec![p1]);

        // --detach-manifest
        let manifest_path = dir.join("detach.json").to_string_lossy().to_string();
        let detached = parse_cli_args(&[
            "--new-window".to_string(),
            "--window-pos=120,80".to_string(),
            "--detach-manifest".to_string(),
            manifest_path.clone(),
        ]);
        assert!(detached.new_window);
        assert_eq!(detached.window_pos, Some((120, 80)));
        assert_eq!(detached.detach_manifest, Some(manifest_path));
        assert_eq!(detached.resume_file, None);
        assert!(detached.files.is_empty());

        // --resume <path> and --resume=<path>
        let resume_path = dir.join("resume-1.json").to_string_lossy().to_string();
        let resumed_space = parse_cli_args(&["--resume".to_string(), resume_path.clone()]);
        assert_eq!(resumed_space.resume_file, Some(resume_path.clone()));
        assert!(resumed_space.files.is_empty());

        let resumed_eq = parse_cli_args(&[format!("--resume={resume_path}")]);
        assert_eq!(resumed_eq.resume_file, Some(resume_path));
        assert!(resumed_eq.files.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn test_named_pipe_forwarding_roundtrip_and_ok_ack() {
        use super::single_instance::win32;

        let pipe_name = format!("\\\\.\\pipe\\RustPDF_TestPipe_{}", std::process::id());
        let pipe = win32::create_pipe_instance(&pipe_name);
        assert!(
            pipe != 0 && pipe != win32::INVALID_HANDLE_VALUE,
            "failed to create test named pipe"
        );

        let server = std::thread::spawn(move || win32::accept_and_read_one(pipe));

        let expected = vec![
            r"C:\Docs\plan-a.pdf".to_string(),
            r"D:\Drawings\bản vẽ 01.pdf".to_string(),
        ];
        let ok = win32::send_files_to_pipe(&pipe_name, &expected, 10, 50);
        assert!(ok, "client should receive OK ack from test pipe server");

        let received = server
            .join()
            .expect("pipe server thread panicked")
            .expect("pipe server should decode file list");
        assert_eq!(received, expected);
    }

    #[test]
    fn test_document_manager_detach_snapshot_roundtrip() {
        use pdf_core::DocumentManager;

        let dir = std::env::temp_dir().join(format!("rustpdf-detach-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let saved_path = dir.join("source.pdf").to_string_lossy().to_string();

        let mgr = DocumentManager::new();
        let created = mgr.create_blank_pdf(595.28, 841.89).expect("create blank");
        let saved = mgr
            .save_doc(&created.doc_id, Some(&saved_path))
            .expect("save source pdf");
        assert!(!saved.dirty);
        assert_eq!(saved.file_name, "source.pdf");
        assert_eq!(saved.file_path.as_deref(), Some(saved_path.as_str()));

        // Mutate document so dirty becomes true
        let edited = mgr
            .add_text_object(
                &created.doc_id,
                0,
                "Detached dirty content",
                0.15,
                0.2,
                "Arial",
                false,
                false,
                14.0,
                [0, 0, 0, 255],
            )
            .expect("add text");
        assert!(edited.dirty);

        let snapshot = mgr
            .export_session_snapshot(&created.doc_id)
            .expect("export snapshot");
        assert!(snapshot.dirty);
        assert_eq!(snapshot.file_name, "source.pdf");
        assert_eq!(snapshot.file_path.as_deref(), Some(saved_path.as_str()));
        assert!(!snapshot.bytes.is_empty());

        let mgr2 = DocumentManager::new();
        let reopened = mgr2
            .open_detached_bytes(
                snapshot.bytes,
                snapshot.file_name,
                snapshot.file_path,
                snapshot.dirty,
                snapshot.password,
            )
            .expect("open detached bytes");
        assert!(reopened.dirty);
        assert_eq!(reopened.file_name, "source.pdf");
        assert_eq!(reopened.file_path.as_deref(), Some(saved_path.as_str()));
        assert_eq!(reopened.page_count, 1);

        let extracted = mgr2
            .extract_page_text(&reopened.doc_id, 0)
            .expect("extract text");
        assert!(extracted.contains("Detached dirty content"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn test_window_peer_ipc_import_and_dock_preview_roundtrip() {
        use crate::window_ipc::{win32_ipc, TransferredTabSpec, WindowPeerMessage};
        use crate::single_instance::win32::{create_pipe_instance, INVALID_HANDLE_VALUE};

        let pipe_name = format!(
            "\\\\.\\pipe\\RustPDF_WinIpcTest_{}",
            std::process::id()
        );
        let p_srv = pipe_name.clone();
        let (tx, rx) = std::sync::mpsc::channel();

        let srv = std::thread::spawn(move || {
            let mut got = Vec::new();
            for _ in 0..2 {
                let h = create_pipe_instance(&p_srv);
                assert!(h != INVALID_HANDLE_VALUE && h != 0);
                let _ = tx.send(());
                if let Some(m) = win32_ipc::accept_one_peer_message(h) {
                    got.push(m);
                }
            }
            got
        });

        let _ = rx.recv();
        win32_ipc::send_peer_message(
            &pipe_name,
            &WindowPeerMessage::DockPreview {
                active: true,
                tab_count: 2,
            },
        )
        .expect("send dock preview");

        let _ = rx.recv();
        win32_ipc::send_peer_message(
            &pipe_name,
            &WindowPeerMessage::ImportTabs {
                tabs: vec![TransferredTabSpec {
                    temp_pdf: None,
                    file_path: Some("C:\\Temp\\MergeMe.pdf".to_string()),
                    file_name: "MergeMe.pdf".to_string(),
                    dirty: false,
                    password: None,
                    current_page: 2,
                    zoom: 1.25,
                }],
            },
        )
        .expect("send import tabs");

        let received = srv.join().expect("server thread");
        assert_eq!(received.len(), 2);
        match &received[0] {
            WindowPeerMessage::DockPreview { active, tab_count } => {
                assert!(*active);
                assert_eq!(*tab_count, 2);
            }
            other => panic!("Expected DockPreview, got {other:?}"),
        }
        match &received[1] {
            WindowPeerMessage::ImportTabs { tabs } => {
                assert_eq!(tabs.len(), 1);
                assert_eq!(tabs[0].file_name, "MergeMe.pdf");
                assert_eq!(tabs[0].current_page, 2);
            }
            other => panic!("Expected ImportTabs, got {other:?}"),
        }
    }
}
