# Changelog

All notable changes to **RustPDF** are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

---

## [0.3.0] - 2026-12-15

### Added
- **Strict `< X` Target-Size PDF Compression Engine (`crates/pdf-core/src/compress.rs`):** 4-stage pure-Rust compression pipeline keeping compressed output valid, text-selectable, and verified readable by PDFium before acceptance:
  - **Lossless Stage:** Two-pass SHA-256 XObject/font stream deduplication, metadata/thumbnail/`PieceInfo` junk removal, and `zopfli` non-image stream squeezing.
  - **MozJPEG & Bi-Level Scan Encoding:** `mozjpeg-rs` Baseline + Trellis + optional Grayscale JPEG re-encoding, opaque `/SMask` stripping, and `fax` CCITT Group 4 1-bit bi-level scan encoding with Otsu thresholding.
  - **Strict Under-Limit Target Solver:** CTM-aware Form-recursive display DPI calculation and `rayon`-parallel Hybrid Binary + Log-Secant search calibrated ~5.5% below the chosen `< X` limit so compressed `.pdf` files pass both binary (`1024`-based) and decimal (`1000`-based) upload limits, with live progress and cancellation via `audit_pdf_space`, `compress_pdf_advanced`, and `cancel_compress_pdf`.
- **Minimal `< X` & On-Demand Custom Compression UI (`CompressPanel.tsx`):** Unified compression view across Pages Ribbon and File Backstage (*Optimize PDF*) featuring 1-line current file size, conditional 1-line signed-PDF warning, a 3×2 fixed option grid (`< 500 KB`, `< 1 MB`, `< 2 MB`, `< 5 MB`, `< 10 MB`) plus an on-demand `Custom` (`Tùy chọn`) tile that reveals the `< [value] [KB|MB]` bar only when selected, grayscale fallback toggle, and Save as new file option (while keeping Export Image PNG/JPEG DPI untouched).
- **Native Markdown Reader, Editor & PDF Export (`src/markdown/`, `src-tauri/src/markdown.rs`, `src-tauri/src/md_export.rs`):** Multi-tab `.md`/`.markdown` workspace supporting **Reader**, **Source** (CodeMirror 6), and **Split** views with bidirectional synchronized scrolling; `markdown-it` + DOMPurify + `highlight.js` + KaTeX math + Mermaid diagrams; live disk-change watcher; configurable native PDF export (page margins, paper sizes, headers/footers, TOC); and a dedicated blue `.md` Explorer icon (`rustpdf-md.ico`) with `RustPDF.Markdown` file association.

### Changed
- **Test Coverage Expansion:** Expanded Rust workspace tests from 49 to **57 tests** (`47` `pdf-core` + `9` `rustpdf_lib` + `1` `shell-preview`, including strict `< target_bytes` compression, space audit/deduplication, CCITT G4 bi-level scan ratio, ISO 32000 multi-signature incremental verification vs. content tampering, Markdown asset traversal guard, and BOM/CRLF disk-watch tests), and updated E2E Suites 18 & 26 for `< X` compression and multi-signature status.

### Fixed
- **ISO 32000-1 / DocMDP Multi-Signature Verification (`crates/pdf-core/src/signing.rs`, `App.tsx`, `SignSecurityModal.tsx`):** Eliminated false *"document was altered/updated after signing"* banner warnings on valid sequentially multi-signed PDFs (such as multi-step government/VGCA signatures and seals). Signatures are ordered chronologically by `ByteRange` end and checked across revisions (`pages`, geometry, decoded `/Contents`, `/Resources`, `/Annots`, and `/DocMDP /P` permission level) so clean subsequent signatures keep the green trusted status while actual page/content modifications or unauthorized trailing edits remain flagged.

---

## [0.2.1] - 2026-12-11

### Added
- **F11 Fullscreen Presentation Mode:** Native Windows fullscreen presentation (`F11`, Home Ribbon **Present** button, or Status Bar toggle) on a dark `#0b0d12` theater stage with an auto-hiding floating glassmorphism HUD, full slide keyboard navigation (`Arrows`, `Space`, `Enter`, `PageUp`/`PageDown`, `Home`/`End`, `Esc`), and automatic restoration of scroll mode, zoom, and panels on exit.
- **Interactive Thumbnail Viewport Drag-Scrolling & Edge Auto-Scroll:** Grab and drag the orange viewport indicator directly inside the Left Sidebar Pages panel to scrub-scroll the main PDF canvas at 60fps in both Continuous and Single-Page modes, with smooth continuous edge auto-scrolling when dragging toward the top or bottom edge.

### Fixed
- **Isolated E2E Dev Server & CDP Ports:** `scripts/e2e-full.mjs` now allocates isolated ephemeral ports for Vite and Edge CDP instead of reusing port `1420`, preventing collisions with other local dev servers.

---

## [0.2.0] - 2026-12-11

