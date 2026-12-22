fn main() {
    println!("cargo:rerun-if-changed=icons/icon.ico");
    println!("cargo:rerun-if-env-changed=RUSTPDF_UPDATE_URL");
    if let Ok(url) = std::env::var("RUSTPDF_UPDATE_URL") {
        let allowed = url.starts_with("https://") || url.starts_with("http://127.0.0.1:");
        assert!(
            allowed && url.ends_with('/'),
            "RUSTPDF_UPDATE_URL must be an https:// folder address ending with '/', got {url:?}"
        );
    }
    tauri_build::build();
}
