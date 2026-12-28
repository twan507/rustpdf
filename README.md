<div align="center">
  <img src="public/logo.png" width="84" alt="RustPDF Logo" />
  <h1>RustPDF</h1>
  <p><strong>Standalone, ultra-fast Windows PDF &amp; Markdown viewer, true content editor, target-size compressor, CAD markup suite, and document security workstation — powered by pure Rust &amp; Google PDFium.</strong></p>

  <p>
    <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue.svg" alt="License: MIT" /></a>
    <img src="https://img.shields.io/badge/Platform-Windows%2010%2F11%20x64-0078D6?logo=windows&logoColor=white" alt="Platform: Windows 10/11 x64" />
    <img src="https://img.shields.io/badge/Core-Rust%20%2B%20PDFium-EA580C?logo=rust&logoColor=white" alt="Core: Rust + PDFium" />
    <img src="https://img.shields.io/badge/Framework-Tauri%20v2-24C8DB?logo=tauri&logoColor=white" alt="Framework: Tauri v2" />
    <a href="https://rustpdf.twan.io.vn/"><img src="https://img.shields.io/badge/Download-v1.0.4%20Setup-16A34A?logo=windows&logoColor=white" alt="Download v1.0.4" /></a>
    <img src="https://img.shields.io/badge/Installer-~20%20MB-16A34A" alt="Installer: ~20 MB" />
    <img src="https://img.shields.io/badge/Tests-448%20Rust%20%C2%B7%2040%20E2E-10B981" alt="Tests: 448 Rust · 40 E2E" />
  </p>

  <p>
    <strong>🇬🇧 English</strong> · <a href="README.vi.md">🇻🇳 Tiếng Việt</a>
  </p>

  <p>
    <a href="#visual-tour">Visual Tour</a> ·
    <a href="#why-rustpdf">Why RustPDF?</a> ·
    <a href="#features">Features</a> ·
    <a href="#architecture">Architecture</a> ·
    <a href="#building-from-source">Build from Source</a> ·
    <a href="#keyboard-shortcuts">Shortcuts</a> ·
    <a href="CONTRIBUTING.md">Contributing</a>
  </p>
</div>

---

## Visual Tour

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/hero-light-vi.png" alt="RustPDF Desktop Ribbon UI — Light Theme (Vietnamese)" />
      <br /><sub><strong>Desktop Ribbon &amp; Multi-Tab Workspace</strong> — Light theme (Vietnamese): tools grouped by purpose, two-tone icons, page thumbnails and several files in tabs</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/hero-dark-en.png" alt="RustPDF Dark Theme & CAD Measurement Inspector (English)" />
      <br /><sub><strong>Dark Mode &amp; CAD Drawing Measurement</strong> — English interface: distance and area read straight off a 1:100 floor plan</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/print-duplex-vi.png" alt="Native Win32 GDI Vector Duplex Print Dialog with Live Preview" />
      <br /><sub><strong>Native Win32 Vector Duplex Printing</strong> — 2-column live A4 preview with real <code>DEVMODEW</code> 1-Sided / 2-Sided Flip Long &amp; Short Edge</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/shape-text-inspector.png" alt="Transparent No-Color Shapes & 2D Aligned Unicode Shape Text Inspector" />
      <br /><sub><strong>True Shape Text &amp; Transparent Styles</strong> — No-Color fill/stroke frames with 2D-aligned Unicode text synced on move &amp; resize</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/merge-files-vi.png" alt="Merge window listing files with their first page, page count and reorder buttons" />
      <br /><sub><strong>Merge Files</strong> — Files in name order with their first page and page count; drag, use the arrows, or add tabs that are already open</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/combine-pages-vi.png" alt="Combine Pages window with open tabs on the left and the new file on the right" />
      <br /><sub><strong>Combine Pages</strong> — Pick single pages from the open tabs on the left and arrange the new file on the right</sub>
    </td>
  </tr>
</table>

---

## Why RustPDF?

