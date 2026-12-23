use crate::ocr::OcrWordBox;
use crate::pdfium_ffi::{
    FpdfPageObject, OwnedDoc, OwnedPage, PdfiumApi, FPDF_PAGEOBJ_FORM, FPDF_PAGEOBJ_IMAGE,
};
use crate::types::{NormRect, SearchMatch, SearchSuggestion};
use std::collections::HashMap;

const MAX_VOCAB_ENTRIES: usize = 8000;

#[inline]
pub fn is_combining_mark(c: char) -> bool {
    matches!(
        c as u32,
        0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0xFE20..=0xFE2F
    )
}

/// Maps any Vietnamese or Latin-Extended character to its lowercase ASCII base letter and any dash
/// to `-`, dropping combining diacritical marks and soft hyphens.
#[inline]
pub fn fold_char(c: char) -> Option<char> {
    if is_combining_mark(c) || c == '\u{00AD}' || c == '\0' {
        return None;
    }
    if c.is_ascii() {
        if c.is_ascii_whitespace() {
            return Some(' ');
        }
        return Some(c.to_ascii_lowercase());
    }
    if c == '\u{00A0}' || c.is_whitespace() {
        return Some(' ');
    }
    let mapped = match crate::fonts::typed_char(c) {
        '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
        // Vietnamese & Latin 'a' family
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ă' | 'ạ' | 'ả' | 'ấ' | 'ầ' | 'ẩ' | 'ẫ' | 'ậ'
        | 'ắ' | 'ằ' | 'ẳ' | 'ẵ' | 'ặ' | 'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' | 'Ă' | 'Ạ' | 'Ả'
        | 'Ấ' | 'Ầ' | 'Ẩ' | 'Ẫ' | 'Ậ' | 'Ắ' | 'Ằ' | 'Ẳ' | 'Ẵ' | 'Ặ' => 'a',
        // Vietnamese 'đ' / 'Đ'
        'đ' | 'Đ' | 'ð' | 'Ð' => 'd',
        // Vietnamese & Latin 'e' family
        'è' | 'é' | 'ê' | 'ë' | 'ẹ' | 'ẻ' | 'ẽ' | 'ế' | 'ề' | 'ể' | 'ễ' | 'ệ' | 'È' | 'É'
        | 'Ê' | 'Ë' | 'Ẹ' | 'Ẻ' | 'Ẽ' | 'Ế' | 'Ề' | 'Ể' | 'Ễ' | 'Ệ' => 'e',
        // Vietnamese & Latin 'i' family
        'ì' | 'í' | 'î' | 'ï' | 'ỉ' | 'ị' | 'ĩ' | 'Ì' | 'Í' | 'Î' | 'Ï' | 'Ỉ' | 'Ị' | 'Ĩ' => {
            'i'
        }
        // Vietnamese & Latin 'o' family
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ơ' | 'ọ' | 'ỏ' | 'ố' | 'ồ' | 'ổ' | 'ỗ' | 'ộ'
        | 'ớ' | 'ờ' | 'ở' | 'ỡ' | 'ợ' | 'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' | 'Ơ' | 'Ọ' | 'Ỏ'
        | 'Ố' | 'Ồ' | 'Ổ' | 'Ỗ' | 'Ộ' | 'Ớ' | 'Ờ' | 'Ở' | 'Ỡ' | 'Ợ' => 'o',
        // Vietnamese & Latin 'u' family
        'ù' | 'ú' | 'û' | 'ü' | 'ư' | 'ụ' | 'ủ' | 'ũ' | 'ứ' | 'ừ' | 'ử' | 'ữ' | 'ự' | 'Ù'
        | 'Ú' | 'Û' | 'Ü' | 'Ư' | 'Ụ' | 'Ủ' | 'Ũ' | 'Ứ' | 'Ừ' | 'Ử' | 'Ữ' | 'Ự' => 'u',
        // Vietnamese & Latin 'y' family
        'ỳ' | 'ý' | 'ÿ' | 'ỷ' | 'ỹ' | 'ỵ' | 'Ỳ' | 'Ý' | 'Ÿ' | 'Ỷ' | 'Ỹ' | 'Ỵ' => 'y',
        // Common Latin-1 consonants
        'ç' | 'Ç' => 'c',
        'ñ' | 'Ñ' => 'n',
        'š' | 'Š' => 's',
        'ž' | 'Ž' => 'z',
        other => return other.to_lowercase().next(),
    };
    Some(mapped)
}

