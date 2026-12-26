use crate::coords::xobject_placement_matrix;
use crate::draw_font::{along, FontSet};
use crate::fonts;
use crate::render;
use crate::organize::append_image_page;
use crate::pdfium_ffi::{
    with_pdfium, OwnedDoc, OwnedPage, PdfiumApi, FPDF_ANNOT_WIDGET, FPDF_BITMAP_BGRA,
};
use crate::render::render_page_bgra;
use crate::types::{
    CombinePage, PageNumberConfig, PdfError, PdfResult, WatermarkConfig,
};
use lopdf::{Dictionary, Document as LoDocument, Object, ObjectId, Stream, StringFormat};
use std::collections::{hash_map::Entry, HashMap, HashSet};
use std::ffi::{c_double, c_float, c_int, c_uint, c_ulong, c_void};
use std::sync::Arc;

pub fn split_pdf_by_ranges(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    ranges: &[Vec<usize>],
) -> PdfResult<Vec<Vec<u8>>> {
    let total = doc.page_count();
    let mut outputs = Vec::with_capacity(ranges.len());
    for group in ranges {
        if group.is_empty() {
            continue;
        }
        let out_doc = OwnedDoc::new_empty(api)?;
        let indices: Vec<c_int> = group
            .iter()
            .filter(|&&p| p < total)
            .map(|&p| p as c_int)
            .collect();
        if indices.is_empty() {
            return Err(PdfError::Other("Split range contains no valid pages".into()));
        }
        let ok = unsafe {
            (api.fpdf_import_pages_by_index)(
                out_doc.doc,
                doc.doc,
                indices.as_ptr(),
                indices.len() as c_ulong,
                0,
            )
        };
        if ok == 0 {
            return Err(PdfError::Other("FPDF_ImportPagesByIndex failed".into()));
        }
        outputs.push(out_doc.save_to_bytes()?);
    }
    Ok(outputs)
}

pub fn extract_pages(api: &PdfiumApi, doc: &OwnedDoc, pages: &[usize]) -> PdfResult<Vec<u8>> {
    let total = doc.page_count();
    let indices: Vec<c_int> = pages
        .iter()
        .filter(|&&p| p < total)
        .map(|&p| p as c_int)
        .collect();
    if indices.is_empty() {
        return Err(PdfError::Other("No valid pages selected for extraction".into()));
    }
    let out_doc = OwnedDoc::new_empty(api)?;
    let ok = unsafe {
        (api.fpdf_import_pages_by_index)(
            out_doc.doc,
            doc.doc,
            indices.as_ptr(),
            indices.len() as c_ulong,
            0,
        )
    };
    if ok == 0 {
        return Err(PdfError::Other("FPDF_ImportPagesByIndex failed".into()));
    }
    out_doc.save_to_bytes()
}

pub struct CombineSource<'a> {
    pub doc_id: &'a str,
    pub file_name: &'a str,
    pub bytes: Arc<Vec<u8>>,
    pub password: Option<&'a str>,
    pub is_encrypted: bool,
}

fn inspect_page_annots(api: &PdfiumApi, doc: &OwnedDoc, page_index: usize) -> (bool, bool) {
    let Ok(page) = OwnedPage::load(api, doc.doc, page_index) else {
        return (false, false);
    };
    let count = unsafe { (api.fpdf_page_get_annot_count)(page.page) }.max(0);
    if count == 0 {
        return (false, false);
    }
    for i in 0..count {
        let annot = unsafe { (api.fpdf_page_get_annot)(page.page, i) };
        if annot.is_null() {
            continue;
        }
        let subtype = unsafe { (api.fpdf_annot_get_subtype)(annot) };
        unsafe { (api.fpdf_page_close_annot)(annot) };
        if subtype == FPDF_ANNOT_WIDGET {
            return (true, true);
        }
    }
    (true, false)
}

fn clone_object_between_docs(
    src: &LoDocument,
    dst: &mut LoDocument,
    obj: &Object,
    id_map: &mut HashMap<ObjectId, ObjectId>,
    depth: usize,
) -> Object {
    if depth > 32 {
        return Object::Null;
    }
    match obj {
        Object::Reference(src_id) => {
            if let Some(&dst_id) = id_map.get(src_id) {
                return Object::Reference(dst_id);
            }
            let dst_id = dst.new_object_id();
            id_map.insert(*src_id, dst_id);
            if let Ok(inner) = src.get_object(*src_id) {
                let cloned = clone_object_between_docs(src, dst, inner, id_map, depth + 1);
                dst.objects.insert(dst_id, cloned);
            }
            Object::Reference(dst_id)
        }
        Object::Dictionary(d) => {
            let mut out = Dictionary::new();
            for (k, v) in d.iter() {
                out.set(
                    k.clone(),
                    clone_object_between_docs(src, dst, v, id_map, depth + 1),
                );
            }
            Object::Dictionary(out)
        }
        Object::Array(arr) => Object::Array(
            arr.iter()
                .map(|item| clone_object_between_docs(src, dst, item, id_map, depth + 1))
                .collect(),
        ),
        Object::Stream(st) => {
            let mut out_dict = Dictionary::new();
            for (k, v) in st.dict.iter() {
                out_dict.set(
                    k.clone(),
                    clone_object_between_docs(src, dst, v, id_map, depth + 1),
                );
            }
            Object::Stream(Stream::new(out_dict, st.content.clone()))
        }
        other => other.clone(),
    }
}

fn decode_field_name(obj: &Object) -> String {
    match obj {
        Object::String(bytes, _) => {
            if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
                let units: Vec<u16> = bytes[2..]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| u16::from_be_bytes([c[0], c[1]]))
                    .collect();
                String::from_utf16_lossy(&units)
            } else {
                String::from_utf8_lossy(bytes).into_owned()
            }
        }
        _ => String::new(),
    }
}

fn encode_field_name(name: &str) -> Object {
    if name.is_ascii() {
        Object::String(name.as_bytes().to_vec(), StringFormat::Literal)
    } else {
        let mut out = Vec::with_capacity(2 + name.len() * 2);
        out.push(0xFE);
        out.push(0xFF);
        for u in name.encode_utf16() {
            out.extend_from_slice(&u.to_be_bytes());
        }
        Object::String(out, StringFormat::Literal)
    }
}

fn collect_object_refs(obj: &Object, out: &mut HashSet<ObjectId>) {
    match obj {
        Object::Reference(id) => {
            out.insert(*id);
        }
        Object::Array(arr) => {
            for item in arr {
                collect_object_refs(item, out);
            }
        }
        Object::Dictionary(d) => {
            for (_, v) in d.iter() {
                collect_object_refs(v, out);
            }
        }
        Object::Stream(s) => {
            for (_, v) in s.dict.iter() {
                collect_object_refs(v, out);
            }
        }
        _ => {}
    }
}