Most desktop PDF tools either bundle hundreds of megabytes of Electron and JavaScript PDF parsers or lock essential editing, redaction, and signing features behind subscriptions. **RustPDF** is engineered from the ground up for native Windows speed, accuracy, and total offline privacy:

| Pillar | What RustPDF Delivers |
| :--- | :--- |
| **~20 MB Standalone Installer** | Ships as a single lightweight NSIS installer (`RustPDF_1.0.4_x64-setup.exe`) bundling native Rust binaries, `pdfium.dll`, Tesseract 5.5 Vietnamese/English OCR, pure-Rust `< X` target-size compression (`mozjpeg-rs`, `fax`, `zopfli`), Markdown reader/editor/export, and the Explorer shell extension—no Electron, `PDF.js`, Python, or .NET runtime bloat. |
| **100% Pure Rust + PDFium FFI** | Direct `libloading` FFI to Google PDFium with thread-safe `PDFIUM_LOCK` serialization, LRU `OwnedDoc` caching, async `spawn_blocking`, universal pure-Rust image decoding (including **AVIF** via `av1oxide`), and zero-Base64 binary PNG/JPEG IPC. |
| **True PDF Content Engine** | Edits real `FPDF_PAGEOBJ_TEXT` objects with full Unicode CID TrueType fonts (never whiteout patches), burns true object/pixel redactions, and signs ISO 32000 PKCS#7 detached envelopes. |
| **Bundled Offline Vietnamese & English OCR** | Ships with **Tesseract 5.5** (`vie.traineddata` + `eng.traineddata`) dynamically loaded via C API (with automatic Windows `Windows.Media.Ocr` fallback) — zero extra OS language packs required, 100% offline. |
| **Native Win32 GDI Vector Printing** | Prints directly to Windows printer HDCs with hardware `DEVMODEW` duplexing (`DMDUP_VERTICAL` / `DMDUP_HORIZONTAL`), N-Up, and zero temporary rasterization. |
| **Native Explorer Integration** | Includes a pure-Rust COM DLL (`rustpdf_shell_preview.dll`) implementing `IThumbnailProvider` and `IPreviewHandler`, installed system-wide in `C:\Program Files\RustPDF` by the NSIS installer with per-user HKCU fallback inside the app. |

---

## Features

