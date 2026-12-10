use crate::types::{FontFamilyInfo, PdfError, PdfResult};
use std::path::PathBuf;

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

pub fn list_available_fonts() -> Vec<FontFamilyInfo> {
    let mut out = Vec::new();
    for m in FONT_TABLE {
        if find_font_file(m.regular).is_some() {
            out.push(FontFamilyInfo {
                family: m.family.to_string(),
                has_bold: find_font_file(m.bold).is_some(),
                has_italic: find_font_file(m.italic).is_some(),
            });
        }
    }
    out
}

pub fn load_font_bytes(family: &str, bold: bool, italic: bool) -> PdfResult<Vec<u8>> {
    let norm = family.trim().to_lowercase();
    let entry = FONT_TABLE
        .iter()
        .find(|m| {
            let mf = m.family.to_lowercase();
            norm == mf || norm.contains(&mf) || mf.contains(&norm)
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
            return Ok(std::fs::read(p)?);
        }
    }

    // Global fallback to Arial / Segoe UI / Times
    for fb in &["arial.ttf", "segoeui.ttf", "times.ttf", "tahoma.ttf"] {
        if let Some(p) = find_font_file(&[fb]) {
            return Ok(std::fs::read(p)?);
        }
    }

    Err(PdfError::Font(format!(
        "No TrueType (.ttf) font found on system for '{}'",
        family
    )))
}