fn widget_has_normal_appearance(doc: &LoDocument, dict: &Dictionary) -> bool {
    let Ok(ap_obj) = dict.get(b"AP") else {
        return false;
    };
    let ap_dict = match ap_obj {
        Object::Dictionary(d) => Some(d),
        Object::Reference(id) => doc.get_dictionary(*id).ok(),
        _ => None,
    };
    ap_dict.is_some_and(|d| d.has(b"N"))
}

/// Separates shared `/Annots` arrays & annotations on repeated pages and rebuilds
/// `/Catalog /AcroForm` when combined documents contain form or signature widgets:
/// - From the 2nd occurrence of a shared page onward, clones `/Annots` arrays and shallow-clones
///   all annotation dicts (including linked `/Popup` objects) so editing/deleting annotations on
///   one copy never affects another, while heavy shared objects (`/AP`, images, fonts) remain shared.
/// - Rewrites `/P` to the owning page and remaps intra-page `/Popup`, `/Parent` (non-widget),
///   and `/IRT` references onto each page's own cloned annotation IDs.
/// - When form/signature widgets exist: flattens `/Parent` inheritance, disambiguates `/T` names,
///   converts `/FT /Sig` widgets with `/AP` to visible `/Stamp` annotations (dropping empty `/Sig`
///   widgets), merges `/AcroForm /DR` resources, and sets `/NeedAppearances true` if needed.
fn repair_combined_annots_and_acroform(
    out_bytes: &[u8],
    any_widgets: bool,
    source_plain_docs: &[Arc<Vec<u8>>],
) -> PdfResult<Vec<u8>> {
    let mut lo_doc = LoDocument::load_mem(out_bytes).map_err(|e| {
        PdfError::Other(format!(
            "lopdf load_mem failed while combining annotations/forms: {e}"
        ))
    })?;

    let mut merged_dr_fonts = Dictionary::new();
    let mut merged_dr_extra = Dictionary::new();
    let mut default_da: Option<Object> = None;

    if any_widgets {
        for src_bytes in source_plain_docs {
            let Ok(src_doc) = LoDocument::load_mem(src_bytes) else {
                continue;
            };
            let Ok(catalog) = src_doc.catalog() else {
                continue;
            };
            let acro_dict = match catalog.get(b"AcroForm") {
                Ok(Object::Dictionary(d)) => Some(d),
                Ok(Object::Reference(id)) => src_doc.get_dictionary(*id).ok(),
                _ => None,
            };
            let Some(acro) = acro_dict else {
                continue;
            };
            let mut id_map = HashMap::new();
            if default_da.is_none() {
                if let Ok(da) = acro.get(b"DA") {
                    default_da =
                        Some(clone_object_between_docs(&src_doc, &mut lo_doc, da, &mut id_map, 0));
                }
            }
            let dr_dict = match acro.get(b"DR") {
                Ok(Object::Dictionary(d)) => Some(d),
                Ok(Object::Reference(id)) => src_doc.get_dictionary(*id).ok(),
                _ => None,
            };
            if let Some(dr) = dr_dict {
                let font_dict = match dr.get(b"Font") {
                    Ok(Object::Dictionary(d)) => Some(d),
                    Ok(Object::Reference(id)) => src_doc.get_dictionary(*id).ok(),
                    _ => None,
                };
                if let Some(fonts) = font_dict {
                    for (fname, fval) in fonts.iter() {
                        if !merged_dr_fonts.has(fname) {
                            let cloned = clone_object_between_docs(
                                &src_doc,
                                &mut lo_doc,
                                fval,
                                &mut id_map,
                                0,
                            );
                            merged_dr_fonts.set(fname.clone(), cloned);
                        }
                    }
                }
                for (k, v) in dr.iter() {
                    if k == b"Font" || merged_dr_extra.has(k) {
                        continue;
                    }
                    let cloned =
                        clone_object_between_docs(&src_doc, &mut lo_doc, v, &mut id_map, 0);
                    merged_dr_extra.set(k.clone(), cloned);
                }
            }
        }
    }

    let pages_map = lo_doc.get_pages();
    let mut seen_annots_arrays: HashSet<ObjectId> = HashSet::new();
    let mut seen_annot_ids: HashSet<ObjectId> = HashSet::new();
    let mut used_field_names: HashSet<String> = HashSet::new();
    let mut acro_fields: Vec<Object> = Vec::new();
    let mut removed_sig_widgets: Vec<ObjectId> = Vec::new();
    let mut detached_sig_vals: Vec<ObjectId> = Vec::new();
    let mut any_missing_ap = false;

    const INHERITABLE_KEYS: &[&[u8]] = &[
        b"FT",
        b"V",
        b"DV",
        b"DA",
        b"Q",
        b"Ff",
        b"Opt",
        b"MaxLen",
    ];

    for (page_num, page_id) in pages_map {
        let annots_entry = lo_doc
            .get_dictionary(page_id)
            .ok()
            .and_then(|d| d.get(b"Annots").ok())
            .cloned();
        let Some(annots_obj) = annots_entry else {
            continue;
        };

        let (annots_arr, annots_indirect_id) = match annots_obj {
            Object::Array(arr) => (arr, None),
            Object::Reference(arr_id) => {
                let Ok(Object::Array(arr)) = lo_doc.get_object(arr_id).cloned() else {
                    continue;
                };
                (arr, Some(arr_id))
            }
            _ => continue,
        };

        // Pass 1: shallow-clone any annotation already owned by an earlier page,
        // keeping heavy referenced objects (/AP streams, images, fonts) shared.
        let mut page_annot_remap: HashMap<ObjectId, ObjectId> = HashMap::new();
        let mut page_owned_ids: HashSet<ObjectId> = HashSet::new();
        let mut cloned_ids: Vec<ObjectId> = Vec::new();
        let mut uncloned_ids: Vec<ObjectId> = Vec::new();

        for item in &annots_arr {
            let Object::Reference(orig_id) = *item else {
                continue;
            };
            if seen_annot_ids.contains(&orig_id) {
                if let Entry::Vacant(vac) = page_annot_remap.entry(orig_id) {
                    if let Ok(orig_dict) = lo_doc.get_dictionary(orig_id).cloned() {
                        let new_id = lo_doc.add_object(Object::Dictionary(orig_dict));
                        vac.insert(new_id);
                        page_owned_ids.insert(new_id);
                        cloned_ids.push(new_id);
                    }
                }
            } else if page_owned_ids.insert(orig_id) {
                uncloned_ids.push(orig_id);
            }
        }

        // Also track /Popup targets referenced by uncloned annotations (even if omitted from /Annots)
        // so subsequent copies of this page know those popups are already claimed by an earlier page.
        let mut uncloned_idx = 0usize;
        while uncloned_idx < uncloned_ids.len() {
            let aid = uncloned_ids[uncloned_idx];
            uncloned_idx += 1;
            let pop_ref = lo_doc
                .get_dictionary(aid)
                .ok()
                .and_then(|d| d.get(b"Popup").ok())
                .and_then(|o| o.as_reference().ok());
            if let Some(pop_id) = pop_ref {
                if seen_annot_ids.contains(&pop_id) {
                    if let Entry::Vacant(vac) = page_annot_remap.entry(pop_id) {
                        if let Ok(pop_dict) = lo_doc.get_dictionary(pop_id).cloned() {
                            let new_pop_id = lo_doc.add_object(Object::Dictionary(pop_dict));
                            vac.insert(new_pop_id);
                            page_owned_ids.insert(new_pop_id);
                            cloned_ids.push(new_pop_id);
                        }
                    }
                } else if page_owned_ids.insert(pop_id) {
                    uncloned_ids.push(pop_id);
                }
            }
        }

        // Clone any /Popup referenced by cloned annotations that was not itself in /Annots.
        let mut cloned_idx = 0usize;
        while cloned_idx < cloned_ids.len() {
            let cid = cloned_ids[cloned_idx];
            cloned_idx += 1;
            let pop_ref = lo_doc
                .get_dictionary(cid)
                .ok()
                .and_then(|d| d.get(b"Popup").ok())
                .and_then(|o| o.as_reference().ok());
            if let Some(pop_id) = pop_ref {
                if let Entry::Vacant(vac) = page_annot_remap.entry(pop_id) {
                    if let Ok(pop_dict) = lo_doc.get_dictionary(pop_id).cloned() {
                        let new_pop_id = lo_doc.add_object(Object::Dictionary(pop_dict));
                        vac.insert(new_pop_id);
                        page_owned_ids.insert(new_pop_id);
                        cloned_ids.push(new_pop_id);
                    }
                }
            }
        }

        // Pass 2: fix /P on uncloned annotations (PDFium may have left /P pointing to a wrong page
        // or left /Popup's /Parent pointing to a stale source object ID), and remap /P, /Popup,
        // /IRT, and non-widget /Parent on every cloned annotation on this page.
        let mut popup_parents_to_fix: Vec<(ObjectId, ObjectId)> = Vec::new();

        for &aid in &uncloned_ids {
            if let Ok(d) = lo_doc.get_dictionary_mut(aid) {
                if d.has(b"P") {
                    d.set(b"P", Object::Reference(page_id));
                }
                match d.get_mut(b"Popup") {
                    Ok(Object::Reference(pop_id)) => {
                        if let Some(&mapped) = page_annot_remap.get(pop_id) {
                            *pop_id = mapped;
                        }
                        popup_parents_to_fix.push((*pop_id, aid));
                    }
                    Ok(Object::Dictionary(pop_dict)) => {
                        pop_dict.set(b"P", Object::Reference(page_id));
                        pop_dict.set(b"Parent", Object::Reference(aid));
                    }
                    _ => {}
                }
            }
        }

        for &cid in &cloned_ids {
            let is_widget = lo_doc
                .get_dictionary(cid)
                .ok()
                .and_then(|d| d.get(b"Subtype").ok())
                .and_then(|o| o.as_name().ok())
                .is_some_and(|n| n == b"Widget");
            if let Ok(d) = lo_doc.get_dictionary_mut(cid) {
                d.set(b"P", Object::Reference(page_id));
                match d.get_mut(b"Popup") {
                    Ok(Object::Reference(target)) => {
                        if let Some(&mapped) = page_annot_remap.get(target) {
                            *target = mapped;
                        }
                        popup_parents_to_fix.push((*target, cid));
                    }
                    Ok(Object::Dictionary(pop_dict)) => {
                        pop_dict.set(b"P", Object::Reference(page_id));
                        pop_dict.set(b"Parent", Object::Reference(cid));
                    }
                    _ => {}
                }
                if let Ok(Object::Reference(irt_ref)) = d.get_mut(b"IRT") {
                    if let Some(&mapped) = page_annot_remap.get(irt_ref) {
                        *irt_ref = mapped;
                    }
                }
                if !is_widget {
                    if let Ok(Object::Reference(parent_ref)) = d.get_mut(b"Parent") {
                        if let Some(&mapped) = page_annot_remap.get(parent_ref) {
                            *parent_ref = mapped;
                        }
                    }
                }
            }
        }

        // Ensure every referenced /Popup points its /Parent back to its owning markup annotation
        // and its /P to this page (also heals PDFium's FPDF_ImportPagesByIndex skipping /Parent).
        for (pop_id, owner_id) in popup_parents_to_fix {
            if let Ok(pop_dict) = lo_doc.get_dictionary_mut(pop_id) {
                pop_dict.set(b"Parent", Object::Reference(owner_id));
                pop_dict.set(b"P", Object::Reference(page_id));
            }
        }

        // Pass 3: rebuild /Annots and run widget/AcroForm/signature handling.
        let mut new_annots: Vec<Object> = Vec::with_capacity(annots_arr.len());
        let mut page_annots_changed = false;

        for (annot_pos, item) in annots_arr.into_iter().enumerate() {
            let Object::Reference(orig_annot_id) = item else {
                if let Object::Dictionary(mut d) = item {
                    if d.has(b"P") {
                        d.set(b"P", Object::Reference(page_id));
                        page_annots_changed = true;
                    }
                    new_annots.push(Object::Dictionary(d));
                } else {
                    new_annots.push(item);
                }
                continue;
            };
            let annot_id = page_annot_remap
                .get(&orig_annot_id)
                .copied()
                .unwrap_or(orig_annot_id);
            if annot_id != orig_annot_id {
                page_annots_changed = true;
            }

            let is_widget = any_widgets
                && lo_doc
                    .get_dictionary(annot_id)
                    .ok()
                    .and_then(|d| d.get(b"Subtype").ok())
                    .and_then(|o| o.as_name().ok())
                    .is_some_and(|n| n == b"Widget");
            if !is_widget {
                new_annots.push(Object::Reference(annot_id));
                continue;
            }

            let widget_id = annot_id;

            // Collect inherited properties and qualified field name from any /Parent chain.
            let mut inherited: Vec<(&[u8], Object)> = Vec::new();
            let mut name_parts: Vec<String> = Vec::new();
            let mut cur_id_opt = Some(widget_id);
            let mut visited_parents: HashSet<ObjectId> = HashSet::new();
            let mut is_self = true;
            while let Some(cid) = cur_id_opt {
                if !visited_parents.insert(cid) {
                    break;
                }
                let Ok(d) = lo_doc.get_dictionary(cid) else {
                    break;
                };
                if let Ok(t_obj) = d.get(b"T") {
                    let s = decode_field_name(t_obj);
                    if !s.is_empty() {
                        name_parts.push(s);
                    }
                }
                if !is_self {
                    for &key in INHERITABLE_KEYS {
                        if !inherited.iter().any(|(k, _)| *k == key) {
                            if let Ok(val) = d.get(key) {
                                inherited.push((key, val.clone()));
                            }
                        }
                    }
                }
                cur_id_opt = d.get(b"Parent").ok().and_then(|o| o.as_reference().ok());
                is_self = false;
            }
            name_parts.reverse();

            // Apply inherited properties onto widget_id and detach /Parent.
            if let Ok(wdict) = lo_doc.get_dictionary_mut(widget_id) {
                for (key, val) in inherited {
                    if !wdict.has(key) {
                        wdict.set(key, val);
                    }
                }
                wdict.remove(b"Parent");
            }

            let field_type = lo_doc
                .get_dictionary(widget_id)
                .ok()
                .and_then(|d| d.get(b"FT").ok())
                .and_then(|o| o.as_name().ok())
                .map(|n| n.to_vec());

            if field_type.as_deref() == Some(b"Sig") {
                if let Ok(wdict) = lo_doc.get_dictionary(widget_id) {
                    if let Ok(Object::Reference(sig_ref)) = wdict.get(b"V") {
                        detached_sig_vals.push(*sig_ref);
                    }
                }
                let has_ap = lo_doc
                    .get_dictionary(widget_id)
                    .ok()
                    .is_some_and(|d| widget_has_normal_appearance(&lo_doc, d));
                if has_ap {
                    if let Ok(wdict) = lo_doc.get_dictionary_mut(widget_id) {
                        wdict.set(b"Type", Object::Name(b"Annot".to_vec()));
                        wdict.set(b"Subtype", Object::Name(b"Stamp".to_vec()));
                        wdict.set(b"P", Object::Reference(page_id));
                        for key in [
                            b"FT".as_slice(),
                            b"V".as_slice(),
                            b"T".as_slice(),
                            b"TU".as_slice(),
                            b"TM".as_slice(),
                            b"Ff".as_slice(),
                            b"Parent".as_slice(),
                            b"Lock".as_slice(),
                            b"SV".as_slice(),
                            b"DA".as_slice(),
                            b"Q".as_slice(),
                            b"MK".as_slice(),
                            b"H".as_slice(),
                            b"AA".as_slice(),
                        ] {
                            wdict.remove(key);
                        }
                    }
                    new_annots.push(Object::Reference(widget_id));
                } else {
                    removed_sig_widgets.push(widget_id);
                    page_annots_changed = true;
                }
                continue;
            }

            let has_ap = lo_doc
                .get_dictionary(widget_id)
                .ok()
                .is_some_and(|d| widget_has_normal_appearance(&lo_doc, d));
            if !has_ap {
                any_missing_ap = true;
            }

            let base_name = if name_parts.is_empty() {
                format!("Field_{page_num}_{annot_pos}")
            } else {
                name_parts.join(".")
            };
            let unique_name = if used_field_names.insert(base_name.clone()) {
                base_name
            } else {
                let mut suffix = 2usize;
                loop {
                    let cand = format!("{base_name}_{suffix}");
                    if used_field_names.insert(cand.clone()) {
                        break cand;
                    }
                    suffix += 1;
                }
            };

            if let Ok(wdict) = lo_doc.get_dictionary_mut(widget_id) {
                wdict.set(b"P", Object::Reference(page_id));
                wdict.set(b"T", encode_field_name(&unique_name));
                if !has_ap && !wdict.has(b"DA") {
                    let da_val = default_da
                        .clone()
                        .unwrap_or_else(|| Object::string_literal("/Helv 12 Tf 0 g"));
                    wdict.set(b"DA", da_val);
                }
            }

            new_annots.push(Object::Reference(widget_id));
            acro_fields.push(Object::Reference(widget_id));
        }

        if let Some(arr_id) = annots_indirect_id {
            let need_clone = !seen_annots_arrays.insert(arr_id);
            if need_clone || page_annots_changed {
                if new_annots.is_empty() {
                    if let Ok(pd) = lo_doc.get_dictionary_mut(page_id) {
                        pd.remove(b"Annots");
                    }
                } else if need_clone {
                    let new_arr_id = lo_doc.add_object(Object::Array(new_annots));
                    seen_annots_arrays.insert(new_arr_id);
                    if let Ok(pd) = lo_doc.get_dictionary_mut(page_id) {
                        pd.set(b"Annots", Object::Reference(new_arr_id));
                    }
                } else {
                    lo_doc.objects.insert(arr_id, Object::Array(new_annots));
                }
            }
        } else if page_annots_changed {
            if let Ok(pd) = lo_doc.get_dictionary_mut(page_id) {
                if new_annots.is_empty() {
                    pd.remove(b"Annots");
                } else {
                    pd.set(b"Annots", Object::Array(new_annots));
                }
            }
        }

        seen_annot_ids.extend(page_owned_ids);
    }

    if !acro_fields.is_empty() {
        if !merged_dr_fonts.has(b"Helv") {
            let mut helv = Dictionary::new();
            helv.set(b"Type", Object::Name(b"Font".to_vec()));
            helv.set(b"Subtype", Object::Name(b"Type1".to_vec()));
            helv.set(b"BaseFont", Object::Name(b"Helvetica".to_vec()));
            helv.set(b"Encoding", Object::Name(b"WinAnsiEncoding".to_vec()));
            let helv_id = lo_doc.add_object(helv);
            merged_dr_fonts.set(b"Helv", Object::Reference(helv_id));
        }

        let mut dr_dict = merged_dr_extra;
        dr_dict.set(b"Font", Object::Dictionary(merged_dr_fonts));

        let mut acro_dict = Dictionary::new();
        acro_dict.set(b"Fields", Object::Array(acro_fields));
        acro_dict.set(b"DR", Object::Dictionary(dr_dict));
        acro_dict.set(
            b"DA",
            default_da.unwrap_or_else(|| Object::string_literal("/Helv 0 Tf 0 g")),
        );
        if any_missing_ap {
            acro_dict.set(b"NeedAppearances", Object::Boolean(true));
        }
        let acro_id = lo_doc.add_object(acro_dict);
        if let Ok(Object::Reference(root_id)) = lo_doc.trailer.get(b"Root").cloned() {
            if let Ok(catalog) = lo_doc.get_dictionary_mut(root_id) {
                catalog.set(b"AcroForm", Object::Reference(acro_id));
            }
        }
    }

    if !removed_sig_widgets.is_empty() || !detached_sig_vals.is_empty() {
        for pass_ids in [&removed_sig_widgets, &detached_sig_vals] {
            if pass_ids.is_empty() {
                continue;
            }
            let mut all_refs = HashSet::new();
            for obj in lo_doc.objects.values() {
                collect_object_refs(obj, &mut all_refs);
            }
            for (_, v) in lo_doc.trailer.iter() {
                collect_object_refs(v, &mut all_refs);
            }
            for &oid in pass_ids {
                if !all_refs.contains(&oid) {
                    lo_doc.objects.remove(&oid);
                }
            }
        }
    }

    let mut out = Vec::with_capacity(out_bytes.len() + 2048);
    lo_doc.save_to(&mut out).map_err(|e| {
        PdfError::Other(format!(
            "lopdf save_to failed while combining annotations/forms: {e}"
        ))
    })?;
    Ok(out)
}

