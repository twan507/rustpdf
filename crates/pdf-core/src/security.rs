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

/// Post-save verification for PDFium in-place edits and re-encrypted outputs: ensures an encrypted
/// document remains encrypted, reopens with the original password, still rejects opening without a
/// password if it previously required one, and preserves its PDF permissions flags.
pub(crate) fn verify_pdfium_saved_protection(
    api: &PdfiumApi,
    orig_was_encrypted: bool,
    orig_needs_user_pw: bool,
    orig_perms: u32,
    saved_bytes: &[u8],
    password: Option<&str>,
) -> PdfResult<()> {
    if !orig_was_encrypted {
        return Ok(());
    }
    if orig_needs_user_pw
        && OwnedDoc::from_bytes(api, saved_bytes.to_vec(), None).is_ok()
    {
        return Err(PdfError::Other(
            "Saved PDF lost its open password protection".into(),
        ));
    }
    let reopened = OwnedDoc::from_bytes(api, saved_bytes.to_vec(), password).map_err(|e| {
        PdfError::Other(format!(
            "Saved encrypted PDF failed verification reopen: {e}"
        ))
    })?;
    if !reopened.is_encrypted() {
        return Err(PdfError::Other(
            "Saved PDF lost its original encryption/permissions protection".into(),
        ));
    }
    if reopened.doc_permissions() != orig_perms {
        return Err(PdfError::Other(format!(
            "Saved PDF permissions changed (0x{:08X} -> 0x{:08X})",
            orig_perms,
            reopened.doc_permissions()
        )));
    }
    Ok(())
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
    let entry = probe.reference_table.get(id.0)?;
    match *entry {
        lopdf::xref::XrefEntry::Normal { offset, generation } if generation == id.1 => {
            let off = offset as usize;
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
    let entry = probe.reference_table.get(id.0)?;
    let container_num = match *entry {
        lopdf::xref::XrefEntry::Compressed { container, .. } => container,
        _ => return None,
    };
    let container_id = (container_num, 0);
    let container_entry = probe.reference_table.get(container_num)?;
    let off = match *container_entry {
        lopdf::xref::XrefEntry::Normal { offset, generation } if generation == 0 => offset as usize,
        _ => return None,
    };
    if off >= bytes.len() {
        return None;
    }
    // Find end of the container object via sorted xref offsets (never truncating on `endobj` inside stream!).
    let mut next_off = bytes.len();
    for e in probe.reference_table.entries.values() {
        if let lopdf::xref::XrefEntry::Normal { offset, .. } = *e {
            let o = offset as usize;
            if o > off && o < next_off {
                next_off = o;
            }
        }
    }
    if probe.xref_start > off && probe.xref_start < next_off {
        next_off = probe.xref_start;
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
    // Owner-only PDF auto-decrypted by `Document::load_mem(bytes)`: recover raw dict via recorded id.
    let enc_ref = probe
        .encryption_state
        .as_ref()
        .and_then(|s| s.encrypt_object_id())?;
    let raw = parse_unencrypted_indirect_object(bytes, probe, enc_ref)?;
    let dict = raw.as_dict().ok()?.clone();
    Some((dict, Some(enc_ref)))
}

/// Validates that `lopdf` can faithfully reproduce this `/Encrypt` dictionary and normalizes
/// omitted V4/V5 `/StmF` and `/StrF` entries to explicit `/Identity` (ISO 32000-1 Table 20) so
/// `lopdf::EncryptionState::encode()` never writes an invalid empty name `/`.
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
    if enc_dict.has(b"EFF") {
        return Err(PdfError::Other(
            "Cannot preserve PDF encryption with /EFF (Embedded File Filter) in this operation"
                .into(),
        ));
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
                if !matches!(cfm, b"V2" | b"AESV2" | b"AESV3" | b"Identity") {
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

/// Appends a zero-object incremental trailer at the end of a temporary copy of `bytes` carrying
/// the resolved direct `/ID` array and `/Prev <orig_xref_start>`. Never shifts any byte offset
/// inside `0..bytes.len()`, so it works on linearized PDFs, files with `/IDTree`, and XRefStm.
fn append_resolved_id_trailer_for_lopdf(bytes: &[u8]) -> Option<(Vec<u8>, usize, Object)> {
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
    let info_ref = probe
        .trailer
        .get(b"Info")
        .ok()
        .and_then(|o| o.as_reference().ok());

    let mut patched = bytes.to_vec();
    if !patched.ends_with(b"\n") {
        patched.push(b'\n');
    }
    let new_xref_off = patched.len();
    patched.extend_from_slice(b"xref\n0 1\n0000000000 65535 f \ntrailer\n<< ");
    patched.extend_from_slice(format!("/Size {size} /Root {} {} R ", root_ref.0, root_ref.1).as_bytes());
    if let Some(er) = enc_ref {
        patched.extend_from_slice(format!("/Encrypt {} {} R ", er.0, er.1).as_bytes());
    }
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

    let (mut raw_enc_dict, _enc_ref) = extract_raw_encrypt_dict(bytes, &probe).ok_or_else(|| {
        PdfError::Other("Cannot preserve original PDF encryption: missing /Encrypt dictionary".into())
    })?;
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

/// Re-applies the captured `PdfProtection` (exact `/Encrypt` state, original `/ID`, and version)
/// onto decrypted PDF bytes.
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

    // Guarantee V4/V5 `/StmF` and `/StrF` are never emitted as empty names `/`.
    if let Ok(Object::Reference(enc_ref)) = doc.trailer.get(b"Encrypt").cloned() {
        if let Ok(enc_dict) = doc.get_dictionary_mut(enc_ref) {
            for key in [b"StmF".as_slice(), b"StrF".as_slice()] {
                if matches!(enc_dict.get(key), Ok(Object::Name(n)) if n.is_empty()) {
                    enc_dict.set(key, Object::Name(b"Identity".to_vec()));
                }
            }
        }
    }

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
