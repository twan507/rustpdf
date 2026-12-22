use std::process::Command;

#[test]
fn version_flag_prints_package_version_and_exits_zero() {
    let exe = env!("CARGO_BIN_EXE_rustpdf");
    let out = Command::new(exe)
        .arg("--version")
        .output()
        .expect("run rustpdf --version");
    assert!(
        out.status.success(),
        "expected exit 0, got {:?}, stderr: {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(stdout.trim(), format!("rustpdf {}", env!("CARGO_PKG_VERSION")));
}

#[test]
fn update_service_without_url_exits_zero_without_creating_dir() {
    if option_env!("RUSTPDF_UPDATE_URL").is_some() {
        return;
    }
    let exe = env!("CARGO_BIN_EXE_rustpdf");
    let fake_pd = std::env::temp_dir()
        .join(format!("rustpdf-cli-pd-{}", uuid::Uuid::new_v4()));
    let target = fake_pd.join("RustPDF");
    assert!(!fake_pd.exists());

    let out = Command::new(exe)
        .arg("update-service")
        .env("ProgramData", &fake_pd)
        .output()
        .expect("run rustpdf update-service");
    assert!(
        out.status.success(),
        "expected exit 0, got {:?}, stderr: {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!target.exists(), "must not create ProgramData\\RustPDF");
    assert!(!fake_pd.exists(), "must not touch ProgramData");
}

#[test]
fn update_service_rejects_extra_arguments() {
    let exe = env!("CARGO_BIN_EXE_rustpdf");
    let fake_pd = std::env::temp_dir()
        .join(format!("rustpdf-cli-args-{}", uuid::Uuid::new_v4()));
    let out = Command::new(exe)
        .args(["update-service", "--url", "https://example.invalid/"])
        .env("ProgramData", &fake_pd)
        .output()
        .expect("run rustpdf update-service with extra args");
    assert_eq!(out.status.code(), Some(2));
    assert!(!fake_pd.exists());
}

#[test]
fn update_prompt_without_url_exits_zero_without_creating_appdata() {
    if option_env!("RUSTPDF_UPDATE_URL").is_some() {
        return;
    }
    let exe = env!("CARGO_BIN_EXE_rustpdf");
    let fake_ad = std::env::temp_dir()
        .join(format!("rustpdf-cli-ad-{}", uuid::Uuid::new_v4()));
    assert!(!fake_ad.exists());

    let out = Command::new(exe)
        .arg("update-prompt")
        .env("APPDATA", &fake_ad)
        .output()
        .expect("run rustpdf update-prompt");
    assert!(
        out.status.success(),
        "expected exit 0, got {:?}, stderr: {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!fake_ad.exists(), "must not touch APPDATA");
}

#[test]
fn update_prompt_rejects_extra_arguments() {
    let exe = env!("CARGO_BIN_EXE_rustpdf");
    let out = Command::new(exe)
        .args(["update-prompt", "--unexpected"])
        .output()
        .expect("run rustpdf update-prompt with extra args");
    assert_eq!(out.status.code(), Some(2));
}