/// Folds `text` into lowercase, diacritic-insensitive chars while collapsing consecutive
/// whitespace into a single `' '` and recording the original char index in `text`.
///
/// PDFium reports a hyphen at the end of a line, and in many files every hyphen, as a soft one.
/// `soft_hyphens` keeps those as `-`, so that "12/QĐ-BTC" is found; without it they are dropped, so
/// that a word broken over two lines is.
pub fn fold_text_with_map(text: &str, soft_hyphens: bool) -> (Vec<char>, Vec<usize>) {
    let mut folded = Vec::with_capacity(text.len());
    let mut orig_map = Vec::with_capacity(text.len());
    let mut prev_space = false;

    for (orig_idx, ch) in text.chars().enumerate() {
        let folded_ch = if soft_hyphens && ch == '\u{00AD}' { Some('-') } else { fold_char(ch) };
        let Some(fc) = folded_ch else {
            continue;
        };
        if fc == ' ' {
            // A code such as "12/QĐ-BTC" may continue on the next line
            if matches!(ch, '\r' | '\n') && matches!(folded[..], [.., a, '-'] if a.is_alphanumeric()) {
                continue;
            }
            if !prev_space {
                folded.push(' ');
                orig_map.push(orig_idx);
                prev_space = true;
            }
        } else {
            folded.push(fc);
            orig_map.push(orig_idx);
            prev_space = false;
        }
    }

    (folded, orig_map)
}

pub fn fold_query(query: &str) -> Vec<char> {
    let (mut chars, _) = fold_text_with_map(query, false);
    while chars.first() == Some(&' ') {
        chars.remove(0);
    }
    while chars.last() == Some(&' ') {
        chars.pop();
    }
    chars
}

/// Optimal String Alignment (restricted Damerau-Levenshtein) distance.
/// Handles insertions, deletions, substitutions, and adjacent character transpositions.
pub fn damerau_levenshtein(a: &[char], b: &[char]) -> usize {
    let n = a.len();
    let m = b.len();
    if n == 0 {
        return m;
    }
    if m == 0 {
        return n;
    }
    let cols = m + 1;
    let mut dp = vec![0usize; (n + 1) * cols];
    for i in 0..=n {
        dp[i * cols] = i;
    }
    for j in 0..=m {
        dp[j] = j;
    }
    for i in 1..=n {
        for j in 1..=m {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let del = dp[(i - 1) * cols + j] + 1;
            let ins = dp[i * cols + (j - 1)] + 1;
            let sub = dp[(i - 1) * cols + (j - 1)] + cost;
            let mut best = del.min(ins).min(sub);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                let trans = dp[(i - 2) * cols + (j - 2)] + 1;
                if trans < best {
                    best = trans;
                }
            }
            dp[i * cols + j] = best;
        }
    }
    dp[n * cols + m]
}

/// Jaro-Winkler similarity in `[0.0, 1.0]` with prefix bonus (`p = 0.1`, max 4).
pub fn jaro_winkler(a: &[char], b: &[char]) -> f32 {
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let match_dist = (a.len().max(b.len()) / 2).saturating_sub(1);
    let mut a_matched = vec![false; a.len()];
    let mut b_matched = vec![false; b.len()];
    let mut matches = 0usize;

    for (i, &ca) in a.iter().enumerate() {
        let lo = i.saturating_sub(match_dist);
        let hi = (i + match_dist + 1).min(b.len());
        for j in lo..hi {
            if !b_matched[j] && b[j] == ca {
                a_matched[i] = true;
                b_matched[j] = true;
                matches += 1;
                break;
            }
        }
    }
    if matches == 0 {
        return 0.0;
    }

    let mut transpositions = 0usize;
    let mut k = 0usize;
    for i in 0..a.len() {
        if !a_matched[i] {
            continue;
        }
        while !b_matched[k] {
            k += 1;
        }
        if a[i] != b[k] {
            transpositions += 1;
        }
        k += 1;
    }

    let mf = matches as f32;
    let jaro = (mf / a.len() as f32
        + mf / b.len() as f32
        + (mf - (transpositions as f32) / 2.0) / mf)
        / 3.0;

    let prefix = a
        .iter()
        .zip(b.iter())
        .take(4)
        .take_while(|(ca, cb)| ca == cb)
        .count() as f32;

    (jaro + prefix * 0.1 * (1.0 - jaro)).clamp(0.0, 1.0)
}