### 1. Viewing, Navigation & Multi-Tab Safety
- **Ribbon Grouped by Purpose:** Six tabs (*Home*, *Edit*, *Comment*, *Pages*, *Merge & Split*, *Protect & Sign*), each tool in one place. Main tools are large buttons, the rest are small and stacked, all with two-tone icons. In a narrow window buttons shrink to icons with a tooltip, so nothing runs off the edge. **Hand** and **Select** stay on every tab, and the ribbon can be folded away.
- **Frameless Windows 11 Window:** One title bar holds the Quick Access Toolbar, the file name, the search box (`Ctrl+F`), and the panel, language and theme buttons. The **File** menu opens a multi-pane Backstage. The Start screen has three buttons (*Open*, *New PDF*, *New Markdown*) and the recent files.
- **Continuous & Single-Page Modes + Interactive Thumbnail Scrubbing:** Switch effortlessly between Continuous scrolling and centered Single-Page viewing, or grab and drag the orange viewport frame directly inside the left Pages panel to scrub-scroll the canvas at 60fps with continuous top/bottom edge auto-scrolling.
- **F11 Fullscreen Presentation Mode:** Native Windows fullscreen slide presentation (`F11`, Home Ribbon **Present**, or Status Bar toggle) on a dark `#0b0d12` theater stage with an auto-hiding floating glassmorphism HUD, full keyboard slide controls (`Arrows`, `Space`, `Enter`, `Home`/`End`, `Esc`), and automatic state restore on exit.
- **Ultra-Sharp >200% Viewport Tile Rendering:** Caps base full-page bitmaps at 12 MP for instant LRU hits, sends pages to the window losslessly compressed (quicker page jumps, less memory), and dynamically renders crisp high-DPI viewport tiles (up to 6 MP/tile) at deep zoom levels, with off-DOM `Image().decode()` pre-decoding for zero flicker.
- **Silent, Seamless Updates:** Verified updates install quietly in the background when RustPDF is closed or while the machine is idle with no unfinished work or undo history, switching open windows with all tabs intact and showing a one-time status-bar notice on the next input. Reminder dialogs wait 7 days unless a release is marked urgent, **Update now** in **File → Updates** remains available at any time, automatic updates and reminders toggle independently, and no user data is sent.
- **60fps Resizable Workspace:** Smooth CSS-variable resizing for both the Navigation Pane (Thumbnails & Bookmarks) and Properties Inspector without triggering React re-renders.
- **Direct Text Selection in Images & Scanned Pages:** Select, highlight, underline, and copy (`Ctrl+C`) Vietnamese and English text straight from scanned pages or embedded screenshots right on the page—recognized in memory in the background without modifying the PDF or marking it unsaved.
- **Smart Bilingual Search, Auto-OCR & Bookmarks:** Vietnamese diacritic-insensitive + English full-text search with hybrid **Damerau-Levenshtein + Jaro-Winkler** *"Did you mean"* suggestion chips, automatic offline OCR scanning on image-only pages, **Current File ↔ All Open Tabs** toggle with collapsible per-tab result groups, dedicated **Reflow Reader** view, and hierarchical document bookmarks.
- **Bilingual & Theme-Synced:** 100% **English / Vietnamese** instant switching (`src/i18n/vi.ts`) and Light / Dark modes (defaulting to **Light + English**, persisted in `%APPDATA%\RustPDF\preferences.json` and `localStorage`) synchronized directly with Windows 11 DWM rounded corners and borders from the very first frame.
- **Cross-Window Tabs & Multi-Tab Guardrails:** Drag tabs to reorder, tear off into a new window, drag a tab onto another RustPDF window to merge, or **dock an entire window onto another window's tab bar** to merge all tabs losslessly via Named Pipe IPC; plus single-instance Explorer file-open appending, ellipsis tab truncation, right-click tab context menu, duplicate-open detection, and unsaved-changes prompts.

- **Interactive Rulers, Viewport Grid & Draggable Guides:** Toggle page-edge rulers (`Ctrl+R`, supporting `mm`, `cm`, `in`, and `pt`) and a viewport grid (`Ctrl+U`), pull horizontal/vertical alignment guides directly from rulers, and snap moving or resizing objects to grid lines, guides, and page edges.

### 2. True Content Editing
- **Unified Edit Objects & Masked WYSIWYG Inline Text:** Select, hover, drag, resize, rotate, flip, and multi-select/marquee-select **all object types (including text)** inside **Edit Objects** with crisp `1px` borders, `7×7px` handles, off-page placement + magnetic snapping, extended vector shapes (rounded rectangles, ellipses, lines, arrows, dashed/cap/join styles), and Z-order stepping — while **Edit Text** and **Edit Paragraphs** focus strictly on masked on-page inline editing with 8-direction wrap-box resizing and 4-edge border drag-move, backed by context-sensitive hover cursors.
- **Split Text & Join Blocks:** Point between two lines or two characters and click to cut a text block exactly there, or select blocks and join them. Editing a line leaves every other line of the page untouched, and characters missing from the font are drawn with another installed font.
- **True Unicode Vietnamese CID Text Editing & Zero-Bloat Color Updates:** Permanently replaces existing text objects using Windows TrueType fonts loaded as CID fonts (`cid=1`)—supporting full Vietnamese diacritics, multi-line `\n` edits, clean deletion with **zero whiteout rectangles**, and an in-place fast path when changing text color only (0 KB extra font bloat).
- **Paragraph Reflow Engine:** Groups related lines (merging touching Vietnamese syllable shards without spurious spaces) into editable paragraphs, automatically word-wrapping edits to column width and optionally shifting content below (`push_below`) when paragraphs expand.
- **Scanned-Page OCR Guard:** Automatically filters invisible (`3 Tr`), clipped, or image-occluded OCR text out of Edit Text mode with a concise notice and a **Select text to copy** shortcut to switch straight to Select mode, while keeping text selection, copy, and search intact.
- **No-Color Transparent Fill & Stroke:** Toggle **No Color** independently for Fill and Stroke—including borderless transparent text frames preserved across save and reload.
- **2D-Aligned Shape Text:** Write multi-line Unicode text directly inside shapes with **9-point 2D alignment** (`Left / Center / Right` × `Top / Middle / Bottom`), persisted inside standard PDF Marked Content (`/RustPDFShape` & `/RustPDFShapeText`). Automatically re-wraps on drag/resize, follows z-order changes, cleans up on shape deletion, and opens via **double-click** on the canvas or live in the Properties Inspector.
- **Universal Image Formats & Undo History:** Insert and embed virtually any image format — **PNG, JPEG/JFIF, WebP, AVIF** (pure-Rust `av1oxide`), **BMP, GIF, TIFF, ICO, TGA, PNM, QOI**, plus **HEIC/HEIF** via Windows WIC fallback — drag/resize with 4 corner handles, reorder z-index (*Bring Front / Send Back*), and step through a **20-step / 150 MB** Undo/Redo history.

