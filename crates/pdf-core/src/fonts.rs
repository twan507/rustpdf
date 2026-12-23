use crate::types::{FontFamilyInfo, PdfError, PdfResult};
use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

struct FontMapping {
    family: &'static str,
    regular: &'static [&'static str],
    bold: &'static [&'static str],
    italic: &'static [&'static str],
    bold_italic: &'static [&'static str],
}

const FONT_TABLE: &[FontMapping] = &[
    FontMapping {
        family: "Arial",
        regular: &["arial.ttf"],
        bold: &["arialbd.ttf"],
        italic: &["ariali.ttf"],
        bold_italic: &["arialbi.ttf"],
    },
    FontMapping {
        family: "Times New Roman",
        regular: &["times.ttf"],
        bold: &["timesbd.ttf"],
        italic: &["timesi.ttf"],
        bold_italic: &["timesbi.ttf"],
    },
    FontMapping {
        family: "Segoe UI",
        regular: &["segoeui.ttf"],
        bold: &["segoeuib.ttf"],
        italic: &["segoeuii.ttf"],
        bold_italic: &["segoeuiz.ttf"],
    },
    FontMapping {
        family: "Calibri",
        regular: &["calibri.ttf"],
        bold: &["calibrib.ttf"],
        italic: &["calibrii.ttf"],
        bold_italic: &["calibriz.ttf"],
    },
    FontMapping {
        family: "Tahoma",
        regular: &["tahoma.ttf"],
        bold: &["tahomabd.ttf"],
        italic: &["tahoma.ttf"],
        bold_italic: &["tahomabd.ttf"],
    },
    FontMapping {
        family: "Verdana",
        regular: &["verdana.ttf"],
        bold: &["verdanab.ttf"],
        italic: &["verdanai.ttf"],
        bold_italic: &["verdanaz.ttf"],
    },
    FontMapping {
        family: "Courier New",
        regular: &["cour.ttf"],
        bold: &["courbd.ttf"],
        italic: &["couri.ttf"],
        bold_italic: &["courbi.ttf"],
    },
    FontMapping {
        family: "Consolas",
        regular: &["consola.ttf"],
        bold: &["consolab.ttf"],
        italic: &["consolai.ttf"],
        bold_italic: &["consolaz.ttf"],
    },
];

#[derive(Debug, Clone)]
struct FontVariant {
    path: PathBuf,
    weight: u16,
    width: u16,
    bold: bool,
    italic: bool,
}

#[derive(Debug, Clone)]
struct FamilyEntry {
    family: String,
    variants: Vec<FontVariant>,
}

struct SystemFontCatalog {
    ordered_families: Vec<FontFamilyInfo>,
    /// Keyed by lowercase family name
    by_lower: HashMap<String, FamilyEntry>,
    /// Keyed by stripped ASCII alphanumeric lowercase name
    by_norm: HashMap<String, String>,
}

#[derive(Debug, Clone)]
struct CmapFormat4Seg {
    start_code: u16,
    end_code: u16,
    id_delta: i16,
    id_range_offset: u16,
    glyph_array_offset: usize,
}

#[derive(Debug, Clone)]
enum CmapData {
    Format12 {
        groups: Vec<(u32, u32, u32)>,
    },
    Format4 {
        segs: Vec<CmapFormat4Seg>,
        raw_subtable: Vec<u8>,
    },
}

impl CmapData {
    /// Every character the font maps, in code order.
    fn chars(&self) -> Vec<char> {
        let ranges: Vec<(u32, u32)> = match self {
            CmapData::Format12 { groups } => groups.iter().map(|g| (g.0, g.1.min(0x0010_FFFF))).collect(),
            CmapData::Format4 { segs, .. } => segs.iter().map(|s| (s.start_code.into(), s.end_code.into())).collect(),
        };
        let mut chars: Vec<char> = ranges
            .into_iter()
            .flat_map(|(from, to)| from..=to)
            .filter_map(char::from_u32)
            .filter(|&c| !c.is_control() && self.glyph_id(c) != 0)
            .collect();
        chars.sort_unstable();
        chars.dedup();
        chars
    }

