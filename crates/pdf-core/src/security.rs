use crate::pdfium_ffi::{with_pdfium, OwnedDoc, PdfiumApi};
use crate::render;
use crate::search;
use crate::types::{PdfError, PdfMetadataInfo, PdfMetadataUpdate, PdfResult};
use lopdf::encryption::crypt_filters::{Aes128CryptFilter, Aes256CryptFilter, CryptFilter};
use lopdf::{
    Dictionary, Document, EncryptionState, EncryptionVersion, LoadOptions, Object, ObjectId,
    Permissions, StringFormat,
};
use rand::RngExt as _;
use std::collections::BTreeMap;
use std::ffi::{c_ulong, c_void, CString};
use std::sync::Arc;

/// Original encryption state and file `/ID` captured from an encrypted (or permission-locked) PDF
/// so edits can re-apply the exact user password, owner password, permissions, and cipher.
#[derive(Clone)]
pub struct PdfProtection {
    pub state: EncryptionState,
    pub file_id: Option<Object>,
    pub pdf_version: String,
    pub verify_password: Option<String>,
}

pub(crate) fn parse_pdf_version(v: &str) -> (u32, u32) {
    let mut parts = v.split('.');
    let maj = parts.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(1);
    let min = parts.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(4);
    (maj, min)
}

/// Checks via PDFium (`FPDF_GetSecurityHandlerRevision`) whether raw PDF bytes carry encryption
/// (either an open password or an owner-only permission lock), without parsing the PDF via lopdf.
pub(crate) fn is_pdf_encrypted_with_api(api: &PdfiumApi, bytes: &[u8]) -> bool {
    match OwnedDoc::from_bytes(api, bytes.to_vec(), None) {
        Ok(doc) => doc.is_encrypted(),
        // FPDF_ERR_PASSWORD (4): requires user open password.
        // FPDF_ERR_SECURITY (5): encrypted with an unsupported security handler (e.g. Adobe.PubSec).
        Err(PdfError::LoadFailed(4)) | Err(PdfError::LoadFailed(5)) => true,
        Err(_) => false,
    }
}

/// Returns true if the raw PDF bytes carry PDF encryption (either an open password or
/// owner-only permission lock). Uses PDFium rather than lopdf to avoid false positives and
/// duplicate full-document parsing.
pub fn is_pdf_encrypted(bytes: &[u8]) -> bool {
    with_pdfium(|api| Ok(is_pdf_encrypted_with_api(api, bytes))).unwrap_or(false)
}

/// Post-save PDFium verification for in-place edits and re-encrypted outputs (runs inside
/// `PDFIUM_LOCK`): ensures an encrypted document remains encrypted, reopens with the original
/// password, and still rejects opening without a password if it previously required one.
/// Uses `Arc<Vec<u8>>` directly to avoid copying large (50+ MB) PDFs.
pub(crate) fn verify_pdfium_saved_protection(
    api: &PdfiumApi,
    orig_was_encrypted: bool,
    orig_needs_user_pw: bool,
    saved_bytes: Arc<Vec<u8>>,
    password: Option<&str>,
) -> PdfResult<()> {
    if !orig_was_encrypted {
        return Ok(());
    }
    if orig_needs_user_pw
        && OwnedDoc::from_arc_bytes(api, Arc::clone(&saved_bytes), None).is_ok()
    {
        return Err(PdfError::Other(
            "Saved PDF lost its open password protection".into(),
        ));
    }
    let reopened = OwnedDoc::from_arc_bytes(api, saved_bytes, password).map_err(|e| {
        PdfError::Other(format!(
            "Saved encrypted PDF failed verification reopen: {e}"
        ))
    })?;
    if !reopened.is_encrypted() {
        return Err(PdfError::Other(
            "Saved PDF lost its original encryption/permissions protection".into(),
        ));
    }
    Ok(())
}

/// Compares raw `/Encrypt /P` in `saved_bytes` against the cached original `/P` value.
/// Runs OUTSIDE `PDFIUM_LOCK` and reads only the trailing xref + single `/Encrypt` object in O(1).
/// If either `/P` cannot be read quickly, skips only the `/P` comparison without failing the edit.
pub(crate) fn verify_saved_encrypt_p(
    orig_was_encrypted: bool,
    orig_p: Option<i32>,
    saved_bytes: &[u8],
) -> PdfResult<()> {
    if !orig_was_encrypted {
        return Ok(());
    }
    if let (Some(expected_p), Some(saved_p)) = (orig_p, extract_raw_encrypt_p(saved_bytes)) {
        if expected_p != saved_p {
            return Err(PdfError::Other(format!(
                "Saved PDF /Encrypt /P permissions changed ({expected_p} -> {saved_p})"
            )));
        }
    }
    Ok(())
}

/// Returns the byte offset of `%PDF-` within the leading 1024 bytes of `bytes` (handles UTF-8
/// BOM or leading preamble bytes in O(1), matching `lopdf::Reader::read`).
fn pdf_header_offset(bytes: &[u8]) -> usize {
    let head = &bytes[..bytes.len().min(1024)];
    head.windows(5).position(|w| w == b"%PDF-").unwrap_or(0)
}

#[cfg(test)]
pub(crate) static LOPDF_ENCRYPT_P_FULL_PARSE_COUNT: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// Finds the byte slice of a single top-level balanced `<< ... >>` dictionary starting at
/// `slice[0..2] == b"<<"`, respecting PDF strings, hex strings, comments, and nested dicts.
fn extract_balanced_dict_slice(slice: &[u8]) -> Option<&[u8]> {
    if slice.len() < 4 || &slice[..2] != b"<<" {
        return None;
    }
    let mut i = 0usize;
    let n = slice.len();
    let mut dict_depth = 0usize;
    let mut paren_depth = 0usize;
    let mut in_hex = false;
    while i < n {
        let b = slice[i];
        if paren_depth > 0 {
            if b == b'\\' {
                i = (i + 2).min(n);
                continue;
            } else if b == b'(' {
                paren_depth += 1;
            } else if b == b')' {
                paren_depth -= 1;
            }
            i += 1;
            continue;
        }
        if in_hex {
            if b == b'>' {
                in_hex = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'%' => {
                while i < n && slice[i] != b'\n' && slice[i] != b'\r' {
                    i += 1;
                }
            }
            b'(' => {
                paren_depth = 1;
                i += 1;
            }
            b'<' if i + 1 < n && slice[i + 1] == b'<' => {
                dict_depth += 1;
                i += 2;
            }
            b'<' => {
                in_hex = true;
                i += 1;
            }
            b'>' if i + 1 < n && slice[i + 1] == b'>' => {
                dict_depth = dict_depth.saturating_sub(1);
                i += 2;
                if dict_depth == 0 {
                    return Some(&slice[..i]);
                }
            }
            _ => {
                i += 1;
            }
        }
    }
    None
}

/// Parses a single isolated non-stream indirect object (`N G obj ... endobj`) via a minimal
/// 1-object mini-PDF without touching the rest of the document.
fn parse_single_raw_indirect_object(raw_obj: &[u8], id: ObjectId) -> Option<Object> {
    let mut mini = Vec::with_capacity(raw_obj.len() + 160);
    mini.extend_from_slice(b"%PDF-1.7\n");
    let obj_off = mini.len();
    mini.extend_from_slice(raw_obj);
    mini.push(b'\n');
    let xref_off = mini.len();
    let size = id.0.saturating_add(1);
    mini.extend_from_slice(
        format!(
            "xref\n0 1\n0000000000 65535 f \n{} 1\n{:010} {:05} n \ntrailer\n<< /Size {} /Root {} {} R >>\nstartxref\n{}\n%%EOF\n",
            id.0, obj_off, id.1, size, id.0, id.1, xref_off
        )
        .as_bytes(),
    );
    let mut mini_doc = Document::load_mem(&mini).ok()?;
    mini_doc.objects.remove(&id)
}

fn parse_single_dict_bytes(raw_dict: &[u8]) -> Option<Dictionary> {
    let mut raw_obj = Vec::with_capacity(raw_dict.len() + 18);
    raw_obj.extend_from_slice(b"1 0 obj\n");
    raw_obj.extend_from_slice(raw_dict);
    raw_obj.extend_from_slice(b"\nendobj");
    parse_single_raw_indirect_object(&raw_obj, (1, 0))?
        .as_dict()
        .ok()
        .cloned()
}

fn find_last_startxref(bytes: &[u8]) -> Option<usize> {
    let tail_start = bytes.len().saturating_sub(16384);
    let tail = &bytes[tail_start..];
    let rel = tail.windows(9).rposition(|w| w == b"startxref")?;
    let mut i = rel + 9;
    while i < tail.len() && tail[i].is_ascii_whitespace() {
        i += 1;
    }
    let num_start = i;
    while i < tail.len() && tail[i].is_ascii_digit() {
        i += 1;
    }
    if i == num_start {
        return None;
    }
    std::str::from_utf8(&tail[num_start..i]).ok()?.parse::<usize>().ok()
}

enum FastXrefSection<'a> {
    Table {
        table_bytes: &'a [u8],
        trailer: Dictionary,
    },
    Stream {
        dict: Dictionary,
        data: Vec<u8>,
    },
}

impl<'a> FastXrefSection<'a> {
    fn trailer_dict(&self) -> &Dictionary {
        match self {
            FastXrefSection::Table { trailer, .. } => trailer,
            FastXrefSection::Stream { dict, .. } => dict,
        }
    }

    fn prev_offset(&self) -> Option<usize> {
        self.trailer_dict()
            .get(b"Prev")
            .ok()
            .and_then(|o| o.as_i64().ok())
            .and_then(|v| usize::try_from(v).ok())
    }