### 3. Markup, Stamps & CAD Drawing Measurement
- **Native PDF Annotations (`FPDFAnnot_*`):** Highlight, Underline, Sticky Note, Callout Arrow, Freehand Ink, dedicated **Electronic Signature Pad**, and **Image Stamp** (all image formats including AVIF/WebP) with automatic white-background removal (configurable threshold).
- **Direct Manipulation & Flatten:** Click any annotation on the canvas to select, drag to reposition, resize via 4 corner handles, recolor, edit note text, press `Delete` to remove, or **Flatten** annotations permanently into the page content stream (current page or entire document).
- **CAD Drawing Measurement:** Measure **Distance**, **Perimeter**, and **Area** directly on engineering drawings with standard architectural scales (`1:1` through `1:1000`), visual **2-point scale calibration**, high-contrast HUD badges, 4-way Area/Perimeter completion (`Enter`, click first vertex, double-click, or inline `✓ Finish (Enter)` button; `Backspace` undo vertex; `Esc` cancel), one-click value copy, and **Burn to PDF** permanence.

### 4. Page Organization, Imposition, Compression & Conversion
- **Organize Studio:** Visual multi-page thumbnail workspace featuring a Ribbon-style **icon toolbar with hover tooltips**, standard **single-click / `Ctrl+Click` / `Shift+Click`** selection, smooth **drag-and-drop reordering** with floating ghost shadow & vertical insertion beam, **Before / After popover** for blank A4/A3 insertion (single-selection only), real thumbnails for inserted external PDFs & images (including AVIF/WebP), in-studio **Auto-Rotate**, batch rotate (`±90°`) & delete, and **Extract Selected** opening directly in a new unsaved tab.
- **Quick Add Page, Delete Page & Delete Blank Pages:** Insert a blank page directly after or before the current page (matching its visible paper size and orientation), delete the current page in one click, or scan the document for blank and nearly blank pages (ignoring dust, punch holes, and scanner edge shadows while preserving pages with text, faint ink/stamps, annotations, forms, or signatures) and review them in a two-column preview before removing them one by one or in a single undoable step — all performed in place while preserving bookmarks, forms, metadata, and password protection.
- **Crop, Split Grid & Paper Resize:** Interactive visual `CropBox` cropping (current page or all pages), lossless vector **Split Grid** (`A3 → 2×A4`, vertical split, `2×2`), **Resize Paper** (`A4`, `A3`, `US Letter` with Fit / Fill / Stretch), and **Smart Auto-Rotate** based on text orientation.
- **Merge Files:** Put PDFs, images (all formats including AVIF/WebP) and open tabs together into a new unsaved tab. Files added at once follow their names, with `2` before `10`; rearrange them by dragging, with the arrow buttons, or with `Alt+↑/↓`. Each row shows the first page and page count, protected files ask for their password in place, and open tabs bring their unsaved changes. Pages stay lossless, or can be flattened to 200 DPI images that keep signature visuals.
- **Split & Extract:** Split a document every *N* pages, or extract a page range into a new tab.
- **Combine Pages Across Open Tabs:** Open a two-column workspace from **Merge & Split → Combine Pages**, right-clicking any PDF tab, or **File → Create** to pick, repeat, rotate, and drag pages from multiple open PDF tabs into a new unsaved tab (`Combined yyyy-mm-dd.pdf`) without touching the source tabs — carrying unsaved edits, annotations, filled form fields, signature visuals, and encryption from the first protected source while avoiding resource duplication across interleaved pages.
- **Photos to Scan:** Turn phone photos of paper documents into clean, scan-like PDFs (opened directly as an unsaved tab) with automatic four-corner detection, interactive corner/edge adjustment and magnifier loupe, shadow and uneven-lighting removal, crisp scan cleanup (preserving coloured stamps and signatures) or keep-photo mode, and full EXIF/GPS privacy stripping — openable from **Home → Photos to Scan**, **File → Create**, or by dragging images onto the window.
- **Imposition Live Previews & Rich Page Numbers:**
  - **N-Up (`2 / 4 / 6 / 9`) & Saddle-Stitch Booklet:** Full-height 2-column live sheet previews (preloading front & back page thumbnails), visual layout preset cards, paper size (`A4 / A3 / Letter`), margin/gap, gutter slider, center fold line, and LTR/RTL binding controls — generating directly into a new unsaved tab.
  - **Automatic Page Numbers:** **14 popular numbering presets with live examples** (`1`, `1/N`, `Page 1 of N`, `- 1 -`, `— 1 —`, `[1]`, `01 / N`, Roman `i`/`I`, Alphabetical `A`) + custom token builder (`{n}`, `{total}`, `{n:02}`, `{n:03}`, `{roman}`, `{ROMAN}`, `{alpha}`, `{ALPHA}`), **all 6 positions** (`Top/Bottom × Left/Center/Right`) with an interactive 6-zone miniature page preview, font size, margin & color swatches, plus angled **Diagonal Watermarks**.