/// Merges adjacent character/word boxes on the same line into crisp highlight rectangles.
pub fn merge_line_rects(rects: &[NormRect]) -> Vec<NormRect> {
    let mut merged: Vec<NormRect> = Vec::new();
    for &r in rects {
        if r.w <= 0.0002 || r.h <= 0.0002 {
            continue;
        }
        if let Some(last) = merged.last_mut() {
            let max_h = last.h.max(r.h);
            let same_line = (r.y - last.y).abs() <= max_h * 0.6;
            let gap_x = r.x - (last.x + last.w);
            if same_line && gap_x >= -max_h * 1.5 && gap_x <= max_h * 1.8 {
                let x0 = last.x.min(r.x);
                let y0 = last.y.min(r.y);
                let x1 = (last.x + last.w).max(r.x + r.w);
                let y1 = (last.y + last.h).max(r.y + r.h);
                *last = NormRect {
                    x: x0,
                    y: y0,
                    w: (x1 - x0).max(0.001),
                    h: (y1 - y0).max(0.001),
                };
                continue;
            }
        }
        merged.push(r);
    }
    merged
}

#[inline]
fn is_token_char(c: char) -> bool {
    c.is_alphanumeric() || is_combining_mark(c) || c == '-' || c == '_'
}

fn collect_vocab_from_text(
    text: &str,
    q_word_count: usize,
    vocab: &mut HashMap<String, (String, usize)>,
) {
    if vocab.len() >= MAX_VOCAB_ENTRIES {
        return;
    }

    let mut tokens: Vec<(String, String)> = Vec::new();
    let mut cur_orig = String::new();
    let mut cur_folded = String::new();

    for ch in text.chars() {
        if is_token_char(ch) {
            cur_orig.push(ch);
            if let Some(fc) = fold_char(ch) {
                if fc != ' ' {
                    cur_folded.push(fc);
                }
            }
        } else if !cur_orig.is_empty() {
            let trimmed_orig = cur_orig.trim_matches(|c| c == '-' || c == '_');
            let trimmed_fold = cur_folded.trim_matches(|c| c == '-' || c == '_');
            if trimmed_fold.chars().count() >= 2 {
                tokens.push((trimmed_orig.to_string(), trimmed_fold.to_string()));
            }
            cur_orig.clear();
            cur_folded.clear();
        }
    }
    if !cur_orig.is_empty() {
        let trimmed_orig = cur_orig.trim_matches(|c| c == '-' || c == '_');
        let trimmed_fold = cur_folded.trim_matches(|c| c == '-' || c == '_');
        if trimmed_fold.chars().count() >= 2 {
            tokens.push((trimmed_orig.to_string(), trimmed_fold.to_string()));
        }
    }

    let n = q_word_count.clamp(1, 4);
    if n == 1 {
        for (orig, fold) in &tokens {
            if let Some(entry) = vocab.get_mut(fold) {
                entry.1 += 1;
            } else if vocab.len() < MAX_VOCAB_ENTRIES {
                vocab.insert(fold.clone(), (orig.clone(), 1));
            }
        }
    } else {
        for win in tokens.windows(n) {
            let fold_phrase = win
                .iter()
                .map(|(_, f)| f.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            if let Some(entry) = vocab.get_mut(&fold_phrase) {
                entry.1 += 1;
            } else if vocab.len() < MAX_VOCAB_ENTRIES {
                let orig_phrase = win
                    .iter()
                    .map(|(o, _)| o.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                vocab.insert(fold_phrase, (orig_phrase, 1));
            }
        }
    }
}

/// Searches a single page's text + character rects (case- and diacritic-insensitive,
/// spanning line breaks) and populates `vocab` for fuzzy suggestions.
#[allow(clippy::too_many_arguments)]
pub fn search_page_text_and_collect_vocab(
    page_index: usize,
    text: &str,
    char_rects: &[NormRect],
    from_ocr: bool,
    folded_q: &[char],
    q_word_count: usize,
    vocab: &mut HashMap<String, (String, usize)>,
    out_matches: &mut Vec<SearchMatch>,
    max_matches: usize,
) {
    if text.trim().is_empty() || folded_q.is_empty() {
        return;
    }

    collect_vocab_from_text(text, q_word_count, vocab);

    let (folded_page, orig_map) = fold_text_with_map(text, folded_q.contains(&'-'));
    let q_len = folded_q.len();
    if folded_page.len() < q_len {
        return;
    }

    let orig_chars: Vec<char> = text.chars().collect();
    let mut pos = 0usize;
    while pos + q_len <= folded_page.len() && out_matches.len() < max_matches {
        if folded_page[pos..pos + q_len] == *folded_q {
            let orig_start = orig_map[pos];
            let orig_end = (orig_map[pos + q_len - 1] + 1).min(orig_chars.len());

            let raw_rects: Vec<NormRect> = (orig_start..orig_end)
                .filter_map(|ci| char_rects.get(ci).copied())
                .filter(|r| r.w > 0.0002 && r.h > 0.0002)
                .collect();
            let rects = merge_line_rects(&raw_rects);

            let snip_start = orig_start.saturating_sub(24);
            let snip_end = (orig_end + 32).min(orig_chars.len());
            let snippet: String = orig_chars[snip_start..snip_end]
                .iter()
                .map(|&c| if c == '\r' || c == '\n' { ' ' } else { c })
                .collect::<String>()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");

            if !rects.is_empty() {
                out_matches.push(SearchMatch {
                    page_index,
                    snippet,
                    rects,
                    from_ocr,
                });
            }
            pos += q_len;
        } else {
            pos += 1;
        }
    }
}

/// Computes ranked fuzzy suggestions ("Did you mean") from collected document vocabulary
/// using hybrid Damerau-Levenshtein (OSA) + Jaro-Winkler scoring.
/// Never returns exact folded matches (those are already direct results).
pub fn build_fuzzy_suggestions(
    folded_q: &[char],
    vocab: &HashMap<String, (String, usize)>,
    max_suggestions: usize,
) -> Vec<SearchSuggestion> {
    let q_len = folded_q.len();
    if q_len < 3 || vocab.is_empty() || max_suggestions == 0 {
        return Vec::new();
    }

    let max_dist = match q_len {
        0..=2 => 0,
        3..=4 => 1,
        5..=8 => 2,
        _ => (q_len / 3).clamp(3, 4),
    };

    let mut scored: Vec<(f32, SearchSuggestion)> = Vec::new();

    for (cand_fold, (orig_term, count)) in vocab {
        let cand_chars: Vec<char> = cand_fold.chars().collect();
        if cand_chars == folded_q {
            continue;
        }
        let c_len = cand_chars.len();
        let is_prefix = q_len >= 3 && c_len > q_len && cand_chars.starts_with(folded_q);
        let len_diff = q_len.abs_diff(c_len);
        if !is_prefix && len_diff > max_dist {
            continue;
        }

        let dl = damerau_levenshtein(folded_q, &cand_chars);
        if !is_prefix && dl > max_dist {
            continue;
        }

        let max_len = q_len.max(c_len).max(1) as f32;
        let dl_sim = (1.0 - (dl as f32) / max_len).clamp(0.0, 1.0);
        let jw = jaro_winkler(folded_q, &cand_chars);
        let similarity = if is_prefix {
            (0.45 * dl_sim + 0.55 * jw).max(0.72)
        } else {
            0.65 * dl_sim + 0.35 * jw
        };

        if !is_prefix && similarity < 0.58 {
            continue;
        }

        let freq_boost = 0.04 * (1.0 + *count as f32).ln().min(4.0);
        scored.push((
            similarity + freq_boost,
            SearchSuggestion {
                term: orig_term.clone(),
                count: *count,
                similarity: (similarity * 100.0).round() / 100.0,
            },
        ));
    }

    scored.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.1.count.cmp(&a.1.count))
    });

    scored
        .into_iter()
        .take(max_suggestions)
        .map(|(_, s)| s)
        .collect()
}