/// Combines arbitrary pages (interleaved, repeated, rotated) from multiple open PDF sources
/// while importing each unique source at most ONCE via `FPDF_ImportPagesByIndex` so shared
/// fonts and images are never duplicated across interleaved pages.
pub fn combine_pages(sources: &[CombineSource<'_>], pages: &[CombinePage]) -> PdfResult<Vec<u8>> {
    if pages.is_empty() {
        return Err(PdfError::Other("No pages specified to combine".into()));
    }

    let src_map: HashMap<&str, usize> = sources
        .iter()
        .enumerate()
        .map(|(idx, s)| (s.doc_id, idx))
        .collect();

    let (out_bytes, any_widgets, any_repeated_pages_with_annots, widget_source_plain_bytes) =
        with_pdfium(|api| {
            let mut src_docs = Vec::with_capacity(sources.len());
            for src in sources {
                let doc = OwnedDoc::from_arc_bytes(api, Arc::clone(&src.bytes), src.password)
                    .map_err(|e| PdfError::Other(format!("Failed to load {}: {}", src.file_name, e)))?;
                src_docs.push(doc);
            }

            let mut per_source_picks: Vec<Vec<(usize, usize, i32)>> = vec![Vec::new(); sources.len()];
            for (final_pos, pick) in pages.iter().enumerate() {
                let &s_idx = src_map
                    .get(pick.doc_id.as_str())
                    .ok_or_else(|| PdfError::DocNotFound(pick.doc_id.clone()))?;
                let total = src_docs[s_idx].page_count();
                if pick.page_index >= total {
                    return Err(PdfError::Other(format!(
                        "Page {} is out of range in {} (total {} pages)",
                        pick.page_index + 1,
                        sources[s_idx].file_name,
                        total
                    )));
                }
                per_source_picks[s_idx].push((final_pos, pick.page_index, pick.rotate_delta));
            }

            let out_doc = OwnedDoc::new_empty(api)?;
            let mut final_to_imported = vec![0usize; pages.len()];
            let mut cur_offset = 0usize;
            let mut any_widgets = false;
            let mut any_repeated_pages_with_annots = false;
            let mut widget_source_plain_bytes: Vec<Arc<Vec<u8>>> = Vec::new();

            for s_idx in 0..sources.len() {
                let picks = &per_source_picks[s_idx];
                if picks.is_empty() {
                    continue;
                }
                let src_indices: Vec<c_int> = picks.iter().map(|&(_, pi, _)| pi as c_int).collect();
                let ok = unsafe {
                    (api.fpdf_import_pages_by_index)(
                        out_doc.doc,
                        src_docs[s_idx].doc,
                        src_indices.as_ptr(),
                        src_indices.len() as c_ulong,
                        cur_offset as c_int,
                    )
                };
                if ok == 0 {
                    return Err(PdfError::Other(format!(
                        "Failed to import pages from {}",
                        sources[s_idx].file_name
                    )));
                }

                let mut checked_src_pages: HashSet<usize> = HashSet::new();
                let mut src_pages_with_annots: HashSet<usize> = HashSet::new();
                let mut this_src_has_widget = false;
                for (k, &(final_pos, src_page_idx, rotate_delta)) in picks.iter().enumerate() {
                    let imported_idx = cur_offset + k;
                    final_to_imported[final_pos] = imported_idx;
                    let delta = rotate_delta.rem_euclid(4);
                    if delta != 0 {
                        let page = OwnedPage::load(api, out_doc.doc, imported_idx)?;
                        let cur = unsafe { (api.fpdf_page_get_rotation)(page.page) };
                        unsafe {
                            (api.fpdf_page_set_rotation)(page.page, (cur + delta).rem_euclid(4));
                        }
                    }
                    if checked_src_pages.insert(src_page_idx) {
                        if !this_src_has_widget {
                            let (has_any, has_widget) =
                                inspect_page_annots(api, &src_docs[s_idx], src_page_idx);
                            if has_any {
                                src_pages_with_annots.insert(src_page_idx);
                            }
                            if has_widget {
                                this_src_has_widget = true;
                            }
                        }
                    } else if !this_src_has_widget
                        && !any_repeated_pages_with_annots
                        && src_pages_with_annots.contains(&src_page_idx)
                    {
                        any_repeated_pages_with_annots = true;
                    }
                }

                if this_src_has_widget {
                    any_widgets = true;
                    if sources[s_idx].is_encrypted {
                        widget_source_plain_bytes
                            .push(Arc::new(src_docs[s_idx].save_to_bytes_decrypted()?));
                    } else {
                        widget_source_plain_bytes.push(Arc::clone(&sources[s_idx].bytes));
                    }
                }

                cur_offset += picks.len();
            }

            let needs_reorder = final_to_imported
                .iter()
                .enumerate()
                .any(|(final_pos, &imp_idx)| final_pos != imp_idx);
            if needs_reorder {
                let perm: Vec<c_int> = final_to_imported.iter().map(|&i| i as c_int).collect();
                let moved = unsafe {
                    (api.fpdf_move_pages)(out_doc.doc, perm.as_ptr(), perm.len() as c_ulong, 0)
                };
                if moved == 0 {
                    return Err(PdfError::Other(
                        "FPDF_MovePages failed while ordering combined pages".into(),
                    ));
                }
            }

            let out_bytes = out_doc.save_to_bytes_full()?;
            Ok((
                out_bytes,
                any_widgets,
                any_repeated_pages_with_annots,
                widget_source_plain_bytes,
            ))
        })?;

    if any_widgets || any_repeated_pages_with_annots {
        repair_combined_annots_and_acroform(&out_bytes, any_widgets, &widget_source_plain_bytes)
    } else {
        Ok(out_bytes)
    }
}

pub enum MergeSource {
    Pdf {
        file_name: String,
        bytes: Arc<Vec<u8>>,
        password: Option<String>,
    },
    Image {
        file_name: String,
        bytes: Vec<u8>,
        width_pt: f32,
        height_pt: f32,
    },
}

/// Appends the pages of every source in the given order.
pub fn merge_sources(sources: &[MergeSource], flatten_dpi: Option<u32>) -> PdfResult<Vec<u8>> {
    let (out_bytes, widget_sources) = with_pdfium(|api| import_merge_sources(api, sources, flatten_dpi))?;
    if widget_sources.is_empty() {
        Ok(out_bytes)
    } else {
        // Page import leaves the form definition behind; without it fields can no longer be filled in.
        repair_combined_annots_and_acroform(&out_bytes, true, &widget_sources)
    }
}

/// Returns the merged file and the unencrypted bytes of the sources that hold form fields.
fn import_merge_sources(
    api: &PdfiumApi,
    sources: &[MergeSource],
    flatten_dpi: Option<u32>,
) -> PdfResult<(Vec<u8>, Vec<Arc<Vec<u8>>>)> {
    if sources.is_empty() {
        return Err(PdfError::Other("No input files to merge".into()));
    }
    let named = |file_name: &str, e: PdfError| PdfError::Other(format!("Failed to load {file_name}: {e}"));
    let out_doc = OwnedDoc::new_empty(api)?;
    let mut out_idx: c_int = 0;
    let mut widget_sources: Vec<Arc<Vec<u8>>> = Vec::new();

    for item in sources {
        match item {
            MergeSource::Pdf {
                file_name,
                bytes,
                password,
            } => {
                let src_doc = OwnedDoc::from_arc_bytes(api, Arc::clone(bytes), password.as_deref())
                    .map_err(|e| named(file_name, e))?;
                let cnt = src_doc.page_count();
                if let Some(dpi) = flatten_dpi {
                    let scale = (dpi as f32 / 72.0).clamp(1.0, 4.5);
                    for p_idx in 0..cnt {
                        let page = OwnedPage::load(api, src_doc.doc, p_idx)?;
                        let (pw, ph) = page.geometry().display_size();
                        drop(page);
                        let (bw, bh, mut bgra) = render_page_bgra(api, &src_doc, p_idx, scale, 4096)?;
                        unsafe {
                            let mut dst_page = (api.fpdf_page_new)(
                                out_doc.doc,
                                out_idx,
                                pw as c_double,
                                ph as c_double,
                            );
                            let bmp = (api.fpdf_bitmap_create_ex)(
                                bw as c_int,
                                bh as c_int,
                                FPDF_BITMAP_BGRA,
                                bgra.as_mut_ptr() as *mut c_void,
                                (bw * 4) as c_int,
                            );
                            if !bmp.is_null() {
                                let img_obj = (api.fpdf_page_obj_new_image_obj)(out_doc.doc);
                                if !img_obj.is_null() {
                                    if (api.fpdf_image_obj_set_bitmap)(&mut dst_page, 1, img_obj, bmp) != 0 {
                                        (api.fpdf_image_obj_set_matrix)(
                                            img_obj,
                                            pw as f64,
                                            0.0,
                                            0.0,
                                            ph as f64,
                                            0.0,
                                            0.0,
                                        );
                                        (api.fpdf_page_insert_object)(dst_page, img_obj);
                                        (api.fpdf_page_generate_content)(dst_page);
                                    } else {
                                        (api.fpdf_page_obj_destroy)(img_obj);
                                    }
                                }
                                (api.fpdf_bitmap_destroy)(bmp);
                            }
                            (api.fpdf_close_page)(dst_page);
                        }
                        out_idx += 1;
                    }
                } else {
                    let ok = unsafe {
                        (api.fpdf_import_pages_by_index)(
                            out_doc.doc,
                            src_doc.doc,
                            std::ptr::null(),
                            0,
                            out_idx,
                        )
                    };
                    if ok == 0 {
                        return Err(PdfError::Other(format!("Failed to import {file_name}")));
                    }
                    if (0..cnt).any(|p| inspect_page_annots(api, &src_doc, p).1) {
                        widget_sources.push(if src_doc.is_encrypted() {
                            Arc::new(src_doc.save_to_bytes_decrypted()?)
                        } else {
                            Arc::clone(bytes)
                        });
                    }
                    out_idx += cnt as c_int;
                }
            }
            MergeSource::Image {
                file_name,
                bytes,
                width_pt,
                height_pt,
            } => {
                append_image_page(api, &out_doc, out_idx, bytes, *width_pt, *height_pt, true)
                    .map_err(|e| named(file_name, e))?;
                out_idx += 1;
            }
        }
    }

    Ok((out_doc.save_to_bytes_full()?, widget_sources))
}

fn place_source_page_in_rect(
    api: &PdfiumApi,
    out_doc: &OwnedDoc,
    dst_page: *mut c_void,
    src_doc: &OwnedDoc,
    src_page_index: usize,
    cell_rect: [f32; 4],
    draw_border: bool,
) -> PdfResult<()> {
    let src_page = OwnedPage::load(api, src_doc.doc, src_page_index)?;
    let geom = src_page.geometry();
    let src_box = geom.visible_box();
    let src_rot = geom.rotation;
    let (sw, sh) = geom.display_size();
    drop(src_page);

    let [cl, cb, cr, ct] = cell_rect;
    let cw = (cr - cl).max(1.0);
    let ch = (ct - cb).max(1.0);
    let scale = (cw / sw).min(ch / sh);
    let dw = sw * scale;
    let dh = sh * scale;
    let ox = cl + (cw - dw) * 0.5;
    let oy = cb + (ch - dh) * 0.5;

    let xobj =
        unsafe { (api.fpdf_new_xobject_from_page)(out_doc.doc, src_doc.doc, src_page_index as c_int) };
    if !xobj.is_null() {
        let form = unsafe { (api.fpdf_new_form_object_from_xobject)(xobj) };
        if !form.is_null() {
            let m = xobject_placement_matrix(src_box, src_rot, [ox, oy, ox + dw, oy + dh]);
            unsafe {
                (api.fpdf_page_obj_transform)(form, m[0], m[1], m[2], m[3], m[4], m[5]);
                (api.fpdf_page_insert_object)(dst_page, form);
            }
        }
        unsafe { (api.fpdf_close_xobject)(xobj) };
    }

    if draw_border {
        unsafe {
            let rect_obj = (api.fpdf_page_obj_create_new_rect)(cl, cb, cw, ch);
            if !rect_obj.is_null() {
                (api.fpdf_page_obj_set_stroke_color)(rect_obj, 180, 185, 195, 255);
                (api.fpdf_page_obj_set_stroke_width)(rect_obj, 0.5);
                (api.fpdf_path_set_draw_mode)(rect_obj, 0, 1);
                (api.fpdf_page_insert_object)(dst_page, rect_obj);
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn build_nup_pdf(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    cols: u32,
    rows: u32,
    sheet_w_pt: f32,
    sheet_h_pt: f32,
    margin_pt: f32,
    gap_pt: f32,
    draw_border: bool,
) -> PdfResult<Vec<u8>> {
    let cols = cols.max(1);
    let rows = rows.max(1);
    let per_sheet = (cols * rows) as usize;
    let total = doc.page_count();
    let out_doc = OwnedDoc::new_empty(api)?;

    let cell_w = ((sheet_w_pt - margin_pt * 2.0 - gap_pt * (cols - 1) as f32) / cols as f32).max(10.0);
    let cell_h = ((sheet_h_pt - margin_pt * 2.0 - gap_pt * (rows - 1) as f32) / rows as f32).max(10.0);

    let mut out_idx: c_int = 0;
    for chunk_start in (0..total).step_by(per_sheet) {
        let dst_page = unsafe {
            (api.fpdf_page_new)(
                out_doc.doc,
                out_idx,
                sheet_w_pt as c_double,
                sheet_h_pt as c_double,
            )
        };
        if dst_page.is_null() {
            return Err(PdfError::Other("FPDFPage_New failed".into()));
        }

        for slot in 0..per_sheet {
            let src_idx = chunk_start + slot;
            if src_idx >= total {
                break;
            }
            let r = (slot as u32) / cols;
            let c = (slot as u32) % cols;
            let x0 = margin_pt + (c as f32) * (cell_w + gap_pt);
            let y0 = sheet_h_pt - margin_pt - ((r + 1) as f32) * cell_h - (r as f32) * gap_pt;
            place_source_page_in_rect(
                api,
                &out_doc,
                dst_page,
                doc,
                src_idx,
                [x0, y0, x0 + cell_w, y0 + cell_h],
                draw_border,
            )?;
        }

        unsafe {
            (api.fpdf_page_generate_content)(dst_page);
            (api.fpdf_close_page)(dst_page);
        }
        out_idx += 1;
    }

    out_doc.save_to_bytes()
}

pub fn build_booklet_pdf(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    sheet_w_pt: f32,
    sheet_h_pt: f32,
    gutter_pt: f32,
    draw_fold_line: bool,
    rtl: bool,
) -> PdfResult<Vec<u8>> {
    let orig_count = doc.page_count();
    if orig_count == 0 {
        return Err(PdfError::Other("Cannot build booklet from empty PDF".into()));
    }
    let padded = ((orig_count + 3) / 4) * 4;
    let sheets = padded / 4;
    let out_doc = OwnedDoc::new_empty(api)?;

    let margin = 12.0f32;
    let half_w = ((sheet_w_pt - margin * 2.0 - gutter_pt) * 0.5).max(20.0);
    let inner_h = (sheet_h_pt - margin * 2.0).max(20.0);
    let left_rect = [margin, margin, margin + half_w, margin + inner_h];
    let right_rect = [
        margin + half_w + gutter_pt,
        margin,
        margin + half_w * 2.0 + gutter_pt,
        margin + inner_h,
    ];

    let mut out_idx: c_int = 0;
    for s in 0..sheets {
        let sides = [
            // Front: [N-1-2s, 2s] (or swapped for RTL)
            if rtl {
                (2 * s, padded - 1 - 2 * s)
            } else {
                (padded - 1 - 2 * s, 2 * s)
            },
            // Back: [2s+1, N-2-2s]
            if rtl {
                (padded - 2 - 2 * s, 2 * s + 1)
            } else {
                (2 * s + 1, padded - 2 - 2 * s)
            },
        ];

        for (left_p, right_p) in sides {
            let dst_page = unsafe {
                (api.fpdf_page_new)(
                    out_doc.doc,
                    out_idx,
                    sheet_w_pt as c_double,
                    sheet_h_pt as c_double,
                )
            };
            if dst_page.is_null() {
                return Err(PdfError::Other("FPDFPage_New failed".into()));
            }
            if left_p < orig_count {
                place_source_page_in_rect(api, &out_doc, dst_page, doc, left_p, left_rect, false)?;
            }
            if right_p < orig_count {
                place_source_page_in_rect(
                    api,
                    &out_doc,
                    dst_page,
                    doc,
                    right_p,
                    right_rect,
                    false,
                )?;
            }
            if draw_fold_line {
                let mid_x = sheet_w_pt * 0.5;
                unsafe {
                    let path = (api.fpdf_page_obj_create_new_path)(mid_x, 8.0);
                    if !path.is_null() {
                        (api.fpdf_path_line_to)(path, mid_x, sheet_h_pt - 8.0);
                        (api.fpdf_page_obj_set_stroke_color)(path, 165, 175, 190, 220);
                        (api.fpdf_page_obj_set_stroke_width)(path, 0.5);
                        let dashes: [c_float; 2] = [4.0, 4.0];
                        (api.fpdf_page_obj_set_dash_array)(path, dashes.as_ptr(), 2, 0.0);
                        (api.fpdf_path_set_draw_mode)(path, 0, 1);
                        (api.fpdf_page_insert_object)(dst_page, path);
                    }
                }
            }
            unsafe {
                (api.fpdf_page_generate_content)(dst_page);
                (api.fpdf_close_page)(dst_page);
            }
            out_idx += 1;
        }
    }

    out_doc.save_to_bytes()
}

fn to_roman_upper(n: i32) -> String {
    if n <= 0 || n >= 4000 {
        return n.to_string();
    }
    const TABLE: &[(i32, &str)] = &[
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut rem = n;
    let mut out = String::new();
    for &(val, sym) in TABLE {
        while rem >= val {
            out.push_str(sym);
            rem -= val;
        }
    }
    out
}

fn to_alpha_upper(n: i32) -> String {
    if n <= 0 {
        return n.to_string();
    }
    let mut rem = n;
    let mut chars = Vec::new();
    while rem > 0 {
        rem -= 1;
        chars.push((b'A' + (rem % 26) as u8) as char);
        rem /= 26;
    }
    chars.into_iter().rev().collect()
}

pub fn format_page_number(template: &str, num: i32, total: usize) -> String {
    let roman_upper = to_roman_upper(num);
    let roman_lower = roman_upper.to_lowercase();
    let alpha_upper = to_alpha_upper(num);
    let alpha_lower = alpha_upper.to_lowercase();
    template
        .replace("{n:03}", &format!("{:03}", num.max(0)))
        .replace("{total:03}", &format!("{:03}", total))
        .replace("{n:02}", &format!("{:02}", num.max(0)))
        .replace("{total:02}", &format!("{:02}", total))
        .replace("{ROMAN}", &roman_upper)
        .replace("{roman}", &roman_lower)
        .replace("{ALPHA}", &alpha_upper)
        .replace("{alpha}", &alpha_lower)
        .replace("{n}", &num.to_string())
        .replace("{total}", &total.to_string())
}

pub fn add_page_numbers(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    cfg: &PageNumberConfig,
) -> PdfResult<()> {
    let total = doc.page_count();
    let mut font_set = FontSet::new(api, doc.doc);

    for (idx_in_sel, &p_idx) in cfg.pages.iter().enumerate() {
        if p_idx >= total {
            continue;
        }
        let page = OwnedPage::load(api, doc.doc, p_idx)?;
        let geom = page.geometry();
        let (disp_w, disp_h) = geom.display_size();

        let num = cfg.start_number + (idx_in_sel as i32);
        let label = format_page_number(&cfg.format, num, total);
        let approx_w = (label.chars().count() as f32) * cfg.font_size * 0.5;

        let vis_x = match cfg.position.as_str() {
            "top-left" | "bottom-left" => cfg.margin_pt,
            "top-right" | "bottom-right" => (disp_w - cfg.margin_pt - approx_w).max(4.0),
            "top-center" | "bottom-center" | _ => ((disp_w - approx_w) * 0.5).max(4.0),
        };
        let vis_y_from_top = if cfg.position.starts_with("top") {
            cfg.margin_pt + cfg.font_size
        } else {
            (disp_h - cfg.margin_pt).max(cfg.font_size)
        };
        let nx = (vis_x / disp_w.max(1.0)).clamp(0.0, 1.0);
        let ny = (vis_y_from_top / disp_h.max(1.0)).clamp(0.0, 1.0);
        let m = geom.upright_text_matrix(nx, ny, 0.0, 0.0, 0.0);

        unsafe {
            let size = cfg.font_size.max(6.0);
            for (tobj, dx) in font_set.line(&cfg.font_family, false, false, size, &label)? {
                (api.fpdf_page_obj_set_fill_color)(
                    tobj,
                    cfg.color_rgba[0] as c_uint,
                    cfg.color_rgba[1] as c_uint,
                    cfg.color_rgba[2] as c_uint,
                    cfg.color_rgba[3] as c_uint,
                );
                (api.fpdf_page_obj_set_matrix)(tobj, &along(m, dx));
                (api.fpdf_page_insert_object)(page.page, tobj);
            }
            (api.fpdf_page_generate_content)(page.page);
        }
    }

    Ok(())
}

pub fn add_watermark(api: &PdfiumApi, doc: &OwnedDoc, cfg: &WatermarkConfig) -> PdfResult<()> {
    let total = doc.page_count();
    let text = fonts::normalize_editable_text(&cfg.text);
    let mut font_set = FontSet::new(api, doc.doc);

    let rad = cfg.angle_deg.to_radians();
    let cos_a = rad.cos();
    let sin_a = rad.sin();
    let size = cfg.font_size.max(10.0);
    let approx_w = (cfg.text.chars().count() as f32) * size * 0.52;

    for &p_idx in &cfg.pages {
        if p_idx >= total {
            continue;
        }
        let page = OwnedPage::load(api, doc.doc, p_idx)?;
        let geom = page.geometry();
        let dx_vis = -(approx_w * 0.5) * cos_a + (size * 0.35) * sin_a;
        let dy_vis = -(approx_w * 0.5) * sin_a - (size * 0.35) * cos_a;
        let m = geom.upright_text_matrix(0.5, 0.5, dx_vis, dy_vis, cfg.angle_deg);

        unsafe {
            for (tobj, dx) in font_set.line(&cfg.font_family, true, false, size, &text)? {
                (api.fpdf_page_obj_set_fill_color)(
                    tobj,
                    cfg.color_rgba[0] as c_uint,
                    cfg.color_rgba[1] as c_uint,
                    cfg.color_rgba[2] as c_uint,
                    cfg.color_rgba[3] as c_uint,
                );
                (api.fpdf_page_obj_set_matrix)(tobj, &along(m, dx));
                (api.fpdf_page_insert_object)(page.page, tobj);
            }
            (api.fpdf_page_generate_content)(page.page);
        }
    }

    Ok(())
}

pub fn export_pages_to_images(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    pages: &[usize],
    output_dir: &str,
    base_name: &str,
    format: &str,
    dpi: u32,
) -> PdfResult<Vec<String>> {
    let total = doc.page_count();
    let dir = std::path::Path::new(output_dir);
    std::fs::create_dir_all(dir)?;
    let scale = (dpi.clamp(72, 600) as f32) / 72.0;
    let is_jpg = format.eq_ignore_ascii_case("jpg") || format.eq_ignore_ascii_case("jpeg");
    let ext = if is_jpg { "jpg" } else { "png" };
    let mut out_files = Vec::new();

    for &p_idx in pages {
        if p_idx >= total {
            continue;
        }
        let (w, h, bgra) = render::render_page_bgra(api, doc, p_idx, scale, 16384)?;
        let bytes = if is_jpg {
            render::encode_bgra_to_jpeg(w, h, &bgra, 92)?
        } else {
            render::encode_bgra_to_rgb_png(w, h, &bgra)?
        };
        let file_name = format!("{}_page_{:03}.{}", base_name, p_idx + 1, ext);
        let out_path = dir.join(file_name);
        crate::atomic_write_file(&out_path, &bytes)?;
        out_files.push(out_path.to_string_lossy().to_string());
    }
    Ok(out_files)
}

pub fn export_doc_to_text(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    pages: &[usize],
    output_path: &str,
) -> PdfResult<String> {
    let total = doc.page_count();
    let mut out = String::new();
    for (pos, &p_idx) in pages.iter().enumerate() {
        if p_idx >= total {
            continue;
        }
        if pos > 0 {
            out.push_str("\r\n\r\n");
        }
        out.push_str(&format!("--- Page {} ---\r\n", p_idx + 1));
        let txt = render::extract_page_text(api, doc, p_idx)?;
        out.push_str(&txt);
    }
    if let Some(parent) = std::path::Path::new(output_path).parent() {
        crate::atomic_io::ensure_dir_exists(parent)?;
    }
    crate::atomic_write_file(output_path, out.as_bytes())?;
    Ok(output_path.to_string())
}
