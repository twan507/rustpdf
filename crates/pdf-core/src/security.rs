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
}

fn has_encrypt_marker(bytes: &[u8]) -> bool {
    bytes.windows(8).any(|w| w == b"/Encrypt")
}

pub(crate) fn parse_pdf_version(v: &str) -> (u32, u32) {
    let mut parts = v.split('.');
    let maj = parts.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(1);
    let min = parts.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(4);
    (maj, min)
}

/// Returns true if the raw PDF bytes carry PDF encryption (either an open password or
/// owner-only permission lock).
pub fn is_pdf_encrypted(bytes: &[u8]) -> bool {
    if !has_encrypt_marker(bytes) {
        return false;
    }
    match Document::load_mem(bytes) {
        Ok(doc) => doc.was_encrypted() || doc.is_encrypted(),
        Err(lopdf::Error::Decryption(_))
        | Err(lopdf::Error::InvalidPassword)
        | Err(lopdf::Error::UnsupportedSecurityHandler(_)) => true,
        Err(_) => {
            // If lopdf failed to parse while `/Encrypt` appears in the trailer area, treat as encrypted.
            let tail_start = bytes.len().saturating_sub(16384);
            has_encrypt_marker(&bytes[tail_start..])
        }
    }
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

/// Extract the raw token body of an indirect object (`N G obj <body> endobj`) from `bytes` using
/// `probe`'s cross-reference table.
fn extract_raw_indirect_body<'a>(
    bytes: &'a [u8],
    probe: &Document,
    id: ObjectId,
) -> Option<&'a [u8]> {
    let entry = probe.reference_table.get(id.0)?;
    let offset = match *entry {
        lopdf::xref::XrefEntry::Normal { offset, generation } if generation == id.1 => {
            offset as usize
        }
        _ => return None,
    };
    if offset >= bytes.len() {
        return None;
    }
    let slice = &bytes[offset..];
    let obj_kw = slice.windows(3).position(|w| w == b"obj")?;
    let body_start = obj_kw + 3;
    let endobj_rel = slice[body_start..]
        .windows(6)
        .position(|w| w == b"endobj")?;
    let mut body = &slice[body_start..body_start + endobj_rel];
    while let Some(&first) = body.first() {
        if first.is_ascii_whitespace() {
            body = &body[1..];
        } else {
            break;
        }
    }
    while let Some(&last) = body.last() {
        if last.is_ascii_whitespace() {
            body = &body[..body.len() - 1];
        } else {
            break;
        }
    }
    Some(body)
}

/// Parses an indirect reference `N G R` at the start of `s` (skipping leading whitespace),
/// returning `((N, G), bytes_consumed)`.
fn parse_leading_ref(s: &[u8]) -> Option<(ObjectId, usize)> {
    let mut i = 0;
    while i < s.len() && s[i].is_ascii_whitespace() {
        i += 1;
    }
    let n_start = i;
    while i < s.len() && s[i].is_ascii_digit() {
        i += 1;
    }
    if i == n_start {
        return None;
    }
    let obj_num: u32 = std::str::from_utf8(&s[n_start..i]).ok()?.parse().ok()?;
    let ws1 = i;
    while i < s.len() && s[i].is_ascii_whitespace() {
        i += 1;
    }
    if i == ws1 {
        return None;
    }
    let g_start = i;
    while i < s.len() && s[i].is_ascii_digit() {
        i += 1;
    }
    if i == g_start {
        return None;
    }
    let obj_gen: u16 = std::str::from_utf8(&s[g_start..i]).ok()?.parse().ok()?;
    let ws2 = i;
    while i < s.len() && s[i].is_ascii_whitespace() {
        i += 1;
    }
    if i == ws2 || i >= s.len() || s[i] != b'R' {
        return None;
    }
    i += 1;
    if i < s.len() && !s[i].is_ascii_whitespace() && !b"[]/<>()".contains(&s[i]) {
        return None;
    }
    Some(((obj_num, obj_gen), i))
}

