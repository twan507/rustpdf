//! Keeps the letter spacing of untouched text when PDFium regenerates a page.
//!
//! `FPDFPage_GenerateContent` rewrites every text object of a changed content stream as a plain
//! `Tj`, dropping `TJ` kerning, `Tc` and `Tw`. Office exports rely on all three, so editing one
//! line used to shift the letters of the whole page. After an edit this module finds each
//! unchanged string in the previous content and gives it its original spacing back.
use crate::pdfium_ffi::{FsMatrix, OwnedDoc, OwnedPage, PdfiumApi, FPDF_PAGEOBJ_TEXT};
use crate::security;
use lopdf::content::{Content, Operation};
use lopdf::{Document, Object, ObjectId};
use std::collections::HashMap;
use std::ffi::c_int;

/// Position and width of every text object, to notice text that got wider or narrower in place.
pub(crate) fn text_extents(api: &PdfiumApi, doc: &OwnedDoc, page_index: usize) -> Vec<[f32; 3]> {
    let Ok(page) = OwnedPage::load(api, doc.doc, page_index) else {
        return Vec::new();
    };
    let count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0);
    (0..count)
        .filter_map(|i| unsafe {
            let obj = (api.fpdf_page_get_object)(page.page, i as c_int);
            if obj.is_null() || (api.fpdf_page_obj_get_type)(obj) != FPDF_PAGEOBJ_TEXT {
                return None;
            }
            let mut m = FsMatrix { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };
            let (mut l, mut b, mut r, mut t) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            let ok = (api.fpdf_page_obj_get_matrix)(obj, &mut m) != 0
                && (api.fpdf_page_obj_get_bounds)(obj, &mut l, &mut b, &mut r, &mut t) != 0;
            ok.then_some([m.e, m.f, (r - l).max(t - b)])
        })
        .collect()
}

pub(crate) fn spacing_was_lost(before: &[[f32; 3]], after: &[[f32; 3]]) -> bool {
    let key = |v: &[f32; 3]| ((v[0] * 20.0).round() as i32, (v[1] * 20.0).round() as i32);
    let old: HashMap<_, f32> = before.iter().map(|v| (key(v), v[2])).collect();
    after.iter().any(|v| old.get(&key(v)).is_some_and(|w| (w - v[2]).abs() > 0.05))
}

/// One text-showing operation: the character codes it draws and how it spaces them.
struct Shown {
    codes: Vec<u8>,
    /// `TJ` operands from the first string to the last; `None` for a plain string.
    kerned: Option<Vec<Object>>,
    char_space: f32,
    word_space: f32,
}

impl Shown {
    fn is_spaced(&self) -> bool {
        self.kerned.is_some() || self.char_space != 0.0 || self.word_space != 0.0
    }
}

fn number(o: Option<&Object>) -> f32 {
    o.and_then(|o| o.as_float().ok()).unwrap_or(0.0)
}

fn shown_by(op: &Operation, char_space: f32, word_space: f32) -> Option<Shown> {
    let (codes, kerned) = match op.operator.as_str() {
        "Tj" | "'" | "\"" => (op.operands.last()?.as_str().ok()?.to_vec(), None),
        "TJ" => {
            let items = op.operands.first()?.as_array().ok()?;
            let filled = |o: &Object| o.as_str().is_ok_and(|s| !s.is_empty());
            let first = items.iter().position(filled)?;
            let last = items.iter().rposition(filled)?;
            let items = &items[first..=last];
            let codes = items.iter().filter_map(|o| o.as_str().ok()).flatten().copied().collect();
            let kerned = items.iter().any(|o| o.as_float().is_ok_and(|v| v != 0.0)).then(|| items.to_vec());
            (codes, kerned)
        }
        _ => return None,
    };
    Some(Shown { codes, kerned, char_space, word_space }).filter(|s| !s.codes.is_empty())
}

/// Character and word spacing, saved and restored with the graphics state.
#[derive(Default)]
struct Spacing {
    now: (f32, f32),
    stack: Vec<(f32, f32)>,
}

impl Spacing {
    fn follow(&mut self, op: &Operation) {
        match op.operator.as_str() {
            "q" => self.stack.push(self.now),
            "Q" => self.now = self.stack.pop().unwrap_or(self.now),
            "Tc" => self.now.0 = number(op.operands.first()),
            "Tw" => self.now.1 = number(op.operands.first()),
            "\"" => self.now = (number(op.operands.get(1)), number(op.operands.first())),
            _ => {}
        }
    }
}