    fn lookup_normal_object(&self, obj_id: ObjectId) -> Option<usize> {
        match self {
            FastXrefSection::Table { table_bytes, .. } => {
                let mut i = 0usize;
                let n = table_bytes.len();
                // Skip leading `xref` keyword
                while i < n && table_bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                if i + 4 <= n && &table_bytes[i..i + 4] == b"xref" {
                    i += 4;
                }
                fn next_line<'b>(buf: &'b [u8], pos: &mut usize) -> Option<&'b [u8]> {
                    while *pos < buf.len() && matches!(buf[*pos], b'\r' | b'\n') {
                        *pos += 1;
                    }
                    if *pos >= buf.len() {
                        return None;
                    }
                    let start = *pos;
                    while *pos < buf.len() && !matches!(buf[*pos], b'\r' | b'\n') {
                        *pos += 1;
                    }
                    Some(&buf[start..*pos])
                }
                while let Some(hdr_line) = next_line(table_bytes, &mut i) {
                    let hdr = std::str::from_utf8(hdr_line).ok()?.trim();
                    if hdr.is_empty() {
                        continue;
                    }
                    let mut parts = hdr.split_ascii_whitespace();
                    let first_num = parts.next()?.parse::<u32>().ok()?;
                    let count = parts.next()?.parse::<u32>().ok()?;
                    let target_in_range = obj_id.0 >= first_num
                        && obj_id.0 < first_num.saturating_add(count);
                    if !target_in_range {
                        for _ in 0..count {
                            next_line(table_bytes, &mut i)?;
                        }
                        continue;
                    }
                    let target_idx = obj_id.0 - first_num;
                    for cur in 0..count {
                        let line = next_line(table_bytes, &mut i)?;
                        if cur == target_idx {
                            let s = std::str::from_utf8(line).ok()?.trim();
                            let mut ep = s.split_ascii_whitespace();
                            let off = ep.next()?.parse::<usize>().ok()?;
                            let gen = ep.next()?.parse::<u16>().ok()?;
                            let flag = ep.next()?;
                            if flag == "n" && gen == obj_id.1 {
                                return Some(off);
                            }
                            return None;
                        }
                    }
                    return None;
                }
                None
            }
            FastXrefSection::Stream { dict, data } => {
                let w_arr = dict.get(b"W").ok()?.as_array().ok()?;
                if w_arr.len() != 3 {
                    return None;
                }
                let w0 = usize::try_from(w_arr[0].as_i64().ok()?).ok()?;
                let w1 = usize::try_from(w_arr[1].as_i64().ok()?).ok()?;
                let w2 = usize::try_from(w_arr[2].as_i64().ok()?).ok()?;
                let stride = w0.checked_add(w1)?.checked_add(w2)?;
                if stride == 0 || stride > 32 {
                    return None;
                }
                let size = u32::try_from(dict.get(b"Size").ok()?.as_i64().ok()?).ok()?;
                let index_pairs: Vec<(u32, u32)> = match dict.get(b"Index").ok().and_then(|o| o.as_array().ok()) {
                    Some(arr) if arr.len() >= 2 && arr.len() % 2 == 0 => {
                        let mut out = Vec::with_capacity(arr.len() / 2);
                        for chunk in arr.chunks_exact(2) {
                            let st = u32::try_from(chunk[0].as_i64().ok()?).ok()?;
                            let cnt = u32::try_from(chunk[1].as_i64().ok()?).ok()?;
                            out.push((st, cnt));
                        }
                        out
                    }
                    _ => vec![(0, size)],
                };
                let read_be = |slice: &[u8]| -> u64 {
                    let mut v = 0u64;
                    for &b in slice {
                        v = (v << 8) | (b as u64);
                    }
                    v
                };
                let mut row_base = 0usize;
                for (start, count) in index_pairs {
                    if obj_id.0 >= start && obj_id.0 < start.saturating_add(count) {
                        let row = row_base.checked_add((obj_id.0 - start) as usize)?;
                        let byte_off = row.checked_mul(stride)?;
                        let entry = data.get(byte_off..byte_off.checked_add(stride)?)?;
                        let f_type = if w0 == 0 { 1 } else { read_be(&entry[..w0]) };
                        let f1 = read_be(&entry[w0..w0 + w1]);
                        let f2 = if w2 == 0 { 0 } else { read_be(&entry[w0 + w1..]) };
                        if f_type == 1 && f2 == obj_id.1 as u64 {
                            return usize::try_from(f1).ok();
                        }
                        return None;
                    }
                    row_base = row_base.checked_add(count as usize)?;
                }
                None
            }
        }
    }
}

fn parse_fast_xref_section<'a>(
    bytes: &'a [u8],
    base: usize,
    rel_off: usize,
) -> Option<FastXrefSection<'a>> {
    const MAX_XREF_SECTION_BYTES: usize = 8 * 1024 * 1024;
    let abs = base.checked_add(rel_off)?;
    if abs >= bytes.len() {
        return None;
    }
    let slice = &bytes[abs..];
    let mut ws = 0usize;
    while ws < slice.len() && slice[ws].is_ascii_whitespace() {
        ws += 1;
    }
    let body = &slice[ws..];
    if body.starts_with(b"xref") {
        let search_len = body.len().min(MAX_XREF_SECTION_BYTES);
        let tr_rel = body[..search_len].windows(7).position(|w| w == b"trailer")?;
        let after_tr = &body[tr_rel + 7..];
        let dd_rel = after_tr.windows(2).position(|w| w == b"<<")?;
        let raw_dict = extract_balanced_dict_slice(&after_tr[dd_rel..])?;
        let trailer = parse_single_dict_bytes(raw_dict)?;
        return Some(FastXrefSection::Table {
            table_bytes: &body[..tr_rel],
            trailer,
        });
    }
    // Otherwise expect an XRef stream object: `<num> <gen> obj <<...>> stream ... endstream`
    let mut i = 0usize;
    while i < body.len() && body[i].is_ascii_digit() {
        i += 1;
    }
    if i == 0 {
        return None;
    }
    while i < body.len() && body[i].is_ascii_whitespace() {
        i += 1;
    }
    let gen_start = i;
    while i < body.len() && body[i].is_ascii_digit() {
        i += 1;
    }
    if i == gen_start {
        return None;
    }
    while i < body.len() && body[i].is_ascii_whitespace() {
        i += 1;
    }
    if !body[i..].starts_with(b"obj") {
        return None;
    }
    i += 3;
    while i < body.len() && body[i].is_ascii_whitespace() {
        i += 1;
    }
    let raw_dict = extract_balanced_dict_slice(&body[i..])?;
    let dict = parse_single_dict_bytes(raw_dict)?;
    if dict.get(b"Type").and_then(|o| o.as_name()).ok() != Some(b"XRef") {
        return None;
    }
    let stream_len = usize::try_from(dict.get(b"Length").ok()?.as_i64().ok()?).ok()?;
    if stream_len > MAX_XREF_SECTION_BYTES {
        return None;
    }
    let after_dict = &body[i + raw_dict.len()..];
    let mut s_pos = 0usize;
    while s_pos < after_dict.len() && after_dict[s_pos].is_ascii_whitespace() {
        s_pos += 1;
    }
    if !after_dict[s_pos..].starts_with(b"stream") {
        return None;
    }
    s_pos += 6;
    if after_dict.get(s_pos) == Some(&b'\r') && after_dict.get(s_pos + 1) == Some(&b'\n') {
        s_pos += 2;
    } else if after_dict.get(s_pos) == Some(&b'\n') {
        s_pos += 1;
    } else {
        return None;
    }
    let raw_stream = after_dict.get(s_pos..s_pos.checked_add(stream_len)?)?.to_vec();
    let stream = lopdf::Stream::new(dict.clone(), raw_stream);
    let data = if stream.dict.has(b"Filter") {
        stream
            .decompressed_content_with_limit(MAX_XREF_SECTION_BYTES)
            .ok()?
    } else {
        stream.content
    };
    Some(FastXrefSection::Stream { dict, data })
}

/// Reads the raw `/Encrypt /P` signed 32-bit permissions integer in O(1) by parsing ONLY the
/// trailing xref/trailer section(s) and the single `/Encrypt` object — never calling
/// `Document::load_mem` on the full PDF. Returns `None` if unreadable.
pub(crate) fn extract_raw_encrypt_p(bytes: &[u8]) -> Option<i32> {
    let base = pdf_header_offset(bytes);
    let first_xref = find_last_startxref(bytes)?;
    let mut sections: Vec<FastXrefSection<'_>> = Vec::new();
    let mut seen_offsets: Vec<usize> = Vec::new();
    let mut next_xref: Option<usize> = Some(first_xref);
    let mut encrypt_entry: Option<Object> = None;

    fn load_next_section<'a>(
        bytes: &'a [u8],
        base: usize,
        sections: &mut Vec<FastXrefSection<'a>>,
        seen: &mut Vec<usize>,
        next: &mut Option<usize>,
    ) -> bool {
        let Some(off) = *next else {
            return false;
        };
        if seen.len() >= 16 || seen.contains(&off) {
            *next = None;
            return false;
        }
        seen.push(off);
        let Some(sec) = parse_fast_xref_section(bytes, base, off) else {
            *next = None;
            return false;
        };
        *next = sec.prev_offset();
        let xref_stm_off = sec
            .trailer_dict()
            .get(b"XRefStm")
            .ok()
            .and_then(|o| o.as_i64().ok())
            .and_then(|v| usize::try_from(v).ok());
        sections.push(sec);
        if let Some(stm_off) = xref_stm_off {
            if seen.len() < 16 && !seen.contains(&stm_off) {
                seen.push(stm_off);
                if let Some(stm_sec) = parse_fast_xref_section(bytes, base, stm_off) {
                    sections.push(stm_sec);
                }
            }
        }
        true
    }

    while load_next_section(bytes, base, &mut sections, &mut seen_offsets, &mut next_xref) {
        if let Ok(enc) = sections.last().unwrap().trailer_dict().get(b"Encrypt") {
            encrypt_entry = Some(enc.clone());
            break;
        }
        if sections.len() >= 2 {
            if let Ok(enc) = sections[sections.len() - 2].trailer_dict().get(b"Encrypt") {
                encrypt_entry = Some(enc.clone());
                break;
            }
        }
    }
    let enc_obj = encrypt_entry?;

    let mut resolve_indirect_fast = |obj_id: ObjectId| -> Option<Object> {
        let mut idx = 0usize;
        loop {
            while idx < sections.len() {
                if let Some(rel_off) = sections[idx].lookup_normal_object(obj_id) {
                    let abs = base.checked_add(rel_off)?;
                    let slice = bytes.get(abs..)?;
                    let end = scan_non_stream_indirect_object_end(slice)?;
                    return parse_single_raw_indirect_object(&slice[..end], obj_id);
                }
                idx += 1;
            }
            if !load_next_section(bytes, base, &mut sections, &mut seen_offsets, &mut next_xref) {
                return None;
            }
        }
    };

    let enc_dict = match enc_obj {
        Object::Dictionary(d) => d,
        Object::Reference(enc_id) => resolve_indirect_fast(enc_id)?.as_dict().ok()?.clone(),
        _ => return None,
    };

    let p_obj = enc_dict.get(b"P").ok()?.clone();
    let p_val = match p_obj {
        Object::Integer(v) => v,
        Object::Reference(p_id) => resolve_indirect_fast(p_id)?.as_i64().ok()?,
        _ => return None,
    };
    Some(p_val as i32)
}