fn obj_contains_image(api: &PdfiumApi, obj: FpdfPageObject, depth: usize) -> bool {
    if obj.is_null() || depth > 8 {
        return false;
    }
    let kind = unsafe { (api.fpdf_page_obj_get_type)(obj) };
    if kind == FPDF_PAGEOBJ_IMAGE {
        return true;
    }
    if kind == FPDF_PAGEOBJ_FORM {
        if let (Some(count_fn), Some(get_fn)) =
            (api.fpdf_form_obj_count_objects, api.fpdf_form_obj_get_object)
        {
            let n = unsafe { count_fn(obj) }.max(0) as std::ffi::c_ulong;
            for i in 0..n {
                let child = unsafe { get_fn(obj, i) };
                if obj_contains_image(api, child, depth + 1) {
                    return true;
                }
            }
        }
    }
    false
}

/// Returns true if a page has essentially no native selectable text (< 6 non-whitespace chars)
/// AND contains at least one embedded image object (either top-level or inside a Form XObject,
/// such as a scan-cleaned page).
pub fn page_needs_ocr(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    native_text: &str,
) -> bool {
    let non_ws = native_text.chars().filter(|c| !c.is_whitespace()).count();
    if non_ws >= 6 {
        return false;
    }
    let Ok(page) = OwnedPage::load(api, doc.doc, page_index) else {
        return false;
    };
    let obj_count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0);
    for i in 0..obj_count {
        let obj = unsafe { (api.fpdf_page_get_object)(page.page, i) };
        if obj_contains_image(api, obj, 0) {
            return true;
        }
    }
    false
}

