use pdf_core::search::{fold_query, fold_text_with_map};
use pdf_core::types::{DocSearchResult, SearchMatch};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MdDocInfo {
    pub doc_id: String,
    pub file_path: Option<String>,
    pub file_name: String,
    pub content: String,
    pub dirty: bool,
    pub revision: u64,
    pub disk_mtime_ms: Option<u64>,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MdDiskChangeInfo {
    pub changed: bool,
    pub disk_mtime_ms: Option<u64>,
}

struct MdSession {
    doc_id: String,
    file_path: Option<String>,
    file_name: String,
    base_dir: Option<PathBuf>,
    content: String,
    dirty: bool,
    revision: u64,
    disk_mtime_ms: Option<u64>,
    size_bytes: u64,
    use_crlf: bool,
}

impl MdSession {
    fn to_info(&self) -> MdDocInfo {
        MdDocInfo {
            doc_id: self.doc_id.clone(),
            file_path: self.file_path.clone(),
            file_name: self.file_name.clone(),
            content: self.content.clone(),
            dirty: self.dirty,
            revision: self.revision,
            disk_mtime_ms: self.disk_mtime_ms,
            size_bytes: self.size_bytes,
        }
    }
}

pub struct MarkdownManager {
    sessions: Mutex<HashMap<String, MdSession>>,
    print_jobs: Mutex<HashMap<String, String>>,
}

fn read_mtime_ms_and_size(path: &Path) -> (Option<u64>, u64) {
    match std::fs::metadata(path) {
        Ok(meta) => {
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64);
            (mtime, meta.len())
        }
        Err(_) => (None, 0),
    }
}

fn strip_win_verbatim_prefix(p: PathBuf) -> String {
    let s = p.to_string_lossy().to_string();
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
}

fn normalize_markdown_bytes(bytes: &[u8]) -> Result<(String, bool), String> {
    let raw = String::from_utf8(bytes.to_vec())
        .map_err(|e| format!("Markdown file is not valid UTF-8: {e}"))?;
    let stripped = raw.strip_prefix('\u{FEFF}').unwrap_or(&raw);
    let use_crlf = stripped.contains("\r\n");
    let normalized = if use_crlf {
        stripped.replace("\r\n", "\n")
    } else {
        stripped.to_string()
    };
    Ok((normalized, use_crlf))
}

fn sanitize_rel_subpath(rel: &str) -> Result<PathBuf, String> {
    let trimmed = rel.trim();
    if trimmed.is_empty() {
        return Err("Empty relative path".to_string());
    }
    let clean = trimmed
        .split(['?', '#'])
        .next()
        .unwrap_or(trimmed)
        .trim();
    if clean.is_empty() {
        return Err("Empty relative path".to_string());
    }
    let p = Path::new(clean);
    if p.is_absolute() {
        return Err("Absolute asset/link paths are not allowed".to_string());
    }
    for comp in p.components() {
        if matches!(comp, Component::Prefix(_) | Component::RootDir) {
            return Err("Invalid path prefix".to_string());
        }
    }
    Ok(p.to_path_buf())
}

fn image_mime_for_ext(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" | "jfif" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "svg" => Some("image/svg+xml"),
        "bmp" => Some("image/bmp"),
        "ico" => Some("image/x-icon"),
        "avif" => Some("image/avif"),
        _ => None,
    }
}