/// If a PDF's trailer `/ID` is an indirect reference (e.g. `/ID 12 0 R`), `lopdf`'s R2-R4 key
/// derivation (`first_file_id`) fails because it calls `trailer.get(b"ID")?.as_array()` directly.
/// Inline the referenced `/ID` array into the final trailer dictionary in a temporary copy of the
/// bytes (placed after `xref_start`, so no earlier object offset or `startxref` moves).
fn inline_indirect_file_id_in_bytes(bytes: &[u8]) -> Option<Vec<u8>> {
    let probe = Document::load_mem(bytes).ok()?;
    let id_obj = probe.trailer.get(b"ID").ok()?;
    let needs_inline = match id_obj {
        Object::Reference(_) => true,
        Object::Array(arr) => arr.iter().any(|o| matches!(o, Object::Reference(_))),
        _ => false,
    };
    if !needs_inline {
        return None;
    }

    // Resolve the raw `/ID` replacement bytes (direct `[ ... ]` with any nested refs resolved).
    let raw_replacement: Vec<u8> = match id_obj {
        Object::Reference(id_ref) => {
            let body = extract_raw_indirect_body(bytes, &probe, *id_ref)?;
            // If the indirect array itself contains indirect string refs, resolve them too.
            let mut resolved = Vec::with_capacity(body.len());
            let mut pos = 0;
            while pos < body.len() {
                if let Some((elem_ref, consumed)) = parse_leading_ref(&body[pos..]) {
                    if let Some(elem_body) = extract_raw_indirect_body(bytes, &probe, elem_ref) {
                        resolved.push(b' ');
                        resolved.extend_from_slice(elem_body);
                        pos += consumed;
                        continue;
                    }
                }
                resolved.push(body[pos]);
                pos += 1;
            }
            resolved
        }
        Object::Array(items) => {
            let mut resolved = Vec::new();
            resolved.push(b'[');
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    resolved.push(b' ');
                }
                match item {
                    Object::Reference(elem_ref) => {
                        let elem_body = extract_raw_indirect_body(bytes, &probe, *elem_ref)?;
                        resolved.extend_from_slice(elem_body);
                    }
                    Object::String(s, _) => {
                        resolved.push(b'<');
                        for &b in s {
                            resolved.extend_from_slice(format!("{b:02X}").as_bytes());
                        }
                        resolved.push(b'>');
                    }
                    _ => return None,
                }
            }
            resolved.push(b']');
            resolved
        }
        _ => return None,
    };

    // Locate the final trailer dict span (at or after probe.xref_start so no earlier offsets shift).
    let xref_start = probe.xref_start;
    if xref_start >= bytes.len() {
        return None;
    }
    let tail = &bytes[xref_start..];
    let dict_region_end = if let Some(trailer_pos) = tail.windows(7).position(|w| w == b"trailer") {
        // Classic xref table + trailer << ... >> startxref
        let after_trailer = &tail[trailer_pos..];
        let sx = after_trailer
            .windows(9)
            .position(|w| w == b"startxref")
            .unwrap_or(after_trailer.len());
        (xref_start + trailer_pos, xref_start + trailer_pos + sx)
    } else {
        // Cross-reference stream: << /Type /XRef ... >> stream
        let stm = tail.windows(6).position(|w| w == b"stream")?;
        (xref_start, xref_start + stm)
    };

    let region = &bytes[dict_region_end.0..dict_region_end.1];
    let id_key_rel = region.windows(3).position(|w| w == b"/ID")?;
    let val_start_rel = id_key_rel + 3;
    let val_tail = &region[val_start_rel..];

    let val_len = match id_obj {
        Object::Reference(_) => parse_leading_ref(val_tail)?.1,
        Object::Array(_) => {
            let open = val_tail.iter().position(|&b| b == b'[')?;
            let close = val_tail[open..].iter().position(|&b| b == b']')?;
            open + close + 1
        }
        _ => return None,
    };

    let abs_val_start = dict_region_end.0 + val_start_rel;
    let abs_val_end = abs_val_start + val_len;
    let mut patched = Vec::with_capacity(bytes.len() + raw_replacement.len());
    patched.extend_from_slice(&bytes[..abs_val_start]);
    patched.push(b' ');
    patched.extend_from_slice(&raw_replacement);
    patched.extend_from_slice(&bytes[abs_val_end..]);
    Some(patched)
}