### Added
- **Unified Frameless Windows 11 Chrome & 3D Logo:** Integrated logo, centered filename + inline search bar, collapsible Ribbon, DWM rounded corners/borders, and clean ellipsis-truncated Recent Files with borderless right-aligned remove buttons.
- **Bundled Offline Vietnamese & English OCR (Tesseract 5.5):** Dynamically loaded `tesseract55.dll` + `leptonica-1.87.0.dll` with bundled `vie.traineddata` and `eng.traineddata` (automatic fallback to Windows `Windows.Media.Ocr`).
- **Smart Bilingual Search & Auto-OCR:** Vietnamese diacritic-insensitive + English search, hybrid Damerau-Levenshtein + Jaro-Winkler *"Did you mean"* suggestions, automatic OCR scanning on image-only pages, and **Current File ↔ All Open Tabs** toggle with collapsible per-tab result groups.
- **Cross-Window Tab Drag & Whole-Window Dock-to-Merge:** Drag tabs between RustPDF windows or drag an entire window onto another window's tab bar to merge all tabs losslessly via Named Pipe IPC (`window_ipc.rs`).
- **Edit All Mode & Context-Sensitive Smart Hover Cursors:** Edit text and graphics together in **Edit All** (`Sửa tất cả`) alongside **Edit Objects**, **Edit Text**, and **Edit Paragraphs**, with per-object hover cursors (`default`, `text`, `pointer`, `grab`, `move`, `grabbing`, diagonal resize).
- **Universal Image Format Support (incl. AVIF):** Pure-Rust AVIF decoding (`av1oxide`, BSD-2-Clause) + WebP, PNG, JPEG, BMP, GIF, TIFF, ICO, TGA, PNM, QOI + Windows WIC HEIC/HEIF fallback.
- **Organize Studio Overhaul:** Ribbon-style icon toolbar with hover tooltips, standard single-click / `Ctrl+Click` / `Shift+Click` selection, Before/After popover for blank A4/A3 insertion (hidden on multi-select), drag ghost shadow & vertical insertion beam, real external PDF/image thumbnails, in-studio Auto-Rotate, and Extract directly to a new unsaved tab.
- **Full-Height N-Up & Booklet Live Sheet Previews:** 2-column imposition modals with back-page thumbnail preloading, visual layout preset cards, paper size / margin / gap / gutter / LTR-RTL controls, opening directly in a new unsaved tab.
- **Rich Page Numbers Dialog:** 14 popular numbering presets with live examples (`{n}`, `{total}`, `{n:02}`, `{n:03}`, `{roman}`, `{ROMAN}`, `{alpha}`, `{ALPHA}`), custom token builder, and all 6 positions (`Top/Bottom × Left/Center/Right`) with an interactive 6-zone miniature page preview.
- **CAD Area/Perimeter Finish Polish:** 4-way polygon completion (`Enter`, click first vertex, double-click, or inline `✓ Finish (Enter)` button; `Backspace` undo vertex; `Esc` cancel).

### Fixed
- Coherent Vietnamese line & paragraph editing in Edit Text mode (zero-gap syllable shard joining without spurious spaces).
- Existing CAD measurement badges no longer swallow vertex clicks while drawing a new polygon.

---

## [0.1.1] - 2026-12-10

### Added
- Single-instance external Explorer file-open appending into existing window tabs.
- Interactive tab drag-reorder and tear-off into a new window.
- Strict per-tab search isolation and wider 288px navigation/inspector defaults.
- Branded NSIS installer sidebar graphics and `perMachine` (`C:\Program Files\RustPDF`) default PDF registration.
- Theme & language persistence (`%APPDATA%\RustPDF\preferences.json`, default Light + English).
- Universal 5-format digital signature verification, Windows Trusted Root CA chain check, interactive Signature Banner, and 1-click **Restore Signed Version**.

---

## [0.1.0] - 2026-12-10

### Added
- Initial open-source MIT release of **RustPDF** for Windows 10/11 x64.
- Pure-Rust + Google PDFium engine (`pdf-core`), Tauri v2 desktop Ribbon & Backstage UI, true Unicode Vietnamese CID text editing, Paragraph Reflow, No-Color shapes with 2D-aligned shape text, native `FPDFAnnot_*` annotations, CAD measurement, Organize Studio, Imposition, 2-stage compression, AES-128 encryption, PKI digital signing, permanent redaction, native Win32 GDI vector duplex printing, and pure-Rust Explorer Preview COM DLL (`rustpdf-shell-preview`).

[0.3.0]: https://github.com/twan507/rustpdf/releases/tag/v0.3.0
[0.2.1]: https://github.com/twan507/rustpdf/releases/tag/v0.2.1
[0.2.0]: https://github.com/twan507/rustpdf/releases/tag/v0.2.0
[0.1.1]: https://github.com/twan507/rustpdf/releases/tag/v0.1.1
[0.1.0]: https://github.com/twan507/rustpdf/releases/tag/v0.1.0