/// Converts WinRT OCR word boxes into a contiguous string and parallel per-char `NormRect` array.
pub fn ocr_words_to_text_and_rects(words: &[OcrWordBox]) -> (String, Vec<NormRect>) {
    let mut text = String::new();
    let mut rects = Vec::new();
    for (idx, wb) in words.iter().enumerate() {
        let w = wb.text.trim();
        if w.is_empty() {
            continue;
        }
        if idx > 0 && !text.is_empty() {
            text.push(' ');
            rects.push(wb.norm_rect);
        }
        for ch in w.chars() {
            text.push(ch);
            rects.push(wb.norm_rect);
        }
    }
    (text, rects)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str, query: &str) -> bool {
        let rects = vec![NormRect { x: 0.1, y: 0.1, w: 0.01, h: 0.01 }; text.chars().count()];
        let mut out = Vec::new();
        search_page_text_and_collect_vocab(0, text, &rects, false, &fold_query(query), 1, &mut HashMap::new(), &mut out, 10);
        !out.is_empty()
    }

    #[test]
    fn document_numbers_are_found_however_the_hyphen_is_stored() {
        for hyphen in ['-', '\u{00AD}', '\u{2010}', '\u{2011}', '–'] {
            for query in ["441/QĐ-QLĐT", "qd-qldt", "QĐ–QLĐT"] {
                assert!(found(&format!("Số: 441/QĐ{hyphen}QLĐT"), query), "{hyphen:?} {query}");
            }
        }
        assert!(found("Quyết định số 441/QĐ-\r\nQLĐT", "441/QĐ-QLĐT"));
        assert!(found("mục 1 -\nngày", "1 - ngày"));
        assert!(!found("441/QĐ QLĐT", "441/QĐ-QLĐT"));
    }

    #[test]
    fn words_broken_over_two_lines_are_still_found() {
        assert!(found("infor\u{00AD}mation", "information"));
        assert!(found("a \u{037E} b", "a ; b"));
    }
}