fn page_streams(doc: &Document, page_index: usize) -> Option<Vec<(ObjectId, Vec<u8>)>> {
    let page = *doc.get_pages().get(&(page_index as u32 + 1))?;
    doc.get_page_contents(page)
        .into_iter()
        .map(|id| {
            let stream = doc.get_object(id).ok()?.as_stream().ok()?;
            Some((id, stream.get_plain_content_with_limit(crate::compress::MAX_DECOMPRESS_BYTES).ok()?))
        })
        .collect()
}

/// Pairs each new string with an old one that has the same codes, keeping the order where possible.
fn pair_up(old: &[Shown], new: &[Vec<u8>]) -> Vec<Option<usize>> {
    let mut pairs = vec![None; new.len()];
    let same = |i: usize, j: usize| old[i].codes == new[j];
    let max = old.len().min(new.len());
    let head = (0..max).take_while(|&k| same(k, k)).count();
    let tail = (0..max - head).take_while(|&k| same(old.len() - 1 - k, new.len() - 1 - k)).count();
    (0..head).for_each(|k| pairs[k] = Some(k));
    (0..tail).for_each(|k| pairs[new.len() - 1 - k] = Some(old.len() - 1 - k));

    let (n, m) = (old.len() - head - tail, new.len() - head - tail);
    if n * m > 0 && n * m <= 4_000_000 {
        // Longest common subsequence of the part in between
        let mut len = vec![0u32; (n + 1) * (m + 1)];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                len[i * (m + 1) + j] = if same(head + i, head + j) {
                    len[(i + 1) * (m + 1) + j + 1] + 1
                } else {
                    len[(i + 1) * (m + 1) + j].max(len[i * (m + 1) + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n && j < m {
            if same(head + i, head + j) {
                pairs[head + j] = Some(head + i);
                (i, j) = (i + 1, j + 1);
            } else if len[(i + 1) * (m + 1) + j] >= len[i * (m + 1) + j + 1] {
                i += 1;
            } else {
                j += 1;
            }
        }
    }

    // Objects whose drawing order changed
    let mut used = vec![false; old.len()];
    pairs.iter().flatten().for_each(|&i| used[i] = true);
    let mut spare: HashMap<&[u8], Vec<usize>> = HashMap::new();
    (0..old.len()).rev().filter(|&i| !used[i]).for_each(|i| spare.entry(&old[i].codes).or_default().push(i));
    for (j, p) in pairs.iter_mut().enumerate().filter(|(_, p)| p.is_none()) {
        *p = spare.get_mut(new[j].as_slice()).and_then(Vec::pop);
    }
    pairs
}

/// `after` with the original spacing restored on `page_index`, as an incremental update.
/// `None` when there is nothing to restore or the page cannot be read safely.
pub(crate) fn restore_text_spacing(before: &[u8], after: &[u8], page_index: usize) -> Option<Vec<u8>> {
    let old_doc = Document::load_mem(before).ok()?;
    let new_doc = Document::load_mem(after).ok()?;
    if old_doc.is_encrypted() || new_doc.is_encrypted() {
        return None;
    }
    let old_streams = page_streams(&old_doc, page_index)?;
    let new_streams = page_streams(&new_doc, page_index)?;

    let mut old = Vec::new();
    let mut spacing = Spacing::default();
    for (_, data) in &old_streams {
        for op in &Content::decode(data).ok()?.operations {
            spacing.follow(op);
            old.extend(shown_by(op, spacing.now.0, spacing.now.1));
        }
    }
    if !old.iter().any(Shown::is_spaced) {
        return None;
    }

    // Streams PDFium left alone still carry their own spacing
    let mut contents = Vec::with_capacity(new_streams.len());
    for (id, data) in &new_streams {
        let regenerated = !old_streams.iter().any(|(_, o)| o == data);
        contents.push((*id, regenerated, Content::decode(data).ok()?));
    }
    let strings: Vec<Vec<u8>> = contents
        .iter()
        .flat_map(|(_, _, c)| &c.operations)
        .filter_map(|op| shown_by(op, 0.0, 0.0))
        .map(|s| s.codes)
        .collect();
    let pairs = pair_up(&old, &strings);

    let mut seen = 0usize;
    let mut updates: Vec<(ObjectId, Vec<u8>)> = Vec::new();
    for (id, regenerated, content) in contents {
        let mut ops = Vec::with_capacity(content.operations.len());
        let mut changed = false;
        for op in content.operations {
            if shown_by(&op, 0.0, 0.0).is_none() {
                ops.push(op);
                continue;
            }
            let source = pairs[seen].map(|i| &old[i]).filter(|s| regenerated && s.is_spaced());
            seen += 1;
            let Some(s) = source else {
                ops.push(op);
                continue;
            };
            changed = true;
            let set = |name: &str, v: f32| Operation::new(name, vec![Object::Real(v)]);
            if s.char_space != 0.0 {
                ops.push(set("Tc", s.char_space));
            }
            if s.word_space != 0.0 {
                ops.push(set("Tw", s.word_space));
            }
            ops.push(match &s.kerned {
                Some(items) => Operation::new("TJ", vec![Object::Array(items.clone())]),
                None => op,
            });
            if s.char_space != 0.0 {
                ops.push(set("Tc", 0.0));
            }
            if s.word_space != 0.0 {
                ops.push(set("Tw", 0.0));
            }
        }
        if changed {
            updates.push((id, Content { operations: ops }.encode().ok()?));
        }
    }
    if updates.is_empty() {
        return None;
    }
    append_streams(after, &new_doc, updates)
}

/// [`restore_text_spacing`] for a password-protected file, keeping its protection.
pub(crate) fn restore_in_protected(
    before: &[u8],
    after: &[u8],
    page_index: usize,
    password: Option<&str>,
) -> Option<Vec<u8>> {
    let (before, _) = security::decrypt_for_read(before, password).ok()?;
    let (after, protection) = security::decrypt_for_edit(after, password).ok()?;
    let restored = restore_text_spacing(&before, &after, page_index)?;
    security::reapply_protection(&restored, protection.as_ref()?).ok()
}

/// Appends new versions of content streams, leaving every existing byte (and signature) in place.
fn append_streams(pdf: &[u8], doc: &Document, mut updates: Vec<(ObjectId, Vec<u8>)>) -> Option<Vec<u8>> {
    let tail = &pdf[pdf.len().saturating_sub(2048)..];
    let at = tail.windows(9).rposition(|w| w == b"startxref")?;
    let prev: usize = std::str::from_utf8(&tail[at + 9..]).ok()?.split_whitespace().next()?.parse().ok()?;

    updates.sort_by_key(|(id, _)| *id);
    let mut out = Vec::with_capacity(pdf.len() + updates.iter().map(|u| u.1.len() + 128).sum::<usize>());
    out.extend_from_slice(pdf);
    if !out.ends_with(b"\n") {
        out.push(b'\n');
    }
    let mut table = String::from("xref\n");
    for ((num, gen), data) in &updates {
        table += &format!("{num} 1\n{:010} {gen:05} n\r\n", out.len());
        out.extend_from_slice(format!("{num} {gen} obj\n<</Length {}>>\nstream\n", data.len()).as_bytes());
        out.extend_from_slice(data);
        out.extend_from_slice(b"\nendstream\nendobj\n");
    }
    let xref_at = out.len();
    out.extend_from_slice(table.as_bytes());

    let mut trailer = lopdf::Dictionary::new();
    for key in [&b"Root"[..], b"Info", b"ID"] {
        if let Ok(v) = doc.trailer.get(key) {
            trailer.set(key, v.clone());
        }
    }
    trailer.set("Size", Object::Integer(doc.max_id as i64 + 1));
    trailer.set("Prev", Object::Integer(prev as i64));
    out.extend_from_slice(b"trailer\n");
    write_object(&mut out, &Object::Dictionary(trailer));
    out.extend_from_slice(format!("\nstartxref\n{xref_at}\n%%EOF\n").as_bytes());
    Some(out)
}

fn write_object(out: &mut Vec<u8>, o: &Object) {
    match o {
        Object::Dictionary(d) => {
            out.extend_from_slice(b"<<");
            for (k, v) in d.iter() {
                out.push(b'/');
                out.extend_from_slice(k);
                out.push(b' ');
                write_object(out, v);
            }
            out.extend_from_slice(b">>");
        }
        Object::Array(a) => {
            out.push(b'[');
            for v in a {
                write_object(out, v);
                out.push(b' ');
            }
            out.push(b']');
        }
        Object::String(s, _) => {
            out.push(b'<');
            s.iter().for_each(|b| out.extend_from_slice(format!("{b:02X}").as_bytes()));
            out.push(b'>');
        }
        Object::Reference((n, g)) => out.extend_from_slice(format!("{n} {g} R").as_bytes()),
        Object::Integer(i) => out.extend_from_slice(i.to_string().as_bytes()),
        _ => out.extend_from_slice(b"null"),
    }
}