pub(crate) fn load_lopdf_decrypted(bytes: &[u8], pw_str: &str) -> Result<Document, lopdf::Error> {
    match Document::load_mem_with_options(bytes, LoadOptions::with_password(pw_str)) {
        Ok(doc) => Ok(doc),
        Err(first_err) => {
            if let Some(patched) = inline_indirect_file_id_in_bytes(bytes) {
                if let Ok(doc) =
                    Document::load_mem_with_options(&patched, LoadOptions::with_password(pw_str))
                {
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
pub(crate) fn load_incremental_doc(
    bytes: &[u8],
    password: Option<&str>,
) -> PdfResult<lopdf::IncrementalDocument> {
    let encrypted = is_pdf_encrypted(bytes);
    let prev_doc = if encrypted {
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

/// Extracts the full `PdfProtection` from an encrypted (or permission-locked) PDF without
/// serializing decrypted bytes. Returns `Ok(None)` for genuinely unencrypted PDFs (even if an
/// unnecessary password was passed), and returns `Err` if the PDF is encrypted and its protection
/// cannot be preserved.
pub fn extract_protection(
    bytes: &[u8],
    password: Option<&str>,
) -> PdfResult<Option<PdfProtection>> {
    if password.is_none() && !has_encrypt_marker(bytes) {
        return Ok(None);
    }

    let pw_str = password.unwrap_or("");
    match load_lopdf_decrypted(bytes, pw_str) {
        Ok(mut doc) => {
            if let Some(state) = doc.encryption_state.take() {
                let file_id = resolve_file_id(&doc);
                let pdf_version = doc.version.clone();
                Ok(Some(PdfProtection {
                    state,
                    file_id,
                    pdf_version,
                }))
            } else if !doc.is_encrypted() && !doc.was_encrypted() {
                Ok(None)
            } else {
                Err(PdfError::Other(
                    "Cannot preserve original PDF encryption state for this file".into(),
                ))
            }
        }
        Err(e) => {
            if is_pdf_encrypted(bytes) {
                Err(PdfError::Other(format!(
                    "Cannot preserve original PDF encryption or permissions: {e}"
                )))
            } else {
                Ok(None)
            }
        }
    }
}

/// Decrypts a PDF for editing while preserving its full `PdfProtection` (user password, owner
/// password, permissions, cipher version, and original `/ID`).
///
/// For unprotected PDFs, returns the original bytes untouched with `None` (even if a superfluous
/// password was supplied).
/// If the PDF is encrypted or permission-locked and lopdf cannot extract its encryption state,
/// returns an error rather than silently stripping security.
pub fn decrypt_for_edit(
    bytes: &[u8],
    password: Option<&str>,
) -> PdfResult<(Vec<u8>, Option<PdfProtection>)> {
    if password.is_none() && !has_encrypt_marker(bytes) {
        return Ok((bytes.to_vec(), None));
    }

    let pw_str = password.unwrap_or("");
    match load_lopdf_decrypted(bytes, pw_str) {
        Ok(mut doc) => {
            if let Some(state) = doc.encryption_state.take() {
                let file_id = resolve_file_id(&doc);
                if let Some(ref id) = file_id {
                    doc.trailer.set(b"ID", id.clone());
                }
                let pdf_version = doc.version.clone();
                let mut plain = Vec::with_capacity(bytes.len());
                doc.save_to(&mut plain)
                    .map_err(|e| PdfError::Other(format!("Failed to serialize decrypted PDF: {e}")))?;
                Ok((
                    plain,
                    Some(PdfProtection {
                        state,
                        file_id,
                        pdf_version,
                    }),
                ))
            } else if !doc.is_encrypted() && !doc.was_encrypted() {
                Ok((bytes.to_vec(), None))
            } else {
                Err(PdfError::Other(
                    "Cannot preserve original PDF encryption state for this file".into(),
                ))
            }
        }
        Err(e) => {
            if is_pdf_encrypted(bytes) {
                Err(PdfError::Other(format!(
                    "Cannot preserve original PDF encryption or permissions: {e}"
                )))
            } else {
                Ok((bytes.to_vec(), None))
            }
        }
    }
}

/// Decrypts a PDF for read-only inspection (e.g. scan detection, preview, space audit, or
/// intentional password removal/replacement). Falls back to PDFium `FPDF_REMOVE_SECURITY` when
/// lopdf cannot decrypt an exotic encryption scheme.
pub fn decrypt_for_read(bytes: &[u8], password: Option<&str>) -> PdfResult<(Vec<u8>, bool)> {
    if password.is_none() && !has_encrypt_marker(bytes) {
        return Ok((bytes.to_vec(), false));
    }
    if let Ok((plain, prot)) = decrypt_for_edit(bytes, password) {
        return Ok((plain, prot.is_some()));
    }
    let plain = with_pdfium(|api| {
        let doc = OwnedDoc::from_bytes(api, bytes.to_vec(), password)?;
        doc.save_to_bytes_decrypted()
    })?;
    Ok((plain, true))
}

/// Re-applies the captured `PdfProtection` (exact `/Encrypt` state, original `/ID`, and version)
/// onto decrypted PDF bytes.
pub fn reapply_protection(plain_pdf_bytes: &[u8], prot: &PdfProtection) -> PdfResult<Vec<u8>> {
    let mut doc = Document::load_mem(plain_pdf_bytes)
        .map_err(|e| PdfError::Other(format!("lopdf load_mem failed while re-encrypting: {e}")))?;
    apply_protection_file_id(&mut doc, prot);
    if parse_pdf_version(&prot.pdf_version) > parse_pdf_version(&doc.version) {
        doc.version = prot.pdf_version.clone();
    }
    doc.encrypt(&prot.state)
        .map_err(|e| PdfError::Other(format!("Failed to re-apply original PDF protection: {e}")))?;
    let mut out = Vec::with_capacity(plain_pdf_bytes.len() + 1024);
    doc.save_to(&mut out)
        .map_err(|e| PdfError::Other(format!("lopdf save_to failed while re-encrypting: {e}")))?;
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
