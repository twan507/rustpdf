//! Runs in its own process: other tests hold the global PDFium lock for many seconds.

use pdf_core::DocumentManager;
use std::sync::{mpsc, Arc};
use std::time::Duration;

#[test]
fn undo_redo_while_rendering_does_not_deadlock() {
    let (done_tx, done_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mgr = Arc::new(DocumentManager::new());
        let id = mgr.create_blank_pdf(300.0, 300.0).expect("blank").doc_id;
        mgr.rotate_pages(&id, &[0], 1).expect("edit");
        let renderers: Vec<_> = (0..3)
            .map(|_| {
                let (mgr, id) = (Arc::clone(&mgr), id.clone());
                std::thread::spawn(move || {
                    for _ in 0..400 {
                        let _ = mgr.render_page_bmp(&id, 0, 0.1);
                    }
                })
            })
            .collect();
        for _ in 0..400 {
            mgr.undo(&id).expect("undo");
            mgr.redo(&id).expect("redo");
        }
        for r in renderers {
            r.join().expect("renderer");
        }
        let _ = done_tx.send(());
    });
    done_rx
        .recv_timeout(Duration::from_secs(60))
        .expect("undo/redo and rendering are stuck waiting for each other");
}
