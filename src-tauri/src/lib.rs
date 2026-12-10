mod commands;

use commands::AppState;
use pdf_core::DocumentManager;
use std::path::Path;
use std::sync::{Arc, Mutex};
use tauri::{Emitter, Manager};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let startup_files: Vec<String> = std::env::args()
        .skip(1)
        .filter(|arg| {
            let p = Path::new(arg);
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.eq_ignore_ascii_case("pdf"))
                    .unwrap_or(false)
        })
        .collect();

    let state = AppState {
        manager: Arc::new(DocumentManager::new()),
        startup_files: Mutex::new(startup_files),
    };

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(state)
        .setup(|app| {
            if let Some(win) = app.get_webview_window("main") {
                let prefs = commands::load_user_preferences();
                commands::apply_win32_titlebar_theme(&win, prefs.theme == "dark");
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let state = window.state::<AppState>();
                let (count, any_dirty) = state.manager.open_summary();
                if any_dirty || count >= 2 {
                    api.prevent_close();
                    let _ = window.emit("app-close-requested", ());
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::force_exit_app,
            commands::get_startup_files,
            commands::set_window_theme,
            commands::get_user_preferences,
            commands::set_user_preferences,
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
            commands::render_thumbnail,
            commands::extract_page_text,
            commands::search_doc,
            commands::get_bookmarks,
            commands::list_page_objects,
            commands::transform_object,
            commands::set_object_style,
            commands::set_shape_text,
            commands::delete_object,
            commands::reorder_object_z,
            commands::insert_image_object,
            commands::insert_rect_object,
            commands::replace_text_object,
            commands::add_text_object,
            commands::crop_pages,
            commands::rotate_pages,
            commands::split_page_grid,
            commands::resize_pages,
            commands::organize_pages,
            commands::smart_auto_rotate,
            commands::split_pdf_to_folder,
            commands::extract_pages_to_file,
            commands::merge_files_to_pdf,
            commands::build_nup_to_file,
            commands::build_booklet_to_file,
            commands::apply_page_numbers,
            commands::apply_watermark,
            commands::get_recent_files,
            commands::remove_recent_file,
            commands::clear_recent_files,
            commands::get_page_text_map,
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
            commands::compress_pdf,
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
            commands::get_shell_preview_status,
            commands::set_shell_preview_registered,
            commands::get_default_pdf_status,
            commands::set_default_pdf_app,
        ])
        .run(tauri::generate_context!())
        .expect("error while running RustPDF");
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
        };
        commands::save_user_preferences_to_path(&path, &saved).expect("save prefs");
        let loaded = commands::load_user_preferences_from_path(&path).expect("reload prefs");
        assert_eq!(loaded.theme, "dark");
        assert_eq!(loaded.lang, "vi");

        // Invalid values normalize safely back to defaults (light + en)
        let invalid = commands::UserPreferences {
            theme: "sepia".to_string(),
            lang: "fr".to_string(),
        };
        commands::save_user_preferences_to_path(&path, &invalid).expect("save invalid");
        let norm = commands::load_user_preferences_from_path(&path).expect("reload normalized");
        assert_eq!(norm.theme, "light");
        assert_eq!(norm.lang, "en");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