impl MarkdownManager {
    pub fn new() -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            print_jobs: Mutex::new(HashMap::new()),
        }
    }

    pub fn open_markdown(&self, path: &str) -> Result<MdDocInfo, String> {
        let p = Path::new(path);
        if !p.is_file() {
            return Err(format!("Markdown file not found: {path}"));
        }
        let bytes = std::fs::read(p).map_err(|e| format!("Failed to read Markdown file: {e}"))?;
        let (content, use_crlf) = normalize_markdown_bytes(&bytes)?;
        let (disk_mtime_ms, size_bytes) = read_mtime_ms_and_size(p);
        let canonical = p
            .canonicalize()
            .map(strip_win_verbatim_prefix)
            .unwrap_or_else(|_| path.to_string());
        let file_name = p
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "Untitled.md".to_string());
        let base_dir = PathBuf::from(&canonical).parent().map(Path::to_path_buf);
        let doc_id = format!("md-{}", Uuid::new_v4());

        let session = MdSession {
            doc_id: doc_id.clone(),
            file_path: Some(canonical),
            file_name,
            base_dir,
            content,
            dirty: false,
            revision: 1,
            disk_mtime_ms,
            size_bytes,
            use_crlf,
        };
        let info = session.to_info();
        self.sessions.lock().unwrap().insert(doc_id, session);
        Ok(info)
    }

    pub fn create_blank_markdown(&self) -> MdDocInfo {
        let doc_id = format!("md-{}", Uuid::new_v4());
        let session = MdSession {
            doc_id: doc_id.clone(),
            file_path: None,
            file_name: "Untitled.md".to_string(),
            base_dir: None,
            content: "# Untitled\n\n".to_string(),
            dirty: false,
            revision: 1,
            disk_mtime_ms: None,
            size_bytes: 0,
            use_crlf: cfg!(windows),
        };
        let info = session.to_info();
        self.sessions.lock().unwrap().insert(doc_id, session);
        info
    }

    pub fn update_content(&self, doc_id: &str, content: String, dirty: bool) -> Result<(), String> {
        let mut guard = self.sessions.lock().unwrap();
        let s = guard
            .get_mut(doc_id)
            .ok_or_else(|| format!("Markdown session not found: {doc_id}"))?;
        s.content = content;
        s.dirty = dirty;
        s.revision += 1;
        Ok(())
    }

    pub fn save_markdown(
        &self,
        doc_id: &str,
        content: String,
        target_path: Option<&str>,
    ) -> Result<MdDocInfo, String> {
        let (out_path_str, use_crlf) = {
            let guard = self.sessions.lock().unwrap();
            let s = guard
                .get(doc_id)
                .ok_or_else(|| format!("Markdown session not found: {doc_id}"))?;
            let path = target_path
                .map(|p| p.to_string())
                .or_else(|| s.file_path.clone())
                .ok_or_else(|| "No target file path specified for saving Markdown".to_string())?;
            (path, s.use_crlf)
        };

        let out_path = PathBuf::from(&out_path_str);
        if let Some(parent) = out_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("Failed to create parent directory: {e}"))?;
            }
        }

        let normalized_lf = content.replace("\r\n", "\n");
        let to_write = if use_crlf {
            normalized_lf.replace('\n', "\r\n")
        } else {
            normalized_lf.clone()
        };

        // Atomic write via sibling temp file
        let tmp_path = out_path.with_file_name(format!(
            ".{}.tmp-{}",
            out_path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "markdown.md".to_string()),
            Uuid::new_v4()
        ));
        if std::fs::write(&tmp_path, to_write.as_bytes()).is_ok() {
            if std::fs::rename(&tmp_path, &out_path).is_err() {
                let _ = std::fs::remove_file(&tmp_path);
                std::fs::write(&out_path, to_write.as_bytes())
                    .map_err(|e| format!("Failed to save Markdown file: {e}"))?;
            }
        } else {
            std::fs::write(&out_path, to_write.as_bytes())
                .map_err(|e| format!("Failed to save Markdown file: {e}"))?;
        }

        let (disk_mtime_ms, size_bytes) = read_mtime_ms_and_size(&out_path);
        let canonical = out_path
            .canonicalize()
            .map(strip_win_verbatim_prefix)
            .unwrap_or(out_path_str);
        let file_name = out_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "Untitled.md".to_string());
        let base_dir = PathBuf::from(&canonical).parent().map(Path::to_path_buf);

        let mut guard = self.sessions.lock().unwrap();
        let s = guard
            .get_mut(doc_id)
            .ok_or_else(|| format!("Markdown session not found: {doc_id}"))?;
        s.content = normalized_lf;
        s.file_path = Some(canonical);
        s.file_name = file_name;
        s.base_dir = base_dir;
        s.dirty = false;
        s.revision += 1;
        s.disk_mtime_ms = disk_mtime_ms;
        s.size_bytes = size_bytes;
        Ok(s.to_info())
    }

    pub fn check_disk_changed(&self, doc_id: &str) -> Result<MdDiskChangeInfo, String> {
        let guard = self.sessions.lock().unwrap();
        let s = guard
            .get(doc_id)
            .ok_or_else(|| format!("Markdown session not found: {doc_id}"))?;
        let Some(ref fp) = s.file_path else {
            return Ok(MdDiskChangeInfo {
                changed: false,
                disk_mtime_ms: None,
            });
        };
        let (cur_mtime, _) = read_mtime_ms_and_size(Path::new(fp));
        let changed = match (s.disk_mtime_ms, cur_mtime) {
            (Some(old_t), Some(new_t)) => new_t != old_t,
            _ => false,
        };
        Ok(MdDiskChangeInfo {
            changed,
            disk_mtime_ms: cur_mtime,
        })
    }

    pub fn reload_markdown(&self, doc_id: &str) -> Result<MdDocInfo, String> {
        let fp = {
            let guard = self.sessions.lock().unwrap();
            let s = guard
                .get(doc_id)
                .ok_or_else(|| format!("Markdown session not found: {doc_id}"))?;
            s.file_path
                .clone()
                .ok_or_else(|| "Cannot reload unsaved Markdown buffer".to_string())?
        };
        let p = Path::new(&fp);
        let bytes = std::fs::read(p).map_err(|e| format!("Failed to reload Markdown file: {e}"))?;
        let (content, use_crlf) = normalize_markdown_bytes(&bytes)?;
        let (disk_mtime_ms, size_bytes) = read_mtime_ms_and_size(p);

        let mut guard = self.sessions.lock().unwrap();
        let s = guard
            .get_mut(doc_id)
            .ok_or_else(|| format!("Markdown session not found: {doc_id}"))?;
        s.content = content;
        s.use_crlf = use_crlf;
        s.dirty = false;
        s.revision += 1;
        s.disk_mtime_ms = disk_mtime_ms;
        s.size_bytes = size_bytes;
        Ok(s.to_info())
    }

    pub fn close_markdown(&self, doc_id: &str) {
        self.sessions.lock().unwrap().remove(doc_id);
    }

    pub fn open_summary(&self) -> (usize, bool) {
        let guard = self.sessions.lock().unwrap();
        let count = guard.len();
        let any_dirty = guard.values().any(|s| s.dirty);
        (count, any_dirty)
    }

    pub fn open_doc_ids(&self) -> (std::collections::BTreeSet<String>, bool) {
        let guard = self.sessions.lock().unwrap();
        let ids = guard.keys().cloned().collect();
        let any_dirty = guard.values().any(|s| s.dirty);
        (ids, any_dirty)
    }

    pub fn resolve_relative_path(&self, doc_id: &str, rel_path: &str) -> Result<String, String> {
        let base_dir = {
            let guard = self.sessions.lock().unwrap();
            let s = guard
                .get(doc_id)
                .ok_or_else(|| format!("Markdown session not found: {doc_id}"))?;
            s.base_dir
                .clone()
                .ok_or_else(|| "Unsaved Markdown document has no base directory".to_string())?
        };
        let rel = sanitize_rel_subpath(rel_path)?;
        let candidate = base_dir.join(rel);
        let canon = candidate
            .canonicalize()
            .map_err(|_| format!("Referenced file not found: {rel_path}"))?;
        if !canon.is_file() {
            return Err(format!("Referenced path is not a file: {rel_path}"));
        }
        Ok(strip_win_verbatim_prefix(canon))
    }

    pub fn resolve_asset_bytes(
        &self,
        doc_id: &str,
        rel_path: &str,
    ) -> Result<(Vec<u8>, &'static str), String> {
        let base_dir = {
            let guard = self.sessions.lock().unwrap();
            let s = guard
                .get(doc_id)
                .ok_or_else(|| format!("Markdown session not found: {doc_id}"))?;
            s.base_dir
                .clone()
                .ok_or_else(|| "Unsaved Markdown document has no base directory".to_string())?
        };
        let rel = sanitize_rel_subpath(rel_path)?;
        let candidate = base_dir.join(rel);
        let canon = candidate
            .canonicalize()
            .map_err(|_| format!("Image asset not found: {rel_path}"))?;
        let base_canon = base_dir.canonicalize().unwrap_or(base_dir);
        if !canon.starts_with(&base_canon) {
            return Err("Asset path escapes document directory".to_string());
        }
        if !canon.is_file() {
            return Err("Asset path is not a file".to_string());
        }
        let mime = image_mime_for_ext(&canon)
            .ok_or_else(|| "Unsupported image extension for Markdown asset".to_string())?;
        let bytes = std::fs::read(&canon).map_err(|e| format!("Failed to read asset: {e}"))?;
        Ok((bytes, mime))
    }

    pub fn search_docs(&self, doc_ids: &[String], query: &str) -> Vec<DocSearchResult> {
        let folded_q: String = fold_query(query).into_iter().collect();
        if folded_q.is_empty() || doc_ids.is_empty() {
            return Vec::new();
        }
        let guard = self.sessions.lock().unwrap();
        let mut results = Vec::new();

        for doc_id in doc_ids {
            let Some(s) = guard.get(doc_id) else {
                continue;
            };
            let mut matches = Vec::new();
            for (line_idx, line) in s.content.lines().enumerate() {
                let (folded_chars, _) = fold_text_with_map(line, folded_q.contains('-'));
                let folded_line: String = folded_chars.into_iter().collect();
                if folded_line.contains(&folded_q) {
                    let snippet = line.trim();
                    let clipped: String = snippet.chars().take(160).collect();
                    matches.push(SearchMatch {
                        page_index: line_idx,
                        snippet: if clipped.is_empty() {
                            format!("Line {}", line_idx + 1)
                        } else {
                            clipped
                        },
                        rects: Vec::new(),
                        from_ocr: false,
                    });
                    if matches.len() >= 500 {
                        break;
                    }
                }
            }
            results.push(DocSearchResult {
                doc_id: s.doc_id.clone(),
                file_name: s.file_name.clone(),
                matches,
                ocr_pages_scanned: 0,
            });
        }
        results
    }

    pub fn register_print_job(&self, html: String) -> String {
        let id = Uuid::new_v4().to_string();
        self.print_jobs.lock().unwrap().insert(id.clone(), html);
        id
    }

    pub fn get_print_job(&self, job_id: &str) -> Option<String> {
        self.print_jobs.lock().unwrap().get(job_id).cloned()
    }

    pub fn remove_print_job(&self, job_id: &str) {
        self.print_jobs.lock().unwrap().remove(job_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_markdown_open_bom_crlf_save_and_disk_watch() {
        let dir = std::env::temp_dir().join(format!("rustpdf-md-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");

        let file_path = dir.join("sample.md");
        let raw_with_bom = "\u{FEFF}# Tiêu đề thử nghiệm\r\n\r\n- [ ] Việc 1\r\n";
        std::fs::write(&file_path, raw_with_bom.as_bytes()).expect("write sample md");

        let mgr = MarkdownManager::new();
        let opened = mgr
            .open_markdown(&file_path.to_string_lossy())
            .expect("open md");
        assert_eq!(opened.file_name, "sample.md");
        assert!(!opened.dirty);
        assert_eq!(opened.content, "# Tiêu đề thử nghiệm\n\n- [ ] Việc 1\n");

        // Update in memory -> dirty becomes true and summary reflects it
        let updated_text = "# Tiêu đề thử nghiệm\n\n- [x] Việc 1\n".to_string();
        mgr.update_content(&opened.doc_id, updated_text.clone(), true)
            .expect("update");
        assert_eq!(mgr.open_summary(), (1, true));

        // Save -> preserves CRLF on disk & clears dirty
        let saved = mgr
            .save_markdown(&opened.doc_id, updated_text, None)
            .expect("save");
        assert!(!saved.dirty);
        assert_eq!(mgr.open_summary(), (1, false));
        let disk_raw = std::fs::read_to_string(&file_path).expect("read saved");
        assert!(disk_raw.contains("\r\n"), "Must preserve original CRLF");
        assert!(disk_raw.contains("- [x] Việc 1"));

        // Search (Vietnamese diacritic-insensitive)
        let hits = mgr.search_docs(&[opened.doc_id.clone()], "tieu de thu nghiem");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].matches.len(), 1);
        assert_eq!(hits[0].matches[0].page_index, 0);

        // Disk change detection
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&file_path, b"# Modified externally\r\n").expect("external write");
        let chg = mgr.check_disk_changed(&opened.doc_id).expect("check disk");
        assert!(chg.changed);
        let reloaded = mgr.reload_markdown(&opened.doc_id).expect("reload");
        assert_eq!(reloaded.content, "# Modified externally\n");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_markdown_asset_extension_and_traversal_guard() {
        let dir = std::env::temp_dir().join(format!("rustpdf-md-sec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sub = dir.join("docs");
        let imgs = sub.join("images");
        std::fs::create_dir_all(&imgs).expect("create dirs");

        let md_path = sub.join("doc.md");
        let png_path = imgs.join("pic.png");
        let secret_txt = dir.join("secret.txt");
        let outside_png = dir.join("outside.png");
        std::fs::write(&md_path, b"# Doc\n").unwrap();
        std::fs::write(&png_path, &[0x89, b'P', b'N', b'G']).unwrap();
        std::fs::write(&secret_txt, b"secret").unwrap();
        std::fs::write(&outside_png, &[0x89, b'P', b'N', b'G']).unwrap();

        let mgr = MarkdownManager::new();
        let opened = mgr
            .open_markdown(&md_path.to_string_lossy())
            .expect("open md");

        let (bytes, mime) = mgr
            .resolve_asset_bytes(&opened.doc_id, "./images/pic.png?v=1#hash")
            .expect("valid png asset");
        assert_eq!(mime, "image/png");
        assert_eq!(bytes, &[0x89, b'P', b'N', b'G']);

        assert!(mgr
            .resolve_asset_bytes(&opened.doc_id, "../outside.png")
            .is_err());
        assert!(mgr
            .resolve_asset_bytes(&opened.doc_id, "../secret.txt")
            .is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