    fn glyph_id(&self, ch: char) -> u16 {
        let code = ch as u32;
        match self {
            CmapData::Format12 { groups } => {
                let idx = groups.partition_point(|&(start, _, _)| start <= code);
                if idx == 0 {
                    return 0;
                }
                let (start, end, start_gid) = groups[idx - 1];
                if code >= start && code <= end {
                    (start_gid + (code - start)).min(u16::MAX as u32) as u16
                } else {
                    0
                }
            }
            CmapData::Format4 { segs, raw_subtable } => {
                if code > 0xFFFF {
                    return 0;
                }
                let c = code as u16;
                let idx = segs.partition_point(|s| s.end_code < c);
                let Some(seg) = segs.get(idx) else {
                    return 0;
                };
                if c < seg.start_code || c > seg.end_code {
                    return 0;
                }
                if seg.id_range_offset == 0 {
                    ((c as i32 + seg.id_delta as i32) & 0xFFFF) as u16
                } else {
                    let word_idx = (c - seg.start_code) as usize;
                    let off = seg.glyph_array_offset + word_idx * 2;
                    if let Some(raw_gid) = read_u16_be(raw_subtable, off) {
                        if raw_gid == 0 {
                            0
                        } else {
                            ((raw_gid as i32 + seg.id_delta as i32) & 0xFFFF) as u16
                        }
                    } else {
                        0
                    }
                }
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct TtfMetrics {
    units_per_em: u16,
    ascent: i16,
    #[allow(dead_code)]
    descent: i16,
    advances: Vec<u16>,
    /// `(xMin, xMax)` of every glyph outline, empty when the font has no readable `glyf` table.
    x_extents: Vec<(i16, i16)>,
    cmap: CmapData,
    codes: OnceLock<CharCodes>,
}

/// Character codes for text written with a font. A code is the glyph number, except that a
/// character sharing its glyph with one of a lower code (`µ` and `μ`, or both cases in a small
/// capitals font) gets a code of its own, so that the text reads back exactly as typed.
#[derive(Debug, Clone)]
pub struct CharCodes {
    by_char: BTreeMap<char, u16>,
    glyphs: Vec<u16>,
}

impl CharCodes {
    fn new(cmap: &CmapData, glyph_count: usize) -> Self {
        let mut glyphs: Vec<u16> = (0..glyph_count.min(0xFFFF) as u16).collect();
        let mut taken = vec![false; glyphs.len()];
        let mut by_char = BTreeMap::new();
        for ch in cmap.chars() {
            let gid = cmap.glyph_id(ch);
            match taken.get_mut(gid as usize) {
                Some(used) if !*used => {
                    *used = true;
                    by_char.insert(ch, gid);
                }
                Some(_) if glyphs.len() < 0xFFFF => {
                    by_char.insert(ch, glyphs.len() as u16);
                    glyphs.push(gid);
                }
                _ => {}
            }
        }
        Self { by_char, glyphs }
    }

    /// Code of `ch`, 0 when the font cannot draw it.
    pub fn code(&self, ch: char) -> u16 {
        self.by_char.get(&ch).copied().unwrap_or(0)
    }

    /// `/CIDToGIDMap` stream.
    pub fn glyph_map(&self) -> Vec<u8> {
        self.glyphs.iter().flat_map(|g| g.to_be_bytes()).collect()
    }

    /// `/ToUnicode` stream.
    pub fn to_unicode(&self) -> String {
        let utf16 = |c: char| c.encode_utf16(&mut [0; 2]).iter().map(|u| format!("{u:04X}")).collect::<String>();
        let pairs: Vec<String> =
            self.by_char.iter().map(|(ch, code)| format!("<{code:04X}> <{}>\n", utf16(*ch))).collect();
        let body: String = pairs
            .chunks(100)
            .map(|c| format!("{} beginbfchar\n{}endbfchar\n", c.len(), c.concat()))
            .collect();
        format!(
            "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
             /CIDSystemInfo <</Registry (Adobe) /Ordering (Identity) /Supplement 0>> def\n\
             /CMapName /Adobe-Identity-H def\n/CMapType 2 def\n\
             1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n{body}\
             endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n"
        )
    }
}

impl TtfMetrics {
    pub fn codes(&self) -> &CharCodes {
        self.codes.get_or_init(|| CharCodes::new(&self.cmap, self.x_extents.len().max(self.advances.len())))
    }

    /// Glyph number of `ch`, 0 when the font cannot draw it.
    pub fn glyph_id(&self, ch: char) -> u16 {
        self.cmap.glyph_id(ch)
    }

    /// Whether the font draws something for `ch`. Old fonts map characters they lack to a blank glyph.
    pub fn has_glyph(&self, ch: char) -> bool {
        let gid = self.glyph_id(ch);
        gid != 0 && self.x_extents.get(gid as usize).is_none_or(|(x_min, x_max)| x_max > x_min)
    }

    /// Blank space (left, right) between a glyph's outline and its advance box, in points.
    pub fn side_bearings_pt(&self, ch: char, font_size: f32) -> Option<(f32, f32)> {
        let gid = self.cmap.glyph_id(ch) as usize;
        let &(x_min, x_max) = self.x_extents.get(gid)?;
        if gid == 0 || x_max <= x_min {
            return None;
        }
        let scale = font_size / (self.units_per_em.max(1) as f32);
        let adv = self.advance_width_pt(ch, font_size);
        Some((x_min as f32 * scale, adv - x_max as f32 * scale))
    }

    pub fn advance_width_pt(&self, ch: char, font_size: f32) -> f32 {
        if ch == '\n' || ch == '\r' || ch == '\0' {
            return 0.0;
        }
        let query_ch = if ch == '\t' || ch == '\u{a0}' { ' ' } else { ch };
        let gid = self.cmap.glyph_id(query_ch);
        let adv = if self.advances.is_empty() {
            (self.units_per_em / 2).max(1)
        } else if (gid as usize) < self.advances.len() {
            self.advances[gid as usize]
        } else {
            *self.advances.last().unwrap()
        };
        let scale = font_size / (self.units_per_em.max(1) as f32);
        let raw_w = (adv as f32) * scale;
        if ch == '\t' {
            raw_w * 4.0
        } else {
            raw_w
        }
    }

    pub fn measure_text(&self, text: &str, font_size: f32) -> f32 {
        text.chars().map(|c| self.advance_width_pt(c, font_size)).sum()
    }

    pub fn ascent_ratio(&self) -> f32 {
        if self.units_per_em == 0 || self.ascent <= 0 {
            return 0.85;
        }
        ((self.ascent as f32) / (self.units_per_em as f32)).clamp(0.65, 1.05)
    }
}

static FONT_CATALOG: OnceLock<SystemFontCatalog> = OnceLock::new();
static FONT_BYTES_CACHE: OnceLock<Mutex<HashMap<PathBuf, Arc<Vec<u8>>>>> = OnceLock::new();
static TTF_METRICS_CACHE: OnceLock<Mutex<HashMap<PathBuf, Option<Arc<TtfMetrics>>>>> =
    OnceLock::new();

fn bytes_cache() -> &'static Mutex<HashMap<PathBuf, Arc<Vec<u8>>>> {
    FONT_BYTES_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn metrics_cache() -> &'static Mutex<HashMap<PathBuf, Option<Arc<TtfMetrics>>>> {
    TTF_METRICS_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

#[inline]
fn read_u16_be(buf: &[u8], off: usize) -> Option<u16> {
    let b = buf.get(off..off + 2)?;
    Some(u16::from_be_bytes([b[0], b[1]]))
}

#[inline]
fn read_i16_be(buf: &[u8], off: usize) -> Option<i16> {
    let b = buf.get(off..off + 2)?;
    Some(i16::from_be_bytes([b[0], b[1]]))
}

#[inline]
fn read_u32_be(buf: &[u8], off: usize) -> Option<u32> {
    let b = buf.get(off..off + 4)?;
    Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

fn font_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(win) = std::env::var("WINDIR") {
        dirs.push(PathBuf::from(win).join("Fonts"));
    } else {
        dirs.push(PathBuf::from(r"C:\Windows\Fonts"));
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        dirs.push(PathBuf::from(local).join("Microsoft").join("Windows").join("Fonts"));
    }
    dirs
}

fn find_font_file(candidates: &[&str]) -> Option<PathBuf> {
    let dirs = font_dirs();
    for name in candidates {
        for d in &dirs {
            let p = d.join(name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

fn normalize_family_key(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn decode_name_string(platform_id: u16, raw: &[u8]) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    let s = if platform_id == 3 || platform_id == 0 {
        if raw.len() % 2 != 0 {
            return None;
        }
        let units: Vec<u16> = raw
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16(&units).ok()?
    } else if platform_id == 1 {
        raw.iter()
            .map(|&b| if b < 128 { b as char } else { '?' })
            .collect()
    } else {
        return None;
    };
    let trimmed = s.trim().trim_matches('\0').trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

struct ParsedHeaderMeta {
    family: String,
    weight: u16,
    width: u16,
    bold: bool,
    italic: bool,
}

fn read_table_dir_from_file(path: &Path) -> Option<(File, HashMap<[u8; 4], (u32, u32)>)> {
    let mut file = File::open(path).ok()?;
    let mut hdr = [0u8; 12];
    file.read_exact(&mut hdr).ok()?;
    let sfnt_ver = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
    // Accept standard TrueType (0x00010000 or "true"); skip OpenType CFF/TTC collections
    if sfnt_ver != 0x0001_0000 && sfnt_ver != u32::from_be_bytes(*b"true") {
        return None;
    }
    let num_tables = u16::from_be_bytes([hdr[4], hdr[5]]) as usize;
    if num_tables == 0 || num_tables > 128 {
        return None;
    }
    let mut dir_buf = vec![0u8; num_tables * 16];
    file.read_exact(&mut dir_buf).ok()?;
    let mut tables = HashMap::with_capacity(num_tables);
    for chunk in dir_buf.chunks_exact(16) {
        let tag = [chunk[0], chunk[1], chunk[2], chunk[3]];
        let offset = u32::from_be_bytes([chunk[8], chunk[9], chunk[10], chunk[11]]);
        let length = u32::from_be_bytes([chunk[12], chunk[13], chunk[14], chunk[15]]);
        tables.insert(tag, (offset, length));
    }
    Some((file, tables))
}

fn read_table_slice(file: &mut File, offset: u32, length: u32, max_len: u32) -> Option<Vec<u8>> {
    if length == 0 || length > max_len {
        return None;
    }
    file.seek(SeekFrom::Start(offset as u64)).ok()?;
    let mut buf = vec![0u8; length as usize];
    file.read_exact(&mut buf).ok()?;
    Some(buf)
}

fn parse_ttf_header_meta(path: &Path) -> Option<ParsedHeaderMeta> {
    let (mut file, tables) = read_table_dir_from_file(path)?;
    // Require core TrueType outline + metrics tables
    if !tables.contains_key(b"name")
        || !tables.contains_key(b"head")
        || !tables.contains_key(b"cmap")
        || !tables.contains_key(b"hmtx")
    {
        return None;
    }

    let name_bytes = {
        let &(off, len) = tables.get(b"name")?;
        read_table_slice(&mut file, off, len, 512 * 1024)?
    };
    let count = read_u16_be(&name_bytes, 2)? as usize;
    let str_off = read_u16_be(&name_bytes, 4)? as usize;

    let mut best_id16: Option<(u8, String)> = None;
    let mut best_id1: Option<(u8, String)> = None;
    let mut best_subfamily: Option<(u8, String)> = None;

    for i in 0..count {
        let rec = 6 + i * 12;
        let Some(platform_id) = read_u16_be(&name_bytes, rec) else {
            break;
        };
        let encoding_id = read_u16_be(&name_bytes, rec + 2)?;
        let lang_id = read_u16_be(&name_bytes, rec + 4)?;
        let name_id = read_u16_be(&name_bytes, rec + 6)?;
        let len = read_u16_be(&name_bytes, rec + 8)? as usize;
        let off = read_u16_be(&name_bytes, rec + 10)? as usize;
        if name_id != 1 && name_id != 2 && name_id != 16 && name_id != 17 {
            continue;
        }
        let abs = str_off + off;
        let Some(raw) = name_bytes.get(abs..abs + len) else {
            continue;
        };
        let Some(decoded) = decode_name_string(platform_id, raw) else {
            continue;
        };
        let rank: u8 = match (platform_id, encoding_id, lang_id) {
            (3, 1, 0x0409) => 4,
            (3, _, 0x0409) => 3,
            (3, _, _) => 2,
            (0, _, _) => 2,
            (1, 0, 0) => 1,
            _ => 0,
        };
        if rank == 0 {
            continue;
        }
        match name_id {
            16 => {
                if best_id16.as_ref().map_or(true, |(r, _)| rank > *r) {
                    best_id16 = Some((rank, decoded));
                }
            }
            1 => {
                if best_id1.as_ref().map_or(true, |(r, _)| rank > *r) {
                    best_id1 = Some((rank, decoded));
                }
            }
            17 | 2 => {
                let bonus = if name_id == 17 { rank + 2 } else { rank };
                if best_subfamily.as_ref().map_or(true, |(r, _)| bonus > *r) {
                    best_subfamily = Some((bonus, decoded));
                }
            }
            _ => {}
        }
    }

    let family = best_id16.or(best_id1)?.1;
    if family.starts_with('@') {
        return None;
    }
    let fam_lower = family.to_ascii_lowercase();
    if fam_lower.contains("wingding")
        || fam_lower.contains("webding")
        || fam_lower.contains("marlett")
        || fam_lower.contains("symbol")
        || fam_lower.contains("mdl2")
        || fam_lower.contains("fluent icons")
        || fam_lower.contains("emoji")
    {
        return None;
    }

    let mut mac_style = 0u16;
    if let Some(&(off, len)) = tables.get(b"head") {
        if let Some(head_bytes) = read_table_slice(&mut file, off, len, 1024) {
            mac_style = read_u16_be(&head_bytes, 44).unwrap_or(0);
        }
    }

    let mut os2_weight = None;
    let mut os2_width = 5u16;
    let mut os2_sel = 0u16;
    if let Some(&(off, len)) = tables.get(b"OS/2") {
        if let Some(os2_bytes) = read_table_slice(&mut file, off, len, 2048) {
            os2_weight = read_u16_be(&os2_bytes, 4);
            os2_width = read_u16_be(&os2_bytes, 6).unwrap_or(5);
            os2_sel = read_u16_be(&os2_bytes, 62).unwrap_or(0);
        }
    }

    let sub_lower = best_subfamily
        .map(|(_, s)| s.to_ascii_lowercase())
        .unwrap_or_default();
    let weight = os2_weight.unwrap_or_else(|| {
        if (mac_style & 1) != 0 || sub_lower.contains("bold") {
            700
        } else {
            400
        }
    });
    let bold = (os2_sel & (1 << 5)) != 0
        || (mac_style & 1) != 0
        || weight >= 600
        || sub_lower.contains("bold")
        || sub_lower.contains("black")
        || sub_lower.contains("heavy");
    let italic = (os2_sel & 1) != 0
        || (os2_sel & (1 << 9)) != 0
        || (mac_style & 2) != 0
        || sub_lower.contains("italic")
        || sub_lower.contains("oblique")
        || sub_lower.contains("slanted");

    Some(ParsedHeaderMeta {
        family,
        weight,
        width: os2_width,
        bold,
        italic,
    })
}

fn parse_cmap_subtable(sub: &[u8]) -> Option<CmapData> {
    let fmt = read_u16_be(sub, 0)?;
    if fmt == 12 {
        let num_groups = read_u32_be(sub, 12)? as usize;
        if num_groups > 200_000 {
            return None;
        }
        let mut groups = Vec::with_capacity(num_groups);
        for i in 0..num_groups {
            let off = 16 + i * 12;
            let start = read_u32_be(sub, off)?;
            let end = read_u32_be(sub, off + 4)?;
            let start_gid = read_u32_be(sub, off + 8)?;
            if end >= start {
                groups.push((start, end, start_gid));
            }
        }
        return Some(CmapData::Format12 { groups });
    }
    if fmt == 4 {
        let seg_count_x2 = read_u16_be(sub, 6)? as usize;
        if seg_count_x2 == 0 || seg_count_x2 % 2 != 0 {
            return None;
        }
        let seg_count = seg_count_x2 / 2;
        if seg_count > 65_536 {
            return None;
        }
        let end_base = 14;
        let start_base = end_base + seg_count * 2 + 2;
        let delta_base = start_base + seg_count * 2;
        let range_base = delta_base + seg_count * 2;
        if sub.len() < range_base + seg_count * 2 {
            return None;
        }
        let mut segs = Vec::with_capacity(seg_count);
        for i in 0..seg_count {
            let end_code = read_u16_be(sub, end_base + i * 2)?;
            let start_code = read_u16_be(sub, start_base + i * 2)?;
            let id_delta = read_i16_be(sub, delta_base + i * 2)?;
            let id_range_offset = read_u16_be(sub, range_base + i * 2)?;
            let ro_pos = range_base + i * 2;
            let glyph_array_offset = if id_range_offset == 0 {
                0
            } else {
                ro_pos + (id_range_offset as usize)
            };
            segs.push(CmapFormat4Seg {
                start_code,
                end_code,
                id_delta,
                id_range_offset,
                glyph_array_offset,
            });
        }
        return Some(CmapData::Format4 {
            segs,
            raw_subtable: sub.to_vec(),
        });
    }
    None
}

fn parse_ttf_metrics_from_bytes(bytes: &[u8]) -> Option<TtfMetrics> {
    if bytes.len() < 12 {
        return None;
    }
    let sfnt_ver = read_u32_be(bytes, 0)?;
    if sfnt_ver != 0x0001_0000 && sfnt_ver != u32::from_be_bytes(*b"true") {
        return None;
    }
    let num_tables = read_u16_be(bytes, 4)? as usize;
    let mut table_slices: HashMap<[u8; 4], &[u8]> = HashMap::with_capacity(num_tables);
    for i in 0..num_tables {
        let rec = 12 + i * 16;
        let tag_b = bytes.get(rec..rec + 4)?;
        let tag = [tag_b[0], tag_b[1], tag_b[2], tag_b[3]];
        let off = read_u32_be(bytes, rec + 8)? as usize;
        let len = read_u32_be(bytes, rec + 12)? as usize;
        if let Some(sl) = bytes.get(off..off.saturating_add(len)) {
            table_slices.insert(tag, sl);
        }
    }

    let head = *table_slices.get(b"head")?;
    let units_per_em = read_u16_be(head, 18)?.max(1);

    let hhea = *table_slices.get(b"hhea")?;
    let ascent = read_i16_be(hhea, 4)?;
    let descent = read_i16_be(hhea, 6)?;
    let num_h_metrics = read_u16_be(hhea, 34)? as usize;

    let hmtx = *table_slices.get(b"hmtx")?;
    let count = num_h_metrics.min(hmtx.len() / 4);
    let mut advances = Vec::with_capacity(count);
    for i in 0..count {
        advances.push(read_u16_be(hmtx, i * 4)?);
    }

    let mut x_extents = Vec::new();
    if let (Some(loca), Some(glyf), Some(maxp)) = (
        table_slices.get(b"loca"),
        table_slices.get(b"glyf"),
        table_slices.get(b"maxp"),
    ) {
        let long_loca = read_i16_be(head, 50).unwrap_or(0) != 0;
        let num_glyphs = read_u16_be(maxp, 4).unwrap_or(0) as usize;
        let offset_of = |i: usize| -> Option<usize> {
            if long_loca {
                read_u32_be(loca, i * 4).map(|v| v as usize)
            } else {
                read_u16_be(loca, i * 2).map(|v| v as usize * 2)
            }
        };
        x_extents.reserve(num_glyphs);
        for g in 0..num_glyphs {
            let ext = match (offset_of(g), offset_of(g + 1)) {
                (Some(a), Some(b)) if b > a => read_i16_be(glyf, a + 2).zip(read_i16_be(glyf, a + 6)),
                _ => None,
            };
            x_extents.push(ext.unwrap_or((0, 0)));
        }
    }

    let cmap_tbl = *table_slices.get(b"cmap")?;
    let num_sub = read_u16_be(cmap_tbl, 2)? as usize;
    let mut best_rank = 0u8;
    let mut best_cmap: Option<CmapData> = None;
    for i in 0..num_sub {
        let rec = 4 + i * 8;
        let Some(plat) = read_u16_be(cmap_tbl, rec) else {
            break;
        };
        let enc = read_u16_be(cmap_tbl, rec + 2)?;
        let off = read_u32_be(cmap_tbl, rec + 4)? as usize;
        let Some(sub) = cmap_tbl.get(off..) else {
            continue;
        };
        let Some(fmt) = read_u16_be(sub, 0) else {
            continue;
        };
        let rank = match (plat, enc, fmt) {
            (3, 10, 12) => 10,
            (0, 4, 12) => 9,
            (3, 1, 4) => 8,
            (0, 3, 4) => 7,
            (0, _, 12) => 6,
            (0, _, 4) => 5,
            (_, _, 12) => 4,
            (_, _, 4) => 3,
            _ => 0,
        };
        if rank > best_rank {
            if let Some(parsed) = parse_cmap_subtable(sub) {
                best_rank = rank;
                best_cmap = Some(parsed);
            }
        }
    }

    Some(TtfMetrics {
        units_per_em,
        ascent,
        descent,
        advances,
        x_extents,
        cmap: best_cmap?,
        codes: OnceLock::new(),
    })
}

fn build_catalog() -> SystemFontCatalog {
    let mut family_map: BTreeMap<String, FamilyEntry> = BTreeMap::new();

    for dir in font_dirs() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let is_ttf = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("ttf"))
                .unwrap_or(false);
            if !is_ttf || !path.is_file() {
                continue;
            }
            let Some(meta) = parse_ttf_header_meta(&path) else {
                continue;
            };
            let key = meta.family.to_ascii_lowercase();
            let fam_entry = family_map.entry(key).or_insert_with(|| FamilyEntry {
                family: meta.family.clone(),
                variants: Vec::new(),
            });
            fam_entry.variants.push(FontVariant {
                path,
                weight: meta.weight,
                width: meta.width,
                bold: meta.bold,
                italic: meta.italic,
            });
        }
    }

    let mut ordered_families = Vec::new();
    let mut core_seen = std::collections::HashSet::new();

    // Keep the 8 core Windows families FIRST in exact order
    for m in FONT_TABLE {
        let lower = m.family.to_ascii_lowercase();
        if let Some(entry) = family_map.get(&lower) {
            core_seen.insert(lower);
            ordered_families.push(FontFamilyInfo {
                family: m.family.to_string(),
                has_bold: entry.variants.iter().any(|v| v.bold) || find_font_file(m.bold).is_some(),
                has_italic: entry.variants.iter().any(|v| v.italic)
                    || find_font_file(m.italic).is_some(),
            });
        } else if find_font_file(m.regular).is_some() {
            core_seen.insert(lower);
            ordered_families.push(FontFamilyInfo {
                family: m.family.to_string(),
                has_bold: find_font_file(m.bold).is_some(),
                has_italic: find_font_file(m.italic).is_some(),
            });
        }
    }

    let mut extras: Vec<FontFamilyInfo> = family_map
        .iter()
        .filter(|(k, _)| !core_seen.contains(*k))
        .map(|(_, entry)| FontFamilyInfo {
            family: entry.family.clone(),
            has_bold: entry.variants.iter().any(|v| v.bold),
            has_italic: entry.variants.iter().any(|v| v.italic),
        })
        .collect();
    extras.sort_by(|a, b| a.family.to_lowercase().cmp(&b.family.to_lowercase()));
    ordered_families.extend(extras);

    let mut by_norm = HashMap::with_capacity(family_map.len());
    for (lower, entry) in &family_map {
        let nk = normalize_family_key(&entry.family);
        if !nk.is_empty() {
            by_norm.entry(nk).or_insert_with(|| lower.clone());
        }
    }

    SystemFontCatalog {
        ordered_families,
        by_lower: family_map.into_iter().collect(),
        by_norm,
    }
}

fn catalog() -> &'static SystemFontCatalog {
    FONT_CATALOG.get_or_init(build_catalog)
}

fn pick_variant(entry: &FamilyEntry, bold: bool, italic: bool) -> Option<&FontVariant> {
    if entry.variants.is_empty() {
        return None;
    }
    let score = |v: &FontVariant| -> i32 {
        let mut s = 0;
        if v.bold == bold {
            s += 4;
        }
        if v.italic == italic {
            s += 4;
        }
        // Prefer standard width (usWidthClass == 5) and standard Regular (400) / Bold (700) weights
        let width_bonus = if v.width == 5 {
            500
        } else {
            -((v.width as i32 - 5).abs() * 100)
        };
        let target_w = if bold { 700 } else { 400 };
        let w_diff = (v.weight as i32 - target_w).abs();
        s * 1000 + width_bonus - w_diff
    };
    entry.variants.iter().max_by_key(|v| score(v))
}

const SYMBOL_FALLBACK: &str = "Segoe UI Symbol";
const GLYPH_FALLBACKS: &[&str] = &["Times New Roman", "Arial", "Segoe UI", SYMBOL_FALLBACK];

fn resolve_font_path(family: &str, bold: bool, italic: bool) -> Option<PathBuf> {
    let norm = family.trim().to_ascii_lowercase();
    let nk = normalize_family_key(family);

    // Hidden from the font list, but the only stock font with check marks and arrows
    if norm == SYMBOL_FALLBACK.to_ascii_lowercase() {
        return find_font_file(&["seguisym.ttf"]);
    }

    // 1. Check built-in core Windows families FIRST so narrow/condensed subfamilies (e.g. ARIALN.TTF)
    // sharing typographic nameID=16 never shadow Microsoft's full Unicode core .ttf files.
    if let Some(core_entry) = FONT_TABLE
        .iter()
        .find(|m| m.family.to_ascii_lowercase() == norm || (!nk.is_empty() && normalize_family_key(m.family) == nk))
    {
        let candidates = match (bold, italic) {
            (true, true) => &[core_entry.bold_italic, core_entry.bold, core_entry.regular][..],
            (true, false) => &[core_entry.bold, core_entry.regular][..],
            (false, true) => &[core_entry.italic, core_entry.regular][..],
            (false, false) => &[core_entry.regular][..],
        };
        for group in candidates {
            if let Some(p) = find_font_file(group) {
                return Some(p);
            }
        }
    }

    let cat = catalog();

    if let Some(entry) = cat.by_lower.get(&norm) {
        if let Some(v) = pick_variant(entry, bold, italic) {
            return Some(v.path.clone());
        }
    }
    if let Some(lower_key) = cat.by_norm.get(&nk) {
        if let Some(entry) = cat.by_lower.get(lower_key) {
            if let Some(v) = pick_variant(entry, bold, italic) {
                return Some(v.path.clone());
            }
        }
    }

    let entry = FONT_TABLE
        .iter()
        .find(|m| {
            let mf = m.family.to_lowercase();
            norm == mf || (!norm.is_empty() && (norm.contains(&mf) || mf.contains(&norm)))
        })
        .unwrap_or(&FONT_TABLE[0]);

    let candidates = match (bold, italic) {
        (true, true) => &[entry.bold_italic, entry.bold, entry.regular][..],
        (true, false) => &[entry.bold, entry.regular][..],
        (false, true) => &[entry.italic, entry.regular][..],
        (false, false) => &[entry.regular][..],
    };

    for group in candidates {
        if let Some(p) = find_font_file(group) {
            return Some(p);
        }
    }

    for fb in &["arial.ttf", "segoeui.ttf", "times.ttf", "tahoma.ttf"] {
        if let Some(p) = find_font_file(&[fb]) {
            return Some(p);
        }
    }
    None
}

fn load_cached_bytes(path: &Path) -> PdfResult<Arc<Vec<u8>>> {
    {
        let g = bytes_cache().lock().unwrap();
        if let Some(hit) = g.get(path) {
            return Ok(Arc::clone(hit));
        }
    }
    let data = Arc::new(std::fs::read(path)?);
    let mut g = bytes_cache().lock().unwrap();
    if g.len() > 64 {
        g.clear();
    }
    g.insert(path.to_path_buf(), Arc::clone(&data));
    Ok(data)
}

pub fn get_ttf_metrics(family: &str, bold: bool, italic: bool) -> Option<Arc<TtfMetrics>> {
    let path = resolve_font_path(family, bold, italic)?;
    {
        let g = metrics_cache().lock().unwrap();
        if let Some(cached) = g.get(&path) {
            return cached.clone();
        }
    }
    let bytes = load_cached_bytes(&path).ok()?;
    let parsed = parse_ttf_metrics_from_bytes(&bytes).map(Arc::new);
    let mut g = metrics_cache().lock().unwrap();
    if g.len() > 64 {
        g.clear();
    }
    g.insert(path, parsed.clone());
    parsed
}

pub fn measure_text_width_pt(
    family: &str,
    bold: bool,
    italic: bool,
    font_size: f32,
    text: &str,
) -> Option<f32> {
    if text.is_empty() {
        return Some(0.0);
    }
    let metrics = get_ttf_metrics(family, bold, italic)?;
    Some(metrics.measure_text(text, font_size))
}

/// Left and right side bearing of `ch` in points, when the font is known.
pub fn side_bearings_pt(family: &str, bold: bool, italic: bool, font_size: f32, ch: char) -> Option<(f32, f32)> {
    get_ttf_metrics(family, bold, italic)?.side_bearings_pt(ch, font_size)
}

/// Family that can draw `ch`: `family` itself, else the first installed fallback with that glyph.
/// Without this a missing glyph is written as an empty box.
pub fn family_with_glyph(family: &str, bold: bool, italic: bool, ch: char) -> String {
    if ch.is_whitespace() || get_ttf_metrics(family, bold, italic).is_some_and(|m| m.has_glyph(ch)) {
        return family.to_string();
    }
    GLYPH_FALLBACKS
        .iter()
        .find(|f| get_ttf_metrics(f, bold, italic).is_some_and(|m| m.has_glyph(ch)))
        .map(|f| f.to_string())
        .unwrap_or_else(|| family.to_string())
}

/// `family` when it can draw all of `text`, else the first installed fallback that can.
pub fn family_for_text(family: &str, bold: bool, italic: bool, text: &str) -> String {
    let fits = |f: &str| {
        get_ttf_metrics(f, bold, italic).is_some_and(|m| text.chars().all(|c| c.is_whitespace() || m.has_glyph(c)))
    };
    if fits(family) {
        return family.to_string();
    }
    GLYPH_FALLBACKS.iter().find(|f| fits(f)).unwrap_or(&family).to_string()
}

/// Text as the user should see and edit it. PDFium reports many visible hyphens as U+0002,
/// U+FFFE or U+00AD; those, and invisible control characters, have no glyph to draw.
pub fn normalize_editable_text(raw: &str) -> String {
    raw.chars()
        .filter_map(|ch| match ch {
            '\u{0002}' | '\u{FFFE}' | '\u{00AD}' | '\u{2010}' | '\u{2011}' => Some('-'),
            '\u{00A0}' => Some(' '),
            '\n' | '\t' => Some(ch),
            '\r' | '\u{FEFF}' | '\u{200B}'..='\u{200D}' | '\u{2060}' => None,
            c if c.is_control() => None,
            c => Some(typed_char(c)),
        })
        .collect()
}

/// The character people type for a look-alike that files written by PDFium report instead,
/// because both share a glyph.
pub fn typed_char(c: char) -> char {
    match c {
        '\u{037E}' | '\u{FE14}' => ';',
        '\u{FD3E}' => '(',
        '\u{FD3F}' => ')',
        '\u{02B9}' => '\'',
        '\u{02BA}' => '"',
        '\u{A78F}' => '·',
        c => c,
    }
}

pub fn font_ascent_ratio(family: &str, bold: bool, italic: bool) -> f32 {
    get_ttf_metrics(family, bold, italic)
        .map(|m| m.ascent_ratio())
        .unwrap_or(0.85)
}

pub fn list_available_fonts() -> Vec<FontFamilyInfo> {
    catalog().ordered_families.clone()
}

pub fn load_font_bytes(family: &str, bold: bool, italic: bool) -> PdfResult<Vec<u8>> {
    if let Some(path) = resolve_font_path(family, bold, italic) {
        let arc = load_cached_bytes(&path)?;
        return Ok((*arc).clone());
    }
    Err(PdfError::Font(format!(
        "No TrueType (.ttf) font found on system for '{}'",
        family
    )))
}

fn strip_subset_prefix(raw: &str) -> &str {
    match raw.split_once('+') {
        Some((tag, rest)) if tag.len() == 6 && tag.bytes().all(|b| b.is_ascii_uppercase()) => {
            rest
        }
        _ => raw,
    }
}

fn strip_ps_style_suffix(raw: &str) -> String {
    let mut t = normalize_family_key(raw);
    for suf in [
        "psmt",
        "mt",
        "ps",
        "bolditalic",
        "boldoblique",
        "semibolditalic",
        "demibolditalic",
        "bold",
        "italic",
        "oblique",
        "slanted",
        "regular",
        "roman",
        "medium",
        "semibold",
        "demibold",
        "demi",
        "light",
        "thin",
        "black",
        "heavy",
        "bd",
        "bi",
    ] {
        loop {
            if let Some(stripped) = t.strip_suffix(suf) {
                if stripped.len() >= 3 {
                    t = stripped.to_string();
                    continue;
                }
            }
            break;
        }
    }
    t
}

/// Foxit-style font matching: turns raw PDF font name + PDFium descriptor hints
/// (`FPDFFont_GetFamilyName`, `GetWeight`, `GetItalicAngle`, `GetFlags`) into the
/// closest installed Windows system TrueType family + `(bold, italic)`.
pub fn match_system_font(
    raw_pdf_name: &str,
    family_hint: Option<&str>,
    weight_hint: Option<i32>,
    italic_hint: Option<bool>,
    flags_hint: Option<i32>,
) -> (String, bool, bool) {
    let stripped_raw = strip_subset_prefix(raw_pdf_name);
    let lower_raw = stripped_raw.to_ascii_lowercase();
    let lower_hint = family_hint
        .map(|s| strip_subset_prefix(s).trim().to_ascii_lowercase())
        .unwrap_or_default();

    let name_bold = lower_raw.contains("bold")
        || lower_raw.ends_with("bd")
        || lower_raw.contains("-bd")
        || lower_raw.contains(",bd")
        || lower_raw.contains("black")
        || lower_raw.contains("heavy")
        || lower_raw.contains("semibold")
        || lower_raw.contains("demi");
    let bold = weight_hint.map(|w| w >= 600).unwrap_or(false) || name_bold;

    let name_italic = lower_raw.contains("italic")
        || lower_raw.contains("oblique")
        || lower_raw.contains("slanted")
        || lower_raw.ends_with("bi")
        || lower_raw.ends_with("it");
    let flag_italic = flags_hint.map(|f| (f & 64) != 0).unwrap_or(false);
    let italic = italic_hint.unwrap_or(false) || name_italic || flag_italic;

    let cat = catalog();

    let try_resolve_name = |candidate: &str| -> Option<String> {
        let trimmed = candidate.trim();
        if trimmed.is_empty() {
            return None;
        }
        let lower = trimmed.to_ascii_lowercase();
        if let Some(entry) = cat.by_lower.get(&lower) {
            return Some(entry.family.clone());
        }
        let clean = strip_ps_style_suffix(trimmed);
        if clean.is_empty() {
            return None;
        }
        // Standard PDF Base-14 & common cross-platform aliases
        let alias = match clean.as_str() {
            "helvetica" | "helveticaneue" | "nimbussan" | "nimbussans" | "nimbussansl"
            | "liberationsans" | "arial" | "arialmt" => Some("Arial"),
            "times" | "timesroman" | "timesnewroman" | "nimbusrom" | "nimbusromno9l"
            | "liberationserif" | "cgtimes" => Some("Times New Roman"),
            "courier" | "couriernew" | "nimbusmon" | "nimbusmono" | "liberationmono" => {
                Some("Courier New")
            }
            "segoeui" => Some("Segoe UI"),
            "calibri" => Some("Calibri"),
            "cambria" => Some("Cambria"),
            "tahoma" => Some("Tahoma"),
            "verdana" => Some("Verdana"),
            "consolas" => Some("Consolas"),
            "georgia" => Some("Georgia"),
            "garamond" => Some("Garamond"),
            _ => None,
        };
        if let Some(a) = alias {
            if let Some(entry) = cat.by_lower.get(&a.to_ascii_lowercase()) {
                return Some(entry.family.clone());
            }
            return Some(a.to_string());
        }
        if let Some(lower_key) = cat.by_norm.get(&clean) {
            if let Some(entry) = cat.by_lower.get(lower_key) {
                return Some(entry.family.clone());
            }
        }
        // Prefix match on normalized family name
        for (nk, lower_key) in &cat.by_norm {
            if nk == &clean || (clean.len() >= 4 && (nk.starts_with(&clean) || clean.starts_with(nk)))
            {
                if let Some(entry) = cat.by_lower.get(lower_key) {
                    return Some(entry.family.clone());
                }
            }
        }
        None
    };

    if !lower_hint.is_empty() {
        if let Some(fam) = try_resolve_name(&lower_hint) {
            return (fam, bold, italic);
        }
    }
    if let Some(fam) = try_resolve_name(stripped_raw) {
        return (fam, bold, italic);
    }

    // Fallback via ISO 32000 Table 123 FontDescriptor Flags
    if let Some(flags) = flags_hint {
        if (flags & 1) != 0 {
            return ("Courier New".to_string(), bold, italic);
        }
        if (flags & 2) != 0 {
            return ("Times New Roman".to_string(), bold, italic);
        }
    }

    ("Arial".to_string(), bold, italic)
}
