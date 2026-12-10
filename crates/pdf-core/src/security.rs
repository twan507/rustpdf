use crate::pdfium_ffi::{OwnedDoc, PdfiumApi};
use crate::types::{PdfError, PdfMetadataInfo, PdfMetadataUpdate, PdfResult};
use lopdf::encryption::crypt_filters::{Aes128CryptFilter, CryptFilter};
use lopdf::{Dictionary, Document, EncryptionState, EncryptionVersion, Object, Permissions, StringFormat};
use rand::RngExt as _;
use std::collections::BTreeMap;
use std::ffi::{c_ulong, c_void, CString};
use std::sync::Arc;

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

pub fn encrypt_pdf_bytes(
    clean_pdf_bytes: &[u8],
    user_password: &str,
    owner_password: &str,
) -> PdfResult<Vec<u8>> {
    let mut doc = Document::load_mem(clean_pdf_bytes)
        .map_err(|e| PdfError::Other(format!("lopdf load_mem failed: {e}")))?;

    if doc.trailer.get(b"ID").is_err() {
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

    let crypt_filter: Arc<dyn CryptFilter> = Arc::new(Aes128CryptFilter);
    let version = EncryptionVersion::V4 {
        document: &doc,
        encrypt_metadata: true,
        crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), crypt_filter)]),
        stream_filter: b"StdCF".to_vec(),
        string_filter: b"StdCF".to_vec(),
        owner_password: owner,
        user_password,
        permissions,
    };

    let state = EncryptionState::try_from(version)
        .map_err(|e| PdfError::Other(format!("EncryptionState error: {e}")))?;
    doc.encrypt(&state)
        .map_err(|e| PdfError::Other(format!("lopdf encrypt error: {e}")))?;

    let mut out = Vec::with_capacity(clean_pdf_bytes.len() + 1024);
    doc.save_to(&mut out)
        .map_err(|e| PdfError::Other(format!("lopdf save_to failed: {e}")))?;
    Ok(out)
}
