//! Runs in its own process: nothing else may have kept Windows COM alive before this test.
#![cfg(windows)]

use std::ffi::c_void;
use std::sync::mpsc;

#[link(name = "ole32")]
extern "system" {
    fn CoInitializeEx(reserved: *mut c_void, flags: u32) -> i32;
    fn CoUninitialize();
}

/// A printer driver may start and stop COM on its own thread. OCR objects created in between
/// must stay usable afterwards; without a lasting COM reference this dies with 0xc0000005.
#[test]
fn windows_ocr_survives_another_thread_shutting_com_down() {
    const COINIT_MULTITHREADED: u32 = 0;
    let (ready_tx, ready_rx) = mpsc::channel();
    let (stop_tx, stop_rx) = mpsc::channel::<()>();
    let driver = std::thread::spawn(move || unsafe {
        assert!(CoInitializeEx(std::ptr::null_mut(), COINIT_MULTITHREADED) >= 0);
        ready_tx.send(()).unwrap();
        stop_rx.recv().unwrap();
        CoUninitialize();
    });

    ready_rx.recv().unwrap();
    let manager = pdf_core::DocumentManager::new();
    let before = manager.list_ocr_languages().unwrap().len();
    stop_tx.send(()).unwrap();
    driver.join().unwrap();

    for _ in 0..20 {
        assert_eq!(manager.list_ocr_languages().unwrap().len(), before);
    }
}