/// Resolves the trailer's `/ID` entry into a direct `Object::Array` of direct `Object::String`
/// values, dereferencing any top-level or element-level indirect `Object::Reference`.
pub(crate) fn resolve_file_id(doc: &Document) -> Option<Object> {
    let raw = doc.trailer.get(b"ID").ok()?;
    let (_, deref) = doc.dereference(raw).ok()?;
    match deref {
        Object::Array(items) => {
            let mut resolved = Vec::with_capacity(items.len());
            for item in items {
                let (_, elem) = doc.dereference(item).ok()?;
                resolved.push(elem.clone());
            }
            Some(Object::Array(resolved))
        }
        other => Some(other.clone()),
    }
}

/// Applies the captured resolved `/ID` (if any) onto `doc.trailer`, ensuring we never write a
/// dangling indirect reference into a re-serialized document.
pub(crate) fn apply_protection_file_id(doc: &mut Document, prot: &PdfProtection) {
    if let Some(ref id) = prot.file_id {
        if !matches!(id, Object::Reference(_)) {
            doc.trailer.set(b"ID", id.clone());
            return;
        }
    }
    if let Some(resolved) = resolve_file_id(doc) {
        doc.trailer.set(b"ID", resolved);
    }
}

/// Scans a non-stream indirect object starting at `slice[0]` (the `N G obj` header) while
/// properly respecting PDF literal strings `(...)` (nested parens & backslash escapes), hex
/// strings `<...>`, comments `%...\n`, dictionaries, and arrays, returning the byte offset right
/// after the matching top-level `endobj` keyword.
fn scan_non_stream_indirect_object_end(slice: &[u8]) -> Option<usize> {
    let mut i = 0usize;
    let n = slice.len();
    // Skip leading whitespace and `N G obj`
    while i < n && slice[i].is_ascii_whitespace() {
        i += 1;
    }
    while i < n && slice[i].is_ascii_digit() {
        i += 1;
    }
    while i < n && slice[i].is_ascii_whitespace() {
        i += 1;
    }
    while i < n && slice[i].is_ascii_digit() {
        i += 1;
    }
    while i < n && slice[i].is_ascii_whitespace() {
        i += 1;
    }
    if i + 3 > n || &slice[i..i + 3] != b"obj" {
        return None;
    }
    i += 3;

    let mut paren_depth: usize = 0;
    let mut in_hex = false;
    while i < n {
        let b = slice[i];
        if paren_depth > 0 {
            if b == b'\\' {
                i = (i + 2).min(n);
                continue;
            } else if b == b'(' {
                paren_depth += 1;
            } else if b == b')' {
                paren_depth -= 1;
            }
            i += 1;
            continue;
        }
        if in_hex {
            if b == b'>' {
                in_hex = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'%' => {
                while i < n && slice[i] != b'\n' && slice[i] != b'\r' {
                    i += 1;
                }
            }
            b'(' => {
                paren_depth = 1;
                i += 1;
            }
            b'<' => {
                if i + 1 < n && slice[i + 1] == b'<' {
                    i += 2; // dictionary opener `<<`, not a hex string
                } else {
                    in_hex = true;
                    i += 1;
                }
            }
            b'e' => {
                if i + 6 <= n && &slice[i..i + 6] == b"endobj" {
                    let before_ok = i == 0
                        || slice[i - 1].is_ascii_whitespace()
                        || b"]>)/".contains(&slice[i - 1]);
                    let after_ok = i + 6 == n
                        || slice[i + 6].is_ascii_whitespace()
                        || b"%[<(".contains(&slice[i + 6]);
                    if before_ok && after_ok {
                        return Some(i + 6);
                    }
                }
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }
    None
}

/// Parses an indirect non-stream object (`id`) from raw `bytes` WITHOUT decrypting any strings.
/// Uses `probe.reference_table` for the exact byte offset and parses the isolated raw object via
/// an unencrypted mini-PDF so lopdf handles all PDF escapes/hex/dicts accurately without running
/// `decrypt_object` on it (avoiding V5 16-byte `/ID` wiping and `endobj`-in-string bugs).
fn parse_unencrypted_indirect_object(
    bytes: &[u8],
    probe: &Document,
    id: ObjectId,
) -> Option<Object> {
    let base = pdf_header_offset(bytes);
    let entry = probe.reference_table.get(id.0)?;
    match *entry {
        lopdf::xref::XrefEntry::Normal { offset, generation } if generation == id.1 => {
            let off = base.checked_add(offset as usize)?;
            if off >= bytes.len() {
                return None;
            }
            let slice = &bytes[off..];
            let end = scan_non_stream_indirect_object_end(slice)?;
            let raw_obj = &slice[..end];

            let mut mini = Vec::with_capacity(raw_obj.len() + 160);
            mini.extend_from_slice(b"%PDF-1.7\n");
            let obj_off = mini.len();
            mini.extend_from_slice(raw_obj);
            mini.push(b'\n');
            let xref_off = mini.len();
            let size = id.0.saturating_add(1);
            mini.extend_from_slice(
                format!(
                    "xref\n0 1\n0000000000 65535 f \n{} 1\n{:010} {:05} n \ntrailer\n<< /Size {} /Root {} {} R >>\nstartxref\n{}\n%%EOF\n",
                    id.0, obj_off, id.1, size, id.0, id.1, xref_off
                )
                .as_bytes(),
            );
            let mut mini_doc = Document::load_mem(&mini).ok()?;
            mini_doc.objects.remove(&id)
        }
        lopdf::xref::XrefEntry::Compressed { .. } => {
            // Objects extracted from an ObjectStream by lopdf are NOT individually passed through
            // `decrypt_object` (only the container stream is decrypted once), so if `probe`
            // already loaded it (e.g. unencrypted or owner-only), it is intact.
            probe.objects.get(&id).cloned()
        }
        _ => None,
    }
}

/// Resolves a trailer `/ID` object from raw `bytes` + `probe` WITHOUT decrypting indirect `/ID`
/// objects (preventing lopdf V5 from wiping 16-byte indirect `/ID` elements to empty strings).
fn resolve_raw_file_id(bytes: &[u8], probe: &Document) -> Option<Object> {
    let raw = probe.trailer.get(b"ID").ok()?;
    let top = match raw {
        Object::Reference(id_ref) => parse_unencrypted_indirect_object(bytes, probe, *id_ref)?,
        other => other.clone(),
    };
    match top {
        Object::Array(items) => {
            let mut resolved = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Object::Reference(elem_ref) => {
                        resolved.push(parse_unencrypted_indirect_object(bytes, probe, elem_ref)?);
                    }
                    other => resolved.push(other),
                }
            }
            Some(Object::Array(resolved))
        }
        other => Some(other),
    }
}

/// Resolves an indirect object stored inside an encrypted `/ObjStm` once `state` is known (e.g. a
/// V5 PDF whose `/ID` was placed inside an encrypted `/ObjStm` and requires a user open password).
fn parse_compressed_object_with_state(
    bytes: &[u8],
    probe: &Document,
    id: ObjectId,
    state: &EncryptionState,
) -> Option<Object> {
    let base = pdf_header_offset(bytes);
    let entry = probe.reference_table.get(id.0)?;
    let container_num = match *entry {
        lopdf::xref::XrefEntry::Compressed { container, .. } => container,
        _ => return None,
    };
    let container_id = (container_num, 0);
    let container_entry = probe.reference_table.get(container_num)?;
    let off = match *container_entry {
        lopdf::xref::XrefEntry::Normal { offset, generation } if generation == 0 => {
            base.checked_add(offset as usize)?
        }
        _ => return None,
    };
    if off >= bytes.len() {
        return None;
    }
    // Find end of the container object via sorted xref offsets (never truncating on `endobj` inside stream!).
    let mut next_off = bytes.len();
    for e in probe.reference_table.entries.values() {
        if let lopdf::xref::XrefEntry::Normal { offset, .. } = *e {
            let o = base.saturating_add(offset as usize);
            if o > off && o < next_off {
                next_off = o;
            }
        }
    }
    let xref_abs = base.saturating_add(probe.xref_start);
    if xref_abs > off && xref_abs < next_off {
        next_off = xref_abs;
    }
    let raw_slice = &bytes[off..next_off];
    let mut mini = Vec::with_capacity(raw_slice.len() + 160);
    mini.extend_from_slice(b"%PDF-1.7\n");
    let obj_off = mini.len();
    mini.extend_from_slice(raw_slice);
    mini.push(b'\n');
    let xref_off = mini.len();
    let size = container_num.saturating_add(1);
    mini.extend_from_slice(
        format!(
            "xref\n0 1\n0000000000 65535 f \n{} 1\n{:010} 00000 n \ntrailer\n<< /Size {} /Root {} 0 R >>\nstartxref\n{}\n%%EOF\n",
            container_num, obj_off, size, container_num, xref_off
        )
        .as_bytes(),
    );
    let mut mini_doc = Document::load_mem(&mini).ok()?;
    let mut container_obj = mini_doc.objects.remove(&container_id)?;
    lopdf::encryption::decrypt_object(state, container_id, &mut container_obj).ok()?;
    let stream = container_obj.as_stream().ok()?;
    let obj_stm = lopdf::ObjectStream::new_with_limit(stream, Some(64 * 1024 * 1024)).ok()?;
    obj_stm.objects.get(&id).cloned()
}

/// Recursively resolves indirect `Object::Reference` entries inside an unencrypted object tree
/// (e.g., `/CF`, `/O`, `/U`, `/OE`, `/UE`, `/Perms`, `/P` inside `/Encrypt`) without decrypting.
fn resolve_unencrypted_object_tree(
    bytes: &[u8],
    probe: &Document,
    obj: &Object,
    depth: usize,
) -> Object {
    if depth >= 8 {
        return obj.clone();
    }
    match obj {
        Object::Reference(id) => {
            if let Some(resolved) = parse_unencrypted_indirect_object(bytes, probe, *id) {
                resolve_unencrypted_object_tree(bytes, probe, &resolved, depth + 1)
            } else {
                obj.clone()
            }
        }
        Object::Dictionary(d) => {
            let mut out = Dictionary::new();
            for (k, v) in d.iter() {
                out.set(
                    k.clone(),
                    resolve_unencrypted_object_tree(bytes, probe, v, depth + 1),
                );
            }
            Object::Dictionary(out)
        }
        Object::Array(arr) => Object::Array(
            arr.iter()
                .map(|it| resolve_unencrypted_object_tree(bytes, probe, it, depth + 1))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Scans the raw trailer dictionary starting near `base + probe.xref_start` to recover a direct
/// inline `/Encrypt <<...>>` dictionary that `Document::load_mem` stripped during owner-only
/// auto-decryption.
fn extract_direct_trailer_encrypt_from_raw(bytes: &[u8], probe: &Document) -> Option<Dictionary> {
    let base = pdf_header_offset(bytes);
    let start = base.checked_add(probe.xref_start)?;
    if start >= bytes.len() {
        return None;
    }
    let tail = &bytes[start..];
    // Locate the dictionary opening `<<` of either `trailer <<...>>` or XRef stream `N G obj <<...>>`.
    let dict_start = if let Some(tr_rel) = tail.windows(7).position(|w| w == b"trailer") {
        let after_tr = &tail[tr_rel + 7..];
        tr_rel + 7 + after_tr.windows(2).position(|w| w == b"<<")?
    } else {
        tail.windows(2).position(|w| w == b"<<")?
    };
    let slice = &tail[dict_start..];
    // Find matching `>>` respecting strings, comments, and nested dicts.
    let mut i = 0usize;
    let n = slice.len();
    let mut dict_depth = 0usize;
    let mut paren_depth = 0usize;
    let mut in_hex = false;
    let mut dict_end = None;
    while i < n {
        let b = slice[i];
        if paren_depth > 0 {
            if b == b'\\' {
                i = (i + 2).min(n);
                continue;
            } else if b == b'(' {
                paren_depth += 1;
            } else if b == b')' {
                paren_depth -= 1;
            }
            i += 1;
            continue;
        }
        if in_hex {
            if b == b'>' {
                in_hex = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'%' => {
                while i < n && slice[i] != b'\n' && slice[i] != b'\r' {
                    i += 1;
                }
            }
            b'(' => {
                paren_depth = 1;
                i += 1;
            }
            b'<' if i + 1 < n && slice[i + 1] == b'<' => {
                dict_depth += 1;
                i += 2;
            }
            b'<' => {
                in_hex = true;
                i += 1;
            }
            b'>' if i + 1 < n && slice[i + 1] == b'>' => {
                dict_depth = dict_depth.saturating_sub(1);
                i += 2;
                if dict_depth == 0 {
                    dict_end = Some(i);
                    break;
                }
            }
            _ => {
                i += 1;
            }
        }
    }
    let raw_dict = &slice[..dict_end?];
    let mut mini = Vec::with_capacity(raw_dict.len() + 180);
    mini.extend_from_slice(b"%PDF-1.7\n");
    let obj_off = mini.len();
    mini.extend_from_slice(b"1 0 obj\n");
    mini.extend_from_slice(raw_dict);
    mini.extend_from_slice(b"\nendobj\n");
    let xref_off = mini.len();
    mini.extend_from_slice(
        format!(
            "xref\n0 2\n0000000000 65535 f \n{obj_off:010} 00000 n \ntrailer\n<< /Size 2 /Root 1 0 R >>\nstartxref\n{xref_off}\n%%EOF\n"
        )
        .as_bytes(),
    );
    let mini_doc = Document::load_mem(&mini).ok()?;
    let tr_dict = mini_doc.get_dictionary((1, 0)).ok()?;
    match tr_dict.get(b"Encrypt").ok()? {
        Object::Dictionary(d) => Some(d.clone()),
        Object::Reference(r) => parse_unencrypted_indirect_object(bytes, probe, *r)?
            .as_dict()
            .ok()
            .cloned(),
        _ => None,
    }
}

/// Extracts the raw, unencrypted `/Encrypt` dictionary from `bytes` + `probe` (handling both
/// direct trailer `/Encrypt <<...>>`, indirect `/Encrypt N G R`, and owner-only files where
/// `Document::load_mem` stripped `/Encrypt` from `probe.trailer` into `encryption_state`).
fn extract_raw_encrypt_dict(
    bytes: &[u8],
    probe: &Document,
) -> Option<(Dictionary, Option<ObjectId>)> {
    if let Ok(enc_obj) = probe.trailer.get(b"Encrypt") {
        match enc_obj {
            Object::Reference(enc_ref) => {
                let raw = parse_unencrypted_indirect_object(bytes, probe, *enc_ref)?;
                let dict = raw.as_dict().ok()?.clone();
                return Some((dict, Some(*enc_ref)));
            }
            Object::Dictionary(d) => {
                return Some((d.clone(), None));
            }
            _ => return None,
        }
    }
    // Owner-only PDF auto-decrypted by `Document::load_mem(bytes)`:
    if let Some(enc_ref) = probe
        .encryption_state
        .as_ref()
        .and_then(|s| s.encrypt_object_id())
    {
        let raw = parse_unencrypted_indirect_object(bytes, probe, enc_ref)?;
        let dict = raw.as_dict().ok()?.clone();
        return Some((dict, Some(enc_ref)));
    }
    // Owner-only PDF with DIRECT inline `/Encrypt <<...>>` in trailer (`encrypt_object_id == None`):
    if let Some(ref state) = probe.encryption_state {
        if let Some(raw_direct) = extract_direct_trailer_encrypt_from_raw(bytes, probe) {
            return Some((raw_direct, None));
        }
        if let Ok(encoded) = state.encode() {
            return Some((encoded, None));
        }
    }
    None
}

/// Validates that `lopdf` can faithfully reproduce this `/Encrypt` dictionary and normalizes
/// omitted V4/V5 `/StmF` and `/StrF` entries to explicit `/Identity` (ISO 32000-1 Table 20) so
/// `lopdf::EncryptionState::encode()` never writes an invalid empty name `/`.
/// Also accepts `/EFF` when identical to `/StmF` and normalizes `/CFM /None` -> `/CFM /Identity`.
fn validate_and_normalize_encrypt_dict(enc_dict: &mut Dictionary) -> PdfResult<()> {
    let filter = enc_dict
        .get(b"Filter")
        .and_then(|o| o.as_name())
        .map_err(|_| {
            PdfError::Other("Cannot preserve PDF encryption: missing /Encrypt /Filter".into())
        })?;
    if filter != b"Standard" {
        return Err(PdfError::Other(format!(
            "Cannot preserve PDF encryption with unsupported security handler /{}",
            String::from_utf8_lossy(filter)
        )));
    }

    let v = enc_dict
        .get(b"V")
        .and_then(|o| o.as_i64())
        .unwrap_or(0);
    if v == 4 || v == 5 {
        for key in [b"StmF".as_slice(), b"StrF".as_slice()] {
            let needs_identity = match enc_dict.get(key) {
                Ok(Object::Name(name)) => name.is_empty(),
                Err(_) => true,
                Ok(_) => {
                    return Err(PdfError::Other(format!(
                        "Cannot preserve PDF encryption: invalid /{} entry",
                        String::from_utf8_lossy(key)
                    )));
                }
            };
            if needs_identity {
                enc_dict.set(key, Object::Name(b"Identity".to_vec()));
            }
        }
    }

    // Allow `/EFF` when it matches the effective `/StmF` (identical encryption for embedded files);
    // reject only when `/EFF` specifies a distinct crypt filter that lopdf cannot preserve.
    if let Ok(eff_obj) = enc_dict.get(b"EFF") {
        let eff_name = eff_obj.as_name().ok();
        let stmf_name = enc_dict.get(b"StmF").and_then(|o| o.as_name()).ok();
        if eff_name.is_some() && eff_name == stmf_name {
            enc_dict.remove(b"EFF");
        } else {
            return Err(PdfError::Other(
                "Cannot preserve PDF encryption with /EFF (Embedded File Filter) in this operation"
                    .into(),
            ));
        }
    }

    if v == 4 || v == 5 {
        // Normalize ISO 32000-1 `/CFM /None` to `/CFM /Identity` so `lopdf::Document::get_crypt_filters`
        // decodes it as `IdentityCryptFilter` rather than ignoring the filter entry.
        if let Ok(Object::Dictionary(ref mut cf_mut)) = enc_dict.get_mut(b"CF") {
            for (_, val) in cf_mut.iter_mut() {
                if let Ok(entry) = val.as_dict_mut() {
                    if matches!(entry.get(b"CFM").and_then(|o| o.as_name()), Ok(b"None")) {
                        entry.set(b"CFM", Object::Name(b"Identity".to_vec()));
                    }
                }
            }
        }

        // Verify referenced /StmF and /StrF exist in /CF (unless /Identity) and use supported /CFM.
        let cf_dict = enc_dict.get(b"CF").and_then(|o| o.as_dict()).ok();
        for key in [b"StmF".as_slice(), b"StrF".as_slice()] {
            let fname = enc_dict.get(key).and_then(|o| o.as_name()).unwrap_or(b"");
            if fname == b"Identity" {
                continue;
            }
            let Some(cf) = cf_dict else {
                return Err(PdfError::Other(format!(
                    "Cannot preserve PDF encryption: /{} references /{} without /CF",
                    String::from_utf8_lossy(key),
                    String::from_utf8_lossy(fname)
                )));
            };
            let entry = cf.get(fname).and_then(|o| o.as_dict()).map_err(|_| {
                PdfError::Other(format!(
                    "Cannot preserve PDF encryption: crypt filter /{} missing in /CF",
                    String::from_utf8_lossy(fname)
                ))
            })?;
            if let Ok(cfm) = entry.get(b"CFM").and_then(|o| o.as_name()) {
                if !matches!(cfm, b"V2" | b"AESV2" | b"AESV3" | b"Identity" | b"None") {
                    return Err(PdfError::Other(format!(
                        "Cannot preserve PDF encryption: unsupported /CFM /{}",
                        String::from_utf8_lossy(cfm)
                    )));
                }
            }
        }
    }

    Ok(())
}

fn write_raw_pdf_name(out: &mut Vec<u8>, name: &[u8]) {
    out.push(b'/');
    for &b in name {
        if b <= 0x20 || b >= 0x7F || b"#/()<>[]{}/%".contains(&b) {
            out.extend_from_slice(format!("#{b:02X}").as_bytes());
        } else {
            out.push(b);
        }
    }
}

fn write_raw_pdf_object(out: &mut Vec<u8>, obj: &Object) {
    match obj {
        Object::Null => out.extend_from_slice(b"null"),
        Object::Boolean(b) => out.extend_from_slice(if *b { b"true" } else { b"false" }),
        Object::Integer(i) => out.extend_from_slice(i.to_string().as_bytes()),
        Object::Real(r) => out.extend_from_slice(format!("{r}").as_bytes()),
        Object::Name(n) => write_raw_pdf_name(out, n),
        Object::String(bytes, _) => {
            out.push(b'<');
            for &b in bytes {
                out.extend_from_slice(format!("{b:02X}").as_bytes());
            }
            out.push(b'>');
        }
        Object::Reference((num, gen)) => {
            out.extend_from_slice(format!("{num} {gen} R").as_bytes());
        }
        Object::Array(items) => {
            out.push(b'[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(b' ');
                }
                write_raw_pdf_object(out, item);
            }
            out.push(b']');
        }
        Object::Dictionary(d) => {
            out.extend_from_slice(b"<<");
            for (k, v) in d.iter() {
                out.push(b' ');
                write_raw_pdf_name(out, k);
                out.push(b' ');
                write_raw_pdf_object(out, v);
            }
            out.extend_from_slice(b" >>");
        }
        Object::Stream(_) => out.extend_from_slice(b"null"),
    }
}

/// Appends a zero-object incremental xref section at the end of a temporary copy of `bytes`
/// carrying the resolved direct `/ID` array, `/Prev <orig_xref_start>`, and `/Encrypt` (both
/// indirect and direct). Preserves `CrossReferenceStream` when the source uses `/Type /XRef`
/// (ISO 32000-1 §7.5.8.4) and adjusts offsets for any leading bytes before `%PDF-`.
fn append_resolved_id_trailer_for_lopdf(bytes: &[u8]) -> Option<(Vec<u8>, usize, Object)> {
    let base = pdf_header_offset(bytes);
    let probe = Document::load_mem(bytes).ok()?;
    let id_obj = probe.trailer.get(b"ID").ok()?;
    let needs_inline = match id_obj {
        Object::Reference(_) => true,
        Object::Array(arr) => arr.iter().any(|o| matches!(o, Object::Reference(_))),
        _ => false,
    };
    if !needs_inline || probe.xref_start == 0 {
        return None;
    }

    let resolved_id = resolve_raw_file_id(bytes, &probe)?;
    let id_hex = match &resolved_id {
        Object::Array(items) => {
            let mut s = String::from("[");
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    s.push(' ');
                }
                let raw = item.as_str().ok()?;
                s.push('<');
                for &b in raw {
                    s.push_str(&format!("{b:02X}"));
                }
                s.push('>');
            }
            s.push(']');
            s
        }
        _ => return None,
    };

    let size = probe.reference_table.size;
    let root_ref = probe.trailer.get(b"Root").ok()?.as_reference().ok()?;
    let enc_ref = probe
        .trailer
        .get(b"Encrypt")
        .ok()
        .and_then(|o| o.as_reference().ok())
        .or_else(|| {
            probe
                .encryption_state
                .as_ref()
                .and_then(|s| s.encrypt_object_id())
        });
    let direct_enc_dict: Option<Dictionary> = if enc_ref.is_none() {
        extract_raw_encrypt_dict(bytes, &probe).map(|(d, _)| d)
    } else {
        None
    };
    let info_ref = probe
        .trailer
        .get(b"Info")
        .ok()
        .and_then(|o| o.as_reference().ok());

    let mut enc_fragment = Vec::new();
    if let Some(er) = enc_ref {
        enc_fragment.extend_from_slice(format!("/Encrypt {} {} R ", er.0, er.1).as_bytes());
    } else if let Some(ref d) = direct_enc_dict {
        enc_fragment.extend_from_slice(b"/Encrypt ");
        write_raw_pdf_object(&mut enc_fragment, &Object::Dictionary(d.clone()));
        enc_fragment.push(b' ');
    }

    let mut patched = bytes.to_vec();
    if !patched.ends_with(b"\n") {
        patched.push(b'\n');
    }
    let new_xref_off = patched.len().checked_sub(base)?;

    if matches!(
        probe.reference_table.cross_reference_type,
        lopdf::xref::XrefType::CrossReferenceStream
    ) {
        // Emit a valid 1-entry `/Type /XRef` stream (ISO 32000-1 §7.5.8.4) so `/Prev` points from
        // XRefStream to XRefStream and `lopdf` preserves `CrossReferenceStream`.
        let xref_obj_num = size;
        let new_size = size.saturating_add(1);
        let off_bytes = (new_xref_off as u64).to_be_bytes();
        let mut body = [0u8; 9];
        body[0] = 1; // type 1: normal in-use uncompressed object
        body[1..9].copy_from_slice(&off_bytes);

        patched.extend_from_slice(
            format!(
                "{xref_obj_num} 0 obj\n<< /Type /XRef /Size {new_size} /W [1 8 0] /Index [{xref_obj_num} 1] /Root {} {} R ",
                root_ref.0, root_ref.1
            )
            .as_bytes(),
        );
        patched.extend_from_slice(&enc_fragment);
        if let Some(ir) = info_ref {
            patched.extend_from_slice(format!("/Info {} {} R ", ir.0, ir.1).as_bytes());
        }
        patched.extend_from_slice(
            format!(
                "/ID {id_hex} /Prev {} /Length 9 >>\nstream\n",
                probe.xref_start
            )
            .as_bytes(),
        );
        patched.extend_from_slice(&body);
        patched.extend_from_slice(
            format!("\nendstream\nendobj\nstartxref\n{new_xref_off}\n%%EOF\n").as_bytes(),
        );
    } else {
        patched.extend_from_slice(b"xref\n0 1\n0000000000 65535 f \ntrailer\n<< ");
        patched.extend_from_slice(
            format!("/Size {size} /Root {} {} R ", root_ref.0, root_ref.1).as_bytes(),
        );
        patched.extend_from_slice(&enc_fragment);
        if let Some(ir) = info_ref {
            patched.extend_from_slice(format!("/Info {} {} R ", ir.0, ir.1).as_bytes());
        }
        patched.extend_from_slice(
            format!(
                "/ID {id_hex} /Prev {} >>\nstartxref\n{new_xref_off}\n%%EOF\n",
                probe.xref_start
            )
            .as_bytes(),
        );
    }
    Some((patched, probe.xref_start, resolved_id))
}

pub(crate) fn load_lopdf_decrypted(bytes: &[u8], pw_str: &str) -> Result<Document, lopdf::Error> {
    // Capture unencrypted raw `/ID` beforehand so V5 16-byte indirect `/ID` is never lost.
    let raw_id_before = Document::load_mem(bytes)
        .ok()
        .and_then(|p| resolve_raw_file_id(bytes, &p));

    match Document::load_mem_with_options(bytes, LoadOptions::with_password(pw_str)) {
        Ok(mut doc) => {
            if let Some(id) = raw_id_before {
                doc.trailer.set(b"ID", id);
            }
            Ok(doc)
        }
        Err(first_err) => {
            if let Some((patched, orig_xref_start, resolved_id)) =
                append_resolved_id_trailer_for_lopdf(bytes)
            {
                if let Ok(mut doc) =
                    Document::load_mem_with_options(&patched, LoadOptions::with_password(pw_str))
                {
                    doc.xref_start = orig_xref_start;
                    doc.trailer.set(b"ID", resolved_id);
                    return Ok(doc);
                }
            }
            Err(first_err)
        }
    }
}

/// Loads `bytes` into a `lopdf::IncrementalDocument` suitable for appending an incremental update
/// that preserves the exact leading byte sequence (`out.starts_with(bytes)`) as well as any
/// original PDF encryption. Returns an error if the file is encrypted and its encryption state or
/// `/Encrypt` object id cannot be preserved incrementally, or if no valid previous xref table is
/// present.
pub(crate) fn load_incremental_doc_with_api(
    api: &PdfiumApi,
    bytes: &[u8],
    password: Option<&str>,
) -> PdfResult<lopdf::IncrementalDocument> {
    let encrypted = is_pdf_encrypted_with_api(api, bytes);
    load_incremental_doc_with_flag(bytes, password, encrypted)
}

pub(crate) fn load_incremental_doc(
    bytes: &[u8],
    password: Option<&str>,
) -> PdfResult<lopdf::IncrementalDocument> {
    let encrypted = is_pdf_encrypted(bytes);
    load_incremental_doc_with_flag(bytes, password, encrypted)
}

fn load_incremental_doc_with_flag(
    bytes: &[u8],
    password: Option<&str>,
    encrypted: bool,
) -> PdfResult<lopdf::IncrementalDocument> {
    let prev_doc = if encrypted {
        // Validate `/Encrypt` (reject `/EFF` / unsupported filters) before incremental update.
        let _ = extract_protection_with_flag(bytes, password, true)?;
        let doc = load_lopdf_decrypted(bytes, password.unwrap_or("")).map_err(|e| {
            PdfError::Other(format!(
                "Cannot append incremental update while preserving PDF encryption: {e}"
            ))
        })?;
        let has_enc_id = doc
            .encryption_state
            .as_ref()
            .and_then(|s| s.encrypt_object_id())
            .is_some();
        if doc.is_encrypted() || !has_enc_id {
            return Err(PdfError::Other(
                "Cannot append incremental update while preserving original PDF encryption state"
                    .into(),
            ));
        }
        doc
    } else {
        Document::load_mem(bytes)
            .map_err(|e| PdfError::Other(format!("lopdf load_mem failed for incremental save: {e}")))?
    };

    if prev_doc.xref_start == 0 {
        return Err(PdfError::Other(
            "Cannot append incremental update: previous xref offset is unavailable".into(),
        ));
    }

    let resolved_id = resolve_file_id(&prev_doc);
    let mut inc = lopdf::IncrementalDocument::create_from(bytes.to_vec(), prev_doc);
    // Strip XRef-stream-only keys inherited from a previous CrossReferenceStream trailer so they
    // never conflict with the freshly generated incremental XRef section.
    for stale in [
        b"DecodeParms".as_slice(),
        b"Filter",
        b"Length",
        b"W",
        b"Index",
        b"Type",
    ] {
        inc.new_document.trailer.remove(stale);
    }
    if let Some(id) = resolved_id {
        inc.new_document.trailer.set(b"ID", id);
    }
    Ok(inc)
}

fn extract_protection_with_flag(
    bytes: &[u8],
    password: Option<&str>,
    encrypted: bool,
) -> PdfResult<Option<PdfProtection>> {
    if !encrypted {
        return Ok(None);
    }

    let probe = Document::load_mem(bytes).map_err(|e| {
        PdfError::Other(format!(
            "Cannot preserve original PDF encryption or permissions: {e}"
        ))
    })?;

    let (raw_enc_dict_unresolved, _enc_ref) = extract_raw_encrypt_dict(bytes, &probe).ok_or_else(|| {
        PdfError::Other("Cannot preserve original PDF encryption: missing /Encrypt dictionary".into())
    })?;
    let mut raw_enc_dict = match resolve_unencrypted_object_tree(
        bytes,
        &probe,
        &Object::Dictionary(raw_enc_dict_unresolved),
        0,
    ) {
        Object::Dictionary(d) => d,
        _ => {
            return Err(PdfError::Other(
                "Cannot preserve original PDF encryption: invalid /Encrypt dictionary".into(),
            ));
        }
    };
    validate_and_normalize_encrypt_dict(&mut raw_enc_dict)?;

    let mut raw_file_id = resolve_raw_file_id(bytes, &probe);

    // Build a minimal isolated document containing ONLY the raw `/Encrypt` dict and raw `/ID`
    // so lopdf derives the exact `EncryptionState` without parsing/decrypting document streams
    // (avoiding `endobj` truncation and V5 16-byte indirect `/ID` wiping).
    let mut mini_doc = Document::new();
    let enc_id: ObjectId = (1, 0);
    mini_doc.objects.insert(enc_id, Object::Dictionary(raw_enc_dict));
    mini_doc.trailer.set(b"Encrypt", Object::Reference(enc_id));
    if let Some(ref id) = raw_file_id {
        mini_doc.trailer.set(b"ID", id.clone());
    }

    let pw_str = password.unwrap_or("");
    let algorithm = lopdf::encryption::PasswordAlgorithm::try_from(&mini_doc).map_err(|e| {
        PdfError::Other(format!(
            "Cannot preserve original PDF encryption or permissions: {e}"
        ))
    })?;
    let sanitized = algorithm.sanitize_password(pw_str).map_err(|e| {
        PdfError::Other(format!(
            "Cannot preserve original PDF encryption or permissions: {e}"
        ))
    })?;
    if mini_doc.authenticate_raw_password(&sanitized).is_err() {
        return Err(PdfError::Other(
            "Cannot preserve original PDF encryption: password authentication failed".into(),
        ));
    }
    let state = EncryptionState::decode(&mini_doc, &sanitized).map_err(|e| {
        PdfError::Other(format!(
            "Cannot preserve original PDF encryption or permissions: {e}"
        ))
    })?;

    // Handle the rare case where `/ID` is stored inside an encrypted `/ObjStm` (possible in V5):
    // now that `state` is derived, decrypt just that container stream to extract the intact `/ID`.
    if raw_file_id.is_none() {
        if let Ok(raw_id_entry) = probe.trailer.get(b"ID") {
            match raw_id_entry {
                Object::Reference(id_ref) => {
                    if let Some(obj) = parse_compressed_object_with_state(bytes, &probe, *id_ref, &state) {
                        if let Object::Array(items) = obj {
                            let mut resolved = Vec::with_capacity(items.len());
                            let mut ok = true;
                            for item in items {
                                match item {
                                    Object::Reference(er) => {
                                        if let Some(e) = parse_unencrypted_indirect_object(bytes, &probe, er)
                                            .or_else(|| parse_compressed_object_with_state(bytes, &probe, er, &state))
                                        {
                                            resolved.push(e);
                                        } else {
                                            ok = false;
                                            break;
                                        }
                                    }
                                    other => resolved.push(other),
                                }
                            }
                            if ok {
                                raw_file_id = Some(Object::Array(resolved));
                            }
                        } else {
                            raw_file_id = Some(obj);
                        }
                    }
                }
                Object::Array(items) => {
                    let mut resolved = Vec::with_capacity(items.len());
                    let mut ok = true;
                    for item in items {
                        match item {
                            Object::Reference(er) => {
                                if let Some(e) = parse_unencrypted_indirect_object(bytes, &probe, *er)
                                    .or_else(|| parse_compressed_object_with_state(bytes, &probe, *er, &state))
                                {
                                    resolved.push(e);
                                } else {
                                    ok = false;
                                    break;
                                }
                            }
                            other => resolved.push(other.clone()),
                        }
                    }
                    if ok {
                        raw_file_id = Some(Object::Array(resolved));
                    }
                }
                _ => {}
            }
        }
    }

    Ok(Some(PdfProtection {
        state,
        file_id: raw_file_id,
        pdf_version: probe.version,
        verify_password: password.map(|s| s.to_string()),
    }))
}

/// Extracts the full `PdfProtection` from an encrypted (or permission-locked) PDF without
/// serializing decrypted bytes. Returns `Ok(None)` for genuinely unencrypted PDFs (even if an
/// unnecessary password was passed), and returns `Err` if the PDF is encrypted and its protection
/// cannot be preserved.
pub fn extract_protection(
    bytes: &[u8],
    password: Option<&str>,
) -> PdfResult<Option<PdfProtection>> {
    let encrypted = is_pdf_encrypted(bytes);
    extract_protection_with_flag(bytes, password, encrypted)
}

/// Decrypts a PDF for lopdf-based editing while preserving its full `PdfProtection` (user
/// password, owner password, permissions, cipher version, and original `/ID`).
///
/// Decryption of document content always uses PDFium (`FPDF_REMOVE_SECURITY`) so lopdf never
/// drops streams containing `endobj` or silently ignores per-object decryption errors; lopdf is
/// only used to extract the encryption key and `/Encrypt` metadata for re-encryption.
pub fn decrypt_for_edit(
    bytes: &[u8],
    password: Option<&str>,
) -> PdfResult<(Vec<u8>, Option<PdfProtection>)> {
    let encrypted = is_pdf_encrypted(bytes);
    if !encrypted {
        return Ok((bytes.to_vec(), None));
    }
    let prot = extract_protection_with_flag(bytes, password, true)?;
    let plain = with_pdfium(|api| {
        let doc = OwnedDoc::from_bytes(api, bytes.to_vec(), password)?;
        doc.save_to_bytes_decrypted()
    })?;
    Ok((plain, prot))
}

/// Decrypts a PDF for read-only inspection (e.g. scan detection, preview, space audit, or
/// intentional password removal/replacement) using PDFium `FPDF_REMOVE_SECURITY`.
pub fn decrypt_for_read(bytes: &[u8], password: Option<&str>) -> PdfResult<(Vec<u8>, bool)> {
    with_pdfium(|api| {
        let encrypted = is_pdf_encrypted_with_api(api, bytes);
        if !encrypted {
            return Ok((bytes.to_vec(), false));
        }
        let doc = OwnedDoc::from_bytes(api, bytes.to_vec(), password)?;
        let plain = doc.save_to_bytes_decrypted()?;
        Ok((plain, true))
    })
}

/// Fixes up the `/Encrypt` dictionary written by `lopdf::Document::encrypt` so it conforms
/// strictly to ISO 32000-1/2 Table 20 & Table 25:
/// - Never emits an empty `/StmF` or `/StrF` name (`/`) — defaults to `/Identity`.
/// - Rewrites `lopdf`'s non-standard `/CFM /Identity` inside `/CF` entries back to `/CFM /None`
///   (which `validate_and_normalize_encrypt_dict` temporarily mapped to `/Identity` for lopdf).
pub(crate) fn fixup_encrypted_dict_after_lopdf(doc: &mut Document) {
    if let Ok(Object::Reference(enc_ref)) = doc.trailer.get(b"Encrypt").cloned() {
        if let Ok(enc_dict) = doc.get_dictionary_mut(enc_ref) {
            for key in [b"StmF".as_slice(), b"StrF".as_slice()] {
                if matches!(enc_dict.get(key), Ok(Object::Name(n)) if n.is_empty()) {
                    enc_dict.set(key, Object::Name(b"Identity".to_vec()));
                }
            }
            if let Ok(Object::Dictionary(ref mut cf)) = enc_dict.get_mut(b"CF") {
                for (_, val) in cf.iter_mut() {
                    if let Ok(entry) = val.as_dict_mut() {
                        if matches!(
                            entry.get(b"CFM").and_then(|o| o.as_name()),
                            Ok(b"Identity")
                        ) {
                            entry.set(b"CFM", Object::Name(b"None".to_vec()));
                        }
                    }
                }
            }
        }
    }
}

/// Re-applies the captured `PdfProtection` (exact `/Encrypt` state, original `/ID`, and version)
/// onto decrypted PDF bytes, then verifies that PDFium can reopen the encrypted output with the
/// captured password before returning it to any caller.
pub fn reapply_protection(plain_pdf_bytes: &[u8], prot: &PdfProtection) -> PdfResult<Vec<u8>> {
    let mut doc = Document::load_mem(plain_pdf_bytes)
        .map_err(|e| PdfError::Other(format!("lopdf load_mem failed while re-encrypting: {e}")))?;
    apply_protection_file_id(&mut doc, prot);
    if parse_pdf_version(&prot.pdf_version) > parse_pdf_version(&doc.version) {
        doc.version = prot.pdf_version.clone();
    }
    let enc_ver = prot.state.version();
    if enc_ver == 4 && parse_pdf_version(&doc.version) < (1, 6) {
        doc.version = "1.6".to_string();
    } else if enc_ver >= 5 && parse_pdf_version(&doc.version) < (2, 0) {
        doc.version = "2.0".to_string();
    }
    doc.encrypt(&prot.state)
        .map_err(|e| PdfError::Other(format!("Failed to re-apply original PDF protection: {e}")))?;

    fixup_encrypted_dict_after_lopdf(&mut doc);

    let mut out = Vec::with_capacity(plain_pdf_bytes.len() + 1024);
    doc.save_to(&mut out)
        .map_err(|e| PdfError::Other(format!("lopdf save_to failed while re-encrypting: {e}")))?;

    // Verify PDFium can reopen the re-encrypted PDF with the expected password BEFORE any caller
    // commits it into DocSession or writes it to disk.
    with_pdfium(|api| {
        let reopened = OwnedDoc::from_bytes(api, out.clone(), prot.verify_password.as_deref())
            .map_err(|e| {
                PdfError::Other(format!(
                    "Re-encrypted PDF failed PDFium verification reopen: {e}"
                ))
            })?;
        if !reopened.is_encrypted() {
            return Err(PdfError::Other(
                "Re-encrypted PDF did not retain encryption on verification reopen".into(),
            ));
        }
        Ok(())
    })?;

    Ok(out)
}

pub fn maybe_reapply_protection(
    plain_pdf_bytes: Vec<u8>,
    prot: Option<&PdfProtection>,
) -> PdfResult<Vec<u8>> {
    match prot {
        Some(p) => reapply_protection(&plain_pdf_bytes, p),
        None => Ok(plain_pdf_bytes),
    }
}

fn read_meta_field(api: &PdfiumApi, doc: &OwnedDoc, tag: &str) -> String {
    let c_tag = match CString::new(tag) {
        Ok(c) => c,
        Err(_) => return String::new(),
    };
    let bytes_needed =
        unsafe { (api.fpdf_get_meta_text)(doc.doc, c_tag.as_ptr(), std::ptr::null_mut(), 0) };
    if bytes_needed < 2 {
        return String::new();
    }
    let mut buf = vec![0u16; (bytes_needed as usize + 1) / 2];
    unsafe {
        (api.fpdf_get_meta_text)(
            doc.doc,
            c_tag.as_ptr(),
            buf.as_mut_ptr() as *mut c_void,
            bytes_needed as c_ulong,
        );
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

pub fn get_doc_metadata(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    file_size_bytes: usize,
    is_encrypted: bool,
) -> PdfMetadataInfo {
    let mut ver_raw = 0i32;
    let ok = unsafe { (api.fpdf_get_file_version)(doc.doc, &mut ver_raw) };
    let pdf_version = if ok != 0 && ver_raw > 0 {
        format!("{}.{}", ver_raw / 10, ver_raw % 10)
    } else {
        "1.7".to_string()
    };

    PdfMetadataInfo {
        title: read_meta_field(api, doc, "Title"),
        author: read_meta_field(api, doc, "Author"),
        subject: read_meta_field(api, doc, "Subject"),
        keywords: read_meta_field(api, doc, "Keywords"),
        creator: read_meta_field(api, doc, "Creator"),
        producer: read_meta_field(api, doc, "Producer"),
        pdf_version,
        file_size_bytes,
        page_count: doc.page_count(),
        is_encrypted,
    }
}

fn encode_pdf_utf16be(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + s.len() * 2);
    out.push(0xFE);
    out.push(0xFF);
    for u in s.encode_utf16() {
        out.extend_from_slice(&u.to_be_bytes());
    }
    out
}

pub fn update_metadata_bytes(
    clean_pdf_bytes: &[u8],
    update: &PdfMetadataUpdate,
) -> PdfResult<Vec<u8>> {
    let mut doc = Document::load_mem(clean_pdf_bytes)
        .map_err(|e| PdfError::Other(format!("lopdf load_mem failed: {e}")))?;

    let info_id = match doc.trailer.get(b"Info") {
        Ok(Object::Reference(id)) => *id,
        _ => {
            let id = doc.add_object(Dictionary::new());
            doc.trailer.set(b"Info", Object::Reference(id));
            id
        }
    };

    let info_dict = doc
        .get_dictionary_mut(info_id)
        .map_err(|e| PdfError::Other(format!("Missing /Info dict: {e}")))?;

    let set_field = |dict: &mut Dictionary, key: &[u8], val: &str| {
        if val.is_empty() {
            dict.remove(key);
        } else {
            dict.set(
                key,
                Object::String(encode_pdf_utf16be(val), StringFormat::Literal),
            );
        }
    };

    set_field(info_dict, b"Title", &update.title);
    set_field(info_dict, b"Author", &update.author);
    set_field(info_dict, b"Subject", &update.subject);
    set_field(info_dict, b"Keywords", &update.keywords);

    let mut out = Vec::with_capacity(clean_pdf_bytes.len() + 256);
    doc.save_to(&mut out)
        .map_err(|e| PdfError::Other(format!("lopdf save_to failed: {e}")))?;
    Ok(out)
}

/// Appends an incremental `/Info` metadata update onto `bytes` (preserving all prior bytes verbatim
/// so existing digital signatures remain valid, and re-encrypting the appended `/Info` dictionary
/// with the original `/Encrypt` state when the PDF is encrypted).
pub fn update_metadata_incremental(
    bytes: &[u8],
    password: Option<&str>,
    update: &PdfMetadataUpdate,
) -> PdfResult<Vec<u8>> {
    let mut inc = load_incremental_doc(bytes, password)?;

    let existing_info_ref = inc
        .get_prev_documents()
        .trailer
        .get(b"Info")
        .ok()
        .and_then(|o| o.as_reference().ok());

    let info_id = if let Some(id) = existing_info_ref {
        inc.opt_clone_object_to_new_document(id)
            .map_err(|e| PdfError::Other(format!("Failed to clone /Info dict: {e}")))?;
        id
    } else {
        let id = inc.new_document.add_object(Dictionary::new());
        inc.new_document
            .trailer
            .set(b"Info", Object::Reference(id));
        id
    };

    let info_dict = inc
        .new_document
        .get_dictionary_mut(info_id)
        .map_err(|e| PdfError::Other(format!("Missing /Info dict in incremental update: {e}")))?;

    let set_field = |dict: &mut Dictionary, key: &[u8], val: &str| {
        if val.is_empty() {
            dict.remove(key);
        } else {
            dict.set(
                key,
                Object::String(encode_pdf_utf16be(val), StringFormat::Literal),
            );
        }
    };

    set_field(info_dict, b"Title", &update.title);
    set_field(info_dict, b"Author", &update.author);
    set_field(info_dict, b"Subject", &update.subject);
    set_field(info_dict, b"Keywords", &update.keywords);

    let mut out = Vec::with_capacity(bytes.len() + 512);
    inc.save_to(&mut out)
        .map_err(|e| PdfError::Other(format!("lopdf incremental metadata save failed: {e}")))?;

    if !out.starts_with(bytes) {
        return Err(PdfError::Other(
            "Incremental metadata update did not preserve original signed PDF bytes".into(),
        ));
    }

    // Verify PDFium can reopen the incrementally updated document with the original password.
    let open_pw = if is_pdf_encrypted(&out) {
        password
    } else {
        None
    };
    with_pdfium(|api| {
        let _ = OwnedDoc::from_bytes(api, out.clone(), open_pw)?;
        Ok(())
    })?;

    Ok(out)
}

pub fn encrypt_pdf_bytes(
    clean_pdf_bytes: &[u8],
    user_password: &str,
    owner_password: &str,
) -> PdfResult<Vec<u8>> {
    if user_password.contains('\0') || owner_password.contains('\0') {
        return Err(PdfError::Other(
            "Password cannot contain NUL characters".into(),
        ));
    }
    let mut doc = Document::load_mem(clean_pdf_bytes)
        .map_err(|e| PdfError::Other(format!("lopdf load_mem failed: {e}")))?;

    if let Some(resolved_id) = resolve_file_id(&doc) {
        doc.trailer.set(b"ID", resolved_id);
    } else {
        let mut id1 = [0u8; 16];
        let mut rng = rand::rng();
        rng.fill(&mut id1);
        doc.trailer.set(
            b"ID",
            Object::Array(vec![
                Object::String(id1.to_vec(), StringFormat::Hexadecimal),
                Object::String(id1.to_vec(), StringFormat::Hexadecimal),
            ]),
        );
    }

    let owner = if owner_password.is_empty() {
        user_password
    } else {
        owner_password
    };

    let permissions = Permissions::PRINTABLE
        | Permissions::COPYABLE
        | Permissions::COPYABLE_FOR_ACCESSIBILITY
        | Permissions::PRINTABLE_IN_HIGH_QUALITY;

    // PDF 1.4-1.7 (V4/AES-128) uses PDFDocEncoding, which drops non-Latin-1 characters such as
    // Vietnamese diacritics. Use PDF 2.0 V5/AES-256 (UTF-8 + SASLprep) whenever either password
    // contains non-ASCII characters so Vietnamese passwords round-trip reliably across readers.
    let state = if !user_password.is_ascii() || !owner.is_ascii() {
        if parse_pdf_version(&doc.version) < (2, 0) {
            doc.version = "2.0".to_string();
        }
        let mut file_encryption_key = [0u8; 32];
        let mut rng = rand::rng();
        rng.fill(&mut file_encryption_key);
        let crypt_filter: Arc<dyn CryptFilter> = Arc::new(Aes256CryptFilter);
        EncryptionState::try_from(EncryptionVersion::V5 {
            encrypt_metadata: true,
            crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), crypt_filter)]),
            file_encryption_key: &file_encryption_key,
            stream_filter: b"StdCF".to_vec(),
            string_filter: b"StdCF".to_vec(),
            owner_password: owner,
            user_password,
            permissions,
        })
        .map_err(|e| PdfError::Other(format!("EncryptionState error: {e}")))?
    } else {
        if parse_pdf_version(&doc.version) < (1, 6) {
            doc.version = "1.6".to_string();
        }
        let crypt_filter: Arc<dyn CryptFilter> = Arc::new(Aes128CryptFilter);
        EncryptionState::try_from(EncryptionVersion::V4 {
            document: &doc,
            encrypt_metadata: true,
            crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), crypt_filter)]),
            stream_filter: b"StdCF".to_vec(),
            string_filter: b"StdCF".to_vec(),
            owner_password: owner,
            user_password,
            permissions,
        })
        .map_err(|e| PdfError::Other(format!("EncryptionState error: {e}")))?
    };

    doc.encrypt(&state)
        .map_err(|e| PdfError::Other(format!("lopdf encrypt error: {e}")))?;

    let mut out = Vec::with_capacity(clean_pdf_bytes.len() + 1024);
    doc.save_to(&mut out)
        .map_err(|e| PdfError::Other(format!("lopdf save_to failed: {e}")))?;
    Ok(out)
}