- **Strict `< X` Target-Size PDF Compression:** 4-stage pure-Rust pipeline combining two-pass SHA-256 stream deduplication, metadata/thumbnail/`PieceInfo` junk removal, `zopfli` non-image stream squeezing, `mozjpeg-rs` Baseline/Trellis/Grayscale JPEG optimization, `fax` CCITT Group 4 1-bit bi-level scan encoding with Otsu thresholding, and `rayon`-parallel Hybrid Binary + Log-Secant search with CTM-aware display DPI and PDFium readability checks. Minimal UI offers fixed `< 500 KB`, `< 1 MB`, `< 2 MB`, `< 5 MB`, `< 10 MB` options (calibrated ~5.5% below the target for both `1024` binary and `1000` decimal portal limits) plus an on-demand **Custom** input bar (Export Image PNG/JPEG DPI settings remain unchanged).
- **Export & 4-Variant Save As:** Export pages to crisp **PNG**, lightweight **JPEG**, or **UTF-8 TXT**; save documents via File Backstage as **Standard PDF**, **Flattened PDF**, **Compressed PDF**, or **Password-Encrypted PDF**.

### 5. Native Vector Printing, Security, PKI Signing, OCR & Windows Integration
- **2-Column Live Print Preview & Real Duplex Printing:** Configure custom page ranges (`1, 3-5, 8`), odd/even subsets, reverse order, grayscale, paper scaling / 1-2-4 N-Up, orientation, annotation inclusion, and hardware **1-Sided / 2-Sided Duplex** (*Flip on Long Edge* / *Flip on Short Edge*) via Win32 `DEVMODEW` + GDI vector rendering.
- **AES-128 Encryption & Metadata:** View and edit PDF metadata (*Title*, *Author*, *Subject*, *Keywords*) and apply or remove **AES-128** open-file password protection.
- **Universal Digital Signatures, Multi-Signature Revision Audit, CA Trust & Restore Signed Version:** Renders and prints all `/Subtype /Widget` (`/FT /Sig`) visual signature stamps and AcroForm fields via PDFium `FPDF_FFLDraw`; signs with ISO 32000 `/SubFilter /adbe.pkcs7.detached` (**Windows Certificate Store / USB Tokens**, **`.pfx` / `.p12`**, or **Self-Signed X.509**); verifies **5 signature standards** (`adbe.pkcs7.detached`, `ETSI.CAdES.detached`, `adbe.pkcs7.sha1`, `ETSI.RFC3161` timestamps, and `adbe.x509.rsa_sha1`) with **Windows Trusted Root CA** chain evaluation and ISO 32000-1 / `/DocMDP` incremental diff checks (recognizing clean multi-signature workflows without false alteration warnings while catching actual page edits between revisions), interactive top Signature Banner, Signatures sidebar tab, clickable on-page hotspots, automatic `FPDF_INCREMENTAL` saving on signed PDFs, and 1-click **Restore Signed Version** for incremental updates.
- **True Permanent Redaction:** Draw redaction regions (Blackout or Whiteout) that permanently strip overlapping text/vector objects and scrub raw pixels inside intersecting images.
- **Bundled Offline Vietnamese & English OCR:** Powered out-of-the-box by bundled **Tesseract 5.5** (`vie.traineddata` + `eng.traineddata`, loaded via C API with zero external installs) plus automatic fallback to Windows `Windows.Media.Ocr` — select and copy text straight from images in memory without altering the PDF, embed an invisible searchable PDF text layer (`Searchable PDF`), or run automatically during smart search. Text on highlighter or coloured cells and pages with only a few words, such as covers, are read too.
- **Windows Default PDF App & Explorer Shell Preview:** The `perMachine` NSIS installer (`src-tauri/nsis/hooks.nsh`) installs to `C:\Program Files\RustPDF` and automatically registers `RustPDF.Document`, Windows 10/11 `RegisteredApplications` + `Capabilities`, custom `.pdf` document icons, and the pure-Rust Explorer COM DLL (`rustpdf_shell_preview.dll`) system-wide in `HKLM` (opening Windows Default Apps directly to RustPDF when Windows 10/11 `UserChoice` is locked to another app), backed by 1-click in-app management in **File → Explorer Preview** and the Start screen.

