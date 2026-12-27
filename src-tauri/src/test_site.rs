//! Minimal local HTTP server on `127.0.0.1` for updater and update-service tests.

use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

pub type Routes = Arc<Mutex<HashMap<String, (u16, String, Vec<u8>)>>>;
pub type Handler = Arc<dyn Fn(&mut TcpStream, &AtomicBool) + Send + Sync>;
pub type Handlers = Arc<Mutex<HashMap<String, Handler>>>;

/// Minimal static HTTP server on 127.0.0.1: path -> (status, extra header line, body).
pub struct Site {
    pub url: String,
    pub routes: Routes,
    handlers: Handlers,
    hits: Arc<Mutex<Vec<String>>>,
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Site {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let url = format!("http://{addr}/");
        let routes: Routes = Arc::default();
        let handlers: Handlers = Arc::default();
        let hits: Arc<Mutex<Vec<String>>> = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (r, hd, h, s) = (
            Arc::clone(&routes),
            Arc::clone(&handlers),
            Arc::clone(&hits),
            Arc::clone(&stop),
        );
        let thread = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if s.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(stream) = stream else { break };
                let (r, hd, h, s) = (
                    Arc::clone(&r),
                    Arc::clone(&hd),
                    Arc::clone(&h),
                    Arc::clone(&s),
                );
                std::thread::spawn(move || {
                    let mut stream = stream;
                    let _ = stream.set_nodelay(true);
                    let Ok(clone) = stream.try_clone() else {
                        return;
                    };
                    let mut reader = BufReader::new(clone);
                    let mut first = String::new();
                    let _ = reader.read_line(&mut first);
                    let mut line = String::new();
                    while reader.read_line(&mut line).unwrap_or(0) > 2 {
                        line.clear();
                    }
                    if first.is_empty() {
                        return;
                    }
                    let path = first.split(' ').nth(1).unwrap_or("/").to_string();
                    h.lock().unwrap().push(path.clone());
                    let custom = hd.lock().unwrap().get(&path).cloned();
                    if let Some(handler) = custom {
                        handler(&mut stream, &s);
                        return;
                    }
                    let (code, extra, body) = r
                        .lock()
                        .unwrap()
                        .get(&path)
                        .cloned()
                        .unwrap_or((404, String::new(), Vec::new()));
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(&body);
                });
            }
        });
        Site {
            url,
            routes,
            handlers,
            hits,
            addr,
            stop,
            thread: Some(thread),
        }
    }

    pub fn put(&self, path: &str, body: &[u8]) {
        self.handlers.lock().unwrap().remove(path);
        self.routes
            .lock()
            .unwrap()
            .insert(path.into(), (200, String::new(), body.to_vec()));
    }

    pub fn put_handler<F>(&self, path: &str, f: F)
    where
        F: Fn(&mut TcpStream, &AtomicBool) + Send + Sync + 'static,
    {
        self.handlers
            .lock()
            .unwrap()
            .insert(path.into(), Arc::new(f));
    }

    /// Publishes an installer and points `status.json` at it.
    pub fn publish(&self, version: &str, body: &[u8]) -> String {
        self.publish_at("/status.json", version, body, None)
    }

    pub fn publish_with_urgent(
        &self,
        version: &str,
        body: &[u8],
        urgent_before: Option<&str>,
    ) -> String {
        self.publish_at("/status.json", version, body, urgent_before)
    }

    pub fn publish_trial(
        &self,
        version: &str,
        body: &[u8],
        urgent_before: Option<&str>,
    ) -> String {
        self.publish_at("/status-thu.json", version, body, urgent_before)
    }

    pub fn publish_at(
        &self,
        status_path: &str,
        version: &str,
        body: &[u8],
        urgent_before: Option<&str>,
    ) -> String {
        let file = format!("RustPDF_{version}_x64-setup.exe");
        self.put(&format!("/{file}"), body);
        self.put(
            status_path,
            &status_json_with_urgent(version, &file, &sha(body), body.len(), urgent_before),
        );
        file
    }

    pub fn hits(&self) -> Vec<String> {
        self.hits.lock().unwrap().clone()
    }

    /// Stops accepting connections and closes the listening socket.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        if !self.stop.swap(true, Ordering::SeqCst) {
            let _ = TcpStream::connect(self.addr);
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for Site {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn sha(body: &[u8]) -> String {
    Sha256::digest(body)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub fn status_json(version: &str, file: &str, sha256: &str, size: usize) -> Vec<u8> {
    status_json_with_urgent(version, file, sha256, size, None)
}

pub fn status_json_with_urgent(
    version: &str,
    file: &str,
    sha256: &str,
    size: usize,
    urgent_before: Option<&str>,
) -> Vec<u8> {
    match urgent_before {
        Some(u) => format!(
            r#"{{"active": true, "app": {{"version": "{version}", "file": "{file}", "sha256": "{sha256}", "size": {size}, "urgent_before": "{u}"}}}}"#
        )
        .into_bytes(),
        None => format!(
            r#"{{"active": true, "app": {{"version": "{version}", "file": "{file}", "sha256": "{sha256}", "size": {size}}}}}"#
        )
        .into_bytes(),
    }
}