struct OutlineBuildNode {
    title: String,
    page_idx: usize,
    children: Vec<usize>,
}

fn populate_outline_dicts(
    doc: &mut Document,
    nodes: &[OutlineBuildNode],
    node_ids: &[ObjectId],
    parent_id: ObjectId,
    siblings: &[usize],
    page_ids: &[ObjectId],
) -> usize {
    let mut visible_count = 0usize;
    for (pos, &idx) in siblings.iter().enumerate() {
        let mut dict = Dictionary::new();
        dict.set(
            b"Title",
            Object::String(encode_pdf_utf16be(&nodes[idx].title), StringFormat::Literal),
        );
        dict.set(b"Parent", Object::Reference(parent_id));
        if pos > 0 {
            dict.set(b"Prev", Object::Reference(node_ids[siblings[pos - 1]]));
        }
        if pos + 1 < siblings.len() {
            dict.set(b"Next", Object::Reference(node_ids[siblings[pos + 1]]));
        }
        let pid = page_ids[nodes[idx].page_idx.min(page_ids.len() - 1)];
        dict.set(
            b"Dest",
            Object::Array(vec![Object::Reference(pid), Object::Name(b"Fit".to_vec())]),
        );

        let child_vis = if !nodes[idx].children.is_empty() {
            let first_child = node_ids[nodes[idx].children[0]];
            let last_child = node_ids[*nodes[idx].children.last().unwrap()];
            let sub = populate_outline_dicts(
                doc,
                nodes,
                node_ids,
                node_ids[idx],
                &nodes[idx].children,
                page_ids,
            );
            dict.set(b"First", Object::Reference(first_child));
            dict.set(b"Last", Object::Reference(last_child));
            dict.set(b"Count", Object::Integer(sub as i64));
            sub
        } else {
            0
        };

        doc.objects.insert(node_ids[idx], Object::Dictionary(dict));
        visible_count += 1 + child_vis;
    }
    visible_count
}