### 6. Native Markdown Reader, Editor & PDF Export
- **Multi-Tab `.md` / `.markdown` Workspace:** Open, read, and edit Markdown documents alongside PDFs across **Reader**, **Source** (CodeMirror 6), and **Split** modes featuring bidirectional synchronized scrolling, outline navigation, external disk-change watching, and image lightbox zoom.
- **Rich Technical Rendering & Custom PDF Export:** Renders GFM Markdown (`markdown-it` + DOMPurify), syntax-highlighted code (`highlight.js`), **KaTeX** formulas, and **Mermaid** diagrams; exports cleanly formatted documents directly to native PDF with configurable margins, paper sizes, headers/footers, and table of contents.
- **Distinct Blue `.md` Explorer Icon:** Includes a dedicated blue Markdown file icon (`rustpdf-md.ico`) and `RustPDF.Markdown` association so `.md` files remain visually distinct from PDFs in Windows Explorer.

---

## Architecture

```mermaid
flowchart LR
    UI["React 18 + TypeScript UI\n(Desktop Ribbon, Backstage, 60fps Canvas, Markdown)"]
    IPC["Tauri v2 Shell\n(Async spawn_blocking + Binary IPC)"]
    CORE["crates/pdf-core\n(Pure-Rust Engine & DocumentManager)"]
    PDFIUM["Google PDFium\n(pdfium.dll via libloading FFI)"]
    TESS["Tesseract 5.5 + av1oxide\n(Bundled vie/eng OCR · Pure-Rust AVIF)"]
    COMP["mozjpeg-rs · fax G4 · zopfli · rayon\n(Strict < X Target Compression)"]
    LOPDF["lopdf\n(Compression · AES-128 · PKCS#7)"]
    WIN["Windows Native APIs\n(Win32 GDI/Winspool · Crypt32 · WinRT OCR/WIC · DWM)"]
    SHELL["crates/shell-preview\n(Explorer IThumbnailProvider & IPreviewHandler COM DLL)"]

    UI <-->|"Commands & Raw PNG/JPEG"| IPC
    IPC --> CORE
    CORE --> PDFIUM
    CORE --> TESS
    CORE --> COMP
    CORE --> LOPDF
    CORE --> WIN
    SHELL --> PDFIUM
    SHELL --> WIN
```

### Project Structure

```text
rustpdf/
├── crates/
│   ├── pdf-core/            # Pure-Rust PDF engine (FFI, coords, render, image_decode, search,
│   │                        # text_edit, objects, reflow, annotations, organize, blank_pages,
│   │                        # document_ops, printing, security, compress, signing, redact, ocr)
│   └── shell-preview/       # Pure-Rust Windows Explorer COM DLL (IThumbnailProvider + IPreviewHandler)
├── src-tauri/               # Tauri v2 shell, async IPC, markdown.rs, md_export.rs, window_ipc, DWM, NSIS
├── src/                     # React 18 + TypeScript + Vite frontend
│   ├── api/                 # pdfApi.ts, mdApi.ts & renderCache.ts (cross-tab LRU Blob cache)
│   ├── components/          # Ribbon (RibbonGroup, RibbonIcon), FileBackstage, PageCanvas, LeftSidebar, RightInspector,
│   │                        # OrganizeStudio, CombinePagesStudio, pageGridShared, BlankPagesModal,
│   │                        # MergeFilesStudio, ScanCleanModal, PhotoScanModal, PrintModal,
│   │                        # SignSecurityModal, CompressPanel, ToolModals
│   ├── markdown/            # MarkdownWorkspace, MarkdownEditor, MarkdownExportModal, mdParser, mdPrintTemplate
│   ├── i18n/vi.ts           # Complete bilingual (VI / EN) string dictionary
│   └── styles/app.css       # Light/Dark themes & 60fps CSS-variable layout
├── scripts/                 # fetch-pdfium.ps1, fetch-ocr.ps1, build-release.ps1, e2e-full.mjs, e2e-parallel.mjs, edge-profile.mjs
├── resources/               # Bundled PDFium & Tesseract 5.5 binaries + tessdata, Shell DLL, .pdf/.md icons
├── docs/
│   ├── ARCHITECTURE.md      # Deep-dive engineering architecture document
│   └── screenshots/         # Retina UI screenshots
├── CONTRIBUTING.md          # Developer setup, i18n rules, testing & PR workflow
├── THIRD_PARTY_NOTICES.md   # Open-source component attributions
└── LICENSE                  # MIT License
```