fn fold_string_for_match(s: &str) -> String {
    search::fold_query(s).into_iter().collect()
}

pub fn enrich_pdf_metadata_and_outlines(
    pdf_bytes: &[u8],
    title: &str,
    author: &str,
    creator: &str,
    headings: &[(String, u8)],
) -> PdfResult<Vec<u8>> {
    // 1. Extract folded per-page text with PDFium when headings are provided
    let page_texts: Vec<String> = if headings.is_empty() {
        Vec::new()
    } else {
        crate::pdfium_ffi::with_pdfium(|api| {
            let owned = OwnedDoc::from_bytes(api, pdf_bytes.to_vec(), None)?;
            let count = owned.page_count();
            let mut texts = Vec::with_capacity(count);
            for p in 0..count {
                let raw = render::extract_page_text(api, &owned, p).unwrap_or_default();
                texts.push(fold_string_for_match(&raw));
            }
            Ok(texts)
        })?
    };

    let mut doc = Document::load_mem(pdf_bytes)
        .map_err(|e| PdfError::Other(format!("lopdf load_mem failed: {e}")))?;

    // 2. Write /Info metadata dictionary
    let info_id = match doc.trailer.get(b"Info") {
        Ok(Object::Reference(id)) => *id,
        _ => {
            let id = doc.add_object(Dictionary::new());
            doc.trailer.set(b"Info", Object::Reference(id));
            id
        }
    };
    if let Ok(info_dict) = doc.get_dictionary_mut(info_id) {
        if !title.trim().is_empty() {
            info_dict.set(
                b"Title",
                Object::String(encode_pdf_utf16be(title.trim()), StringFormat::Literal),
            );
        }
        if !author.trim().is_empty() {
            info_dict.set(
                b"Author",
                Object::String(encode_pdf_utf16be(author.trim()), StringFormat::Literal),
            );
        }
        if !creator.trim().is_empty() {
            info_dict.set(
                b"Creator",
                Object::String(encode_pdf_utf16be(creator.trim()), StringFormat::Literal),
            );
        }
        info_dict.set(
            b"Producer",
            Object::String(encode_pdf_utf16be("RustPDF"), StringFormat::Literal),
        );
    }

    // 3. Build hierarchical PDF /Outlines tree
    let page_ids: Vec<ObjectId> = doc.get_pages().into_values().collect();
    if !headings.is_empty() && !page_ids.is_empty() {
        // Detect if page 0 is likely a Table of Contents containing almost all heading titles
        let mut cursor_page = 0usize;
        if page_texts.len() > 1 && headings.len() >= 3 {
            let p0_hits = headings
                .iter()
                .filter(|(t, _)| {
                    let needle = fold_string_for_match(t);
                    !needle.is_empty() && page_texts[0].contains(&needle)
                })
                .count();
            let later_hits = headings
                .iter()
                .filter(|(t, _)| {
                    let needle = fold_string_for_match(t);
                    !needle.is_empty() && page_texts[1..].iter().any(|pt| pt.contains(&needle))
                })
                .count();
            if p0_hits * 3 >= headings.len() * 2 && later_hits >= 2 {
                cursor_page = 1;
            }
        }

        let mut nodes: Vec<OutlineBuildNode> = Vec::with_capacity(headings.len());
        let mut root_children: Vec<usize> = Vec::new();
        let mut stack: Vec<(usize, u8)> = Vec::new();

        for (raw_title, raw_lvl) in headings {
            let clean_title = raw_title.trim();
            if clean_title.is_empty() {
                continue;
            }
            let level = (*raw_lvl).clamp(1, 6);
            let needle = fold_string_for_match(clean_title);
            let matched_page = if !needle.is_empty() && !page_texts.is_empty() {
                let start = cursor_page.min(page_texts.len() - 1);
                if let Some(rel) = page_texts[start..].iter().position(|pt| pt.contains(&needle)) {
                    let found = start + rel;
                    cursor_page = found;
                    found
                } else {
                    cursor_page.min(page_ids.len() - 1)
                }
            } else {
                0
            };

            let node_idx = nodes.len();
            nodes.push(OutlineBuildNode {
                title: clean_title.to_string(),
                page_idx: matched_page.min(page_ids.len() - 1),
                children: Vec::new(),
            });

            while let Some(&(_, top_lvl)) = stack.last() {
                if top_lvl >= level {
                    stack.pop();
                } else {
                    break;
                }
            }
            if let Some(&(parent_idx, _)) = stack.last() {
                nodes[parent_idx].children.push(node_idx);
            } else {
                root_children.push(node_idx);
            }
            stack.push((node_idx, level));
        }

        if !root_children.is_empty() {
            let outlines_root_id = doc.new_object_id();
            let node_ids: Vec<ObjectId> = (0..nodes.len()).map(|_| doc.new_object_id()).collect();
            let total_vis = populate_outline_dicts(
                &mut doc,
                &nodes,
                &node_ids,
                outlines_root_id,
                &root_children,
                &page_ids,
            );

            let mut root_dict = Dictionary::new();
            root_dict.set(b"Type", Object::Name(b"Outlines".to_vec()));
            root_dict.set(b"First", Object::Reference(node_ids[root_children[0]]));
            root_dict.set(
                b"Last",
                Object::Reference(node_ids[*root_children.last().unwrap()]),
            );
            root_dict.set(b"Count", Object::Integer(total_vis as i64));
            doc.objects
                .insert(outlines_root_id, Object::Dictionary(root_dict));

            if let Ok(Object::Reference(catalog_id)) = doc.trailer.get(b"Root").cloned() {
                if let Ok(catalog) = doc.get_dictionary_mut(catalog_id) {
                    catalog.set(b"Outlines", Object::Reference(outlines_root_id));
                }
            }
        }
    }

    let mut out = Vec::with_capacity(pdf_bytes.len() + 2048);
    doc.save_to(&mut out)
        .map_err(|e| PdfError::Other(format!("lopdf save_to failed: {e}")))?;
    Ok(out)
}