For a deep dive into `PDFIUM_LOCK` concurrency, `/Rotate` & `CropBox` transforms, viewport tiling, Marked-Content shape text, `DEVMODEW` duplex printing, and COM Shell Extension internals, read **[`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md)**.

---

## Building from Source

### Prerequisites (Windows 10/11 x64)
- **Rust** (`stable-x86_64-pc-windows-msvc`) via [rustup.rs](https://rustup.rs)
- **Node.js 20+** and **pnpm 9+**
- **Visual Studio 2022 C++ Build Tools** (*Desktop development with C++* workload)

### Quick Start

```powershell
# 1. Fetch Google PDFium & bundled Tesseract 5.5 Vietnamese/English OCR runtimes
pwsh -NoProfile -ExecutionPolicy Bypass -File scripts/fetch-pdfium.ps1
pwsh -NoProfile -ExecutionPolicy Bypass -File scripts/fetch-ocr.ps1

# 2. Install frontend packages
pnpm install

# 3. Launch in development mode (Vite HMR + Tauri desktop window)
pnpm tauri dev
```

### Production Release Build (One Command)

Builds `rustpdf_shell_preview.dll`, fetches PDFium + Tesseract OCR if missing, bundles the frontend, compiles `rustpdf.exe`, and packages the standalone NSIS installer (`target/release/bundle/nsis/RustPDF_1.0.4_x64-setup.exe`):

```powershell
pwsh -NoProfile -ExecutionPolicy Bypass -File scripts/build-release.ps1
```

### Testing

```powershell
# Frontend type-check & production bundle
pnpm exec tsc --noEmit && pnpm run build

# Rust workspace tests across all 3 crates
# Note: run from VS 2022 x64 Native Tools prompt or load vcvars64.bat first
cargo test --workspace -- --nocapture

# Full headless Microsoft Edge CDP end-to-end suite (40 suites, 0 uncaught JS errors)
pnpm run test:e2e
# The same suites side by side in several browsers (about a minute)
pnpm run test:e2e:parallel
```

---

## Keyboard Shortcuts

| Shortcut | Action |
| :--- | :--- |
| `Ctrl + S` | Save active document |
| `Ctrl + W` | Close active tab (prompts if unsaved) |
| `Ctrl + F` | Go to the search box |
| `Ctrl + P` (`Enter` in dialog) | Open Print dialog with live preview (press `Enter` to print) |
| `Ctrl + R` / `Ctrl + U` | Toggle page-edge Rulers / Viewport Grid |
| `Ctrl + Z` / `Ctrl + Y` | Undo / Redo (up to 20 steps) |
| `Ctrl + C` | Copy selected text to clipboard |
| `Ctrl + Scroll Wheel` | Smooth zoom in / out |
| `F11` | Toggle Fullscreen Presentation Mode (`Arrows`/`Space`/`Enter` to navigate slides, `Esc` to exit) |
| `H` or hold `Space` | Switch to / temporarily engage **Hand** pan mode |
| `V` | Switch back to **Select** mode |
| `Esc` | Dismiss menu/modal, clear selection, or exit active tool |
| `Page Up` / `Page Down` | Jump to previous / next page |
| `Arrow Keys` (`Shift + Arrow`) | Nudge selected object (fine step with `Shift`) |
| `Delete` | Remove selected object or annotation |
| `Enter` / `Backspace` | Finish CAD Area/Perimeter polygon / undo last vertex while drawing |
| `Ctrl + Click` / `Shift + Click` | Multi-select / range-select pages in Organize Studio |
| `Double-Click` | Edit text block (Edit Text / Edit Paragraphs) or shape caption (Edit Objects) inline |
| `Ctrl + Enter` | Apply text inside inline text / shape-text editors |

---

## Roadmap

- **AcroForms Support:** Interactive form field filling, checkboxes, dropdowns, and form creation.
- **Visual PDF Compare:** Side-by-side and overlay diffing of two PDF revisions with change highlights.
- **CAD Revision Cloud:** Dedicated vector revision cloud markup tool for architectural & construction review.

---

## Contributing

Contributions, bug reports, and feature ideas are warmly welcome! Please review **[`CONTRIBUTING.md`](CONTRIBUTING.md)** for setup steps, testing instructions, and our strict bilingual i18n policy (`src/i18n/vi.ts`).

---

## License & Third-Party Notices

- **RustPDF** is licensed under the **[MIT License](LICENSE)** (`Copyright (c) 2026 RustPDF Contributors`).
- Attributions for Google PDFium, Tesseract OCR / Leptonica, `av1oxide`, `mozjpeg-rs`, `fax`, `zopfli`, `rayon`, Tauri v2, `lopdf`, `windows-rs`, `libloading`, `image`, React, Vite, TypeScript, CodeMirror 6, `markdown-it`, DOMPurify, KaTeX, Mermaid, `highlight.js`, and Lucide Icons are documented in **[`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md)**.
