# Changelog

All notable changes to **RustPDF** are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

---

## [Unreleased]

### Fixed
- **Scan Clean edge preservation (`crates/pdf-core/src/scan_clean.rs`):** Despeckle now strips only solid dark scanner borders near page edges instead of deleting entire connected drawing frames, table rules, and attached text that touch the page margin.
- **Scan Clean tone preservation & photo-page detection (`crates/pdf-core/src/scan_clean.rs`, `ScanCleanModal.tsx`):** Background illumination is now estimated from real paper and harmonically interpolated across large grey/colour fills and embedded images so colours no longer wash out while gradual shadows still whiten; full-page photos and coloured covers are marked `photo_like` and skipped when cleaning all scanned pages.
- **Scan Clean overlay alignment & skew confidence (`crates/pdf-core/src/scan_clean.rs`, `ScanCleanModal.tsx`):** Pages with overlaid hidden OCR text, annotations, form fields, or vector drawings are still cleaned without straightening or dewarping (reported via `straighten_skipped` and shown in the dialog), and `skew_angle` now rotates only when the detected angle beats 0° decisively.
- **Redaction and OCR search on scan-cleaned pages (`crates/pdf-core/src/redact.rs`, `crates/pdf-core/src/search.rs`, `crates/pdf-core/src/scan_clean.rs`):** Permanent redaction now scrubs the underlying `Fg` and `Bg` pixel streams inside RustPDF Scan Clean Form XObjects (including legacy 1.0.0/1.0.1 forms, `/Rotate` pages, and rotated CTM placements) while still rejecting unrelated nested forms with `REDACT_NESTED`; `page_needs_ocr` now inspects nested Form XObjects so OCR search works on cleaned pages.
- **Rotated text & non-BMP Unicode extraction (`crates/pdf-core/src/render.rs`, `crates/pdf-core/src/text_flow.rs`, `src/utils/pdfTextCopy.ts`):** Reconstructs 90° and 270° rotated text blocks on unrotated pages as continuous lines for both text export and clipboard copy, and pairs UTF-16 surrogates (such as math symbols `𝑥 + 𝑦` and emoji) into single code points with union bounding boxes.
- **Skewed OCR text layer alignment (`crates/pdf-core/src/ocr.rs`):** Fits a robust Theil-Sen sloped baseline per OCR line and rotates each embedded word along the fitted slope while keeping flat lines strictly level and continuous.
- **Password & permission-locked PDF preservation (`crates/pdf-core/src/security.rs`, `lib.rs`, `pdfium_ffi.rs`, `signing.rs`):** Properly decrypts protected PDFs (AES-128, AES-256, and owner-locked permission-only files) for lopdf/PDFium editing and re-applies the exact original encryption state, `/ID`, owner password, user password, cipher, and permissions across scan clean, metadata editing, space audit, compression, save variants, flattening, redaction, page rotation, OCR embedding, and digital signing instead of breaking on encrypted bytes or silently stripping protection.
- **Scan Clean extreme aspect-ratio guard (`crates/pdf-core/src/scan_clean.rs`):** `dewarp_field` now returns a flat field instead of panicking on ultra-wide or ultra-tall strips (e.g. 30:1 or 1:30 aspect ratios).
- **Notification audit & dead i18n cleanup (`src/components/ToolModals.tsx`, `src/i18n/vi.ts`, `src/styles/app.css`, `scripts/e2e-full.mjs`):** Wired `errMeta` on document metadata save failures, aligned English `errRedactNested` with the concise single-line Vietnamese wording, balanced Scan Clean inline notices to avoid orphan last words, removed 25 unused i18n keys, added E2E Suite 35 verifying 212 notification and error states across 1360×860 and 960×620 in Vietnamese and English, and stabilized all `Page.reload`/`Page.navigate` transitions in Suites 32–34 using a pre-reload window token so reloads never race against the previous DOM.
- **Hardened permanent redaction (`crates/pdf-core/src/redact.rs`, `compress.rs`, `pdfium_ffi.rs`, `lib.rs`, `src/App.tsx`):** Scrubs RustPDF Scan Clean Form XObjects without ever decoding or rewriting page `/Contents` (matching child raw streams via `FPDFImageObj_GetImageDataRaw`, isolating Form/`Fg`/`Bg`/Form `/Resources`, merging multi-draw regions onto the page copy, and validating exact Form stream operators), fixes ISO 32000-1 `/Resources` inheritance without parent mixing, removes overlapping `/Annots`, linked `/Popup`s, and `/AcroForm` widgets while clearing shared field values across same-named sibling widgets on other pages, strips redacted pages' `/Thumb`, dead `/OBJR` links, `/StructTreeRoot` `/ActualText`/`/Alt`/`/E`, and unreferenced `/XObject`/`/Pattern`/`/Shading` streams (pruning all PDFium orphans), replaces top-level scrubbed images with isolated new `FPDF_PAGEOBJECT`s (preventing cross-page/multi-draw corruption and explicit `/Mask` leaks), uses exact convex-polygon SAT intersection for rotated/skewed pixels, handles invisible/singular/zero-bounds objects without false rejections, guards against negative/overflowing image dimensions, and updates UI state on partial multi-page redaction failures.
- **Password, permission & undo integrity (`crates/pdf-core/src/security.rs`, `lib.rs`, `pdfium_ffi.rs`, `signing.rs`):** Routes in-place edits directly through PDFium with post-save protection verification; detects encryption via `FPDF_GetSecurityHandlerRevision` on open (cached in session); decrypts lopdf-only workflows via PDFium `FPDF_REMOVE_SECURITY` while reading raw `/Encrypt` and `/ID` without decrypting (preventing `endobj` stream truncation and V5 16-byte indirect `/ID` wiping, handling linearized PDFs and `/IDTree`, normalizing omitted `/StmF`/`/StrF` to `/Identity`, rejecting unsupported `/EFF` schemes); enforces PDF ≥ 1.6 for V4/AES-128, rejects NUL bytes in passwords, and verifies newly encrypted `save_doc_variant` outputs with PDFium before writing. Preserves original encryption and permissions across split, extract, N-up, and booklet outputs and detached tabs; tracks per-step passwords in undo/redo with atomic rollback on error; and uses PDF 2.0 AES-256 for non-ASCII (e.g. Vietnamese) passwords.
- **Incremental updates, multi-signing & verification hardening (`crates/pdf-core/src/signing.rs`, `security.rs`, `pdfium_ffi.rs`, `lib.rs`):** Editing, annotating, updating metadata, and adding subsequent digital signatures on already-signed PDFs (including `DocTimeStamp`-only and hex-escaped `/#53ig` / `/Byte#52ange` documents, both unprotected and password/permission-protected) now append strict incremental updates keeping every prior signed revision byte-identical, valid, and recoverable; signature verification validates decoded `ByteRange` gap bytes against `/Contents`, decrypts protected revisions via `load_lopdf_decrypted` (failing closed to `content_modified` on unreadable updates), and detects Shadow Attacks (visible non-sig form widgets, oversized signature widgets >50% page area, `/OCProperties`, `/NeedAppearances`, page boxes/`/UserUnit`/`/Group`, and newly added referenced `/Resources`); signing locates `/ByteRange` and `/Contents` strictly inside the newly serialized signature dictionary, preserves indirect `/AcroForm /Fields` on first-time signing, and renders signature stamp images and text upright on `/Rotate 90/180/270` pages for both initial and incremental signatures.
- **Atomic crash-safe saving, lock hygiene & temp-file cleanup (`crates/pdf-core/src/atomic_io.rs`, `lib.rs`, `document_ops.rs`, `src-tauri/src/commands.rs`, `handoff.rs`, `lib.rs`):** All PDF writes and image/text/HTML exports follow symlinks to real targets (stripping Windows NT `\??\` prefixes before checking absoluteness, normalizing relative `..` segments, and resolving long paths via `GetFullPathNameW` before applying `\\?\`), write to a synced sibling temporary file, retry both existing-file replacements and new-file renames on transient Windows sharing locks (with safe synced direct-write fallback when new-file rename exhausts retries), never fall back to truncating direct writes on quota/disk-full/temp-collision errors, and never delete the sole surviving copy on `ReplaceFileW` errors like 1176; per-document save locks serialize concurrent `save_doc` / `save_doc_variant` calls with last-call path precedence and revision-checked `dirty` clearing (returning `Ok` if disk write finishes after tab close); `verify_pdf_signatures` snapshots `(revision, bytes, password)` atomically and `close_doc` prevents in-flight reads from re-inserting closed docs into the global cache; `handoff::write_resume` rejects symlink/junction directories; and detached/transfer password-bearing temp files are deleted on every error branch as well as swept when older than 24 hours on startup.
- **Lượt 5 redaction, signing, performance & encryption refinements (`crates/pdf-core/src/redact.rs`, `signing.rs`, `security.rs`, `lib.rs`, `pdfium_ffi.rs`):** Incremental digital signing now locates signature placeholders reliably on `/Type /XRef` streams, hybrid xrefs, encrypted, and compressed PDFs; `has_signatures` is cached per session so everyday edits on large `/ObjStm` PDFs skip `lopdf` reparsing inside `PDFIUM_LOCK`; signature verification walks `/Parent` for `/V`, ignores `/NeedAppearances` toggles, reports `unsigned_updates` when `lopdf` cannot compare revisions, permits filling existing form fields (unless `DocMDP P=1`) and non-overlapping margin widgets, and trims trailing `0x00` padding when matching `ByteRange` `/Contents`; redaction preserves sibling named fields in hierarchical AcroForms, scans Type 3 `/CharProcs`, `gs` `/ExtGState /SMask /G`, and surviving `/AP` streams (retaining resources on uncertain parse unless a redacted-only image stream lingers), preserves image clip paths, opacity, and blend modes while isolating cross-page shared images, handles unbounded shadings (`visible_box ∩ clip`), per-char text bounds, indirect `/StructElem /K` arrays, inline `/AcroForm` + `/XFA` stripping, and PDFium full-save retry on `lopdf` parse failure; encrypted PDFs now handle UTF-8 BOM/`%PDF-` offsets, direct inline owner-only `/Encrypt`, `/EFF == /StmF`, indirect `/CF`/`/O`/`/U`, `/CFM /None`, XRefStream preservation on indirect `/ID`, and owner-vs-user `/Encrypt /P` verification across V4 AES-128 and V5 AES-256.

---

## [1.0.1] - 2026-12-22

### Added
- **System Update Service (`src-tauri/src/update_state.rs`, `src-tauri/src/update_service.rs`, `src-tauri/nsis/setup-update.ps1`):** Added the machine-wide `rustpdf.exe update-service` mode, `--version` CLI flag, trusted `%ProgramData%\RustPDF` state and marker handling, and Windows scheduled tasks (`RustPDF Update` running as SYSTEM and `RustPDF Update Reminder`) with hardened ownership, ACL, and junction/reparse-point protections.
- **Service-Backed In-App Updates (`src-tauri/src/updater.rs`, `src-tauri/src/commands.rs`, `src/components/UpdateUi.tsx`):** Added dual-mode updates (`mode: "service" | "self"`), `set_auto_update` / `set_update_reminders` controls in **File → Updates**, silent status-bar installation progress without closing the app, offline error handling that keeps already-downloaded installers usable, and legacy `%LOCALAPPDATA%\RustPDF\updates` cleanup when using the system task.
- **Seamless In-Place Window Handoff (`src-tauri/src/handoff.rs`, `src-tauri/src/single_instance.rs`, `src/utils/busy.ts`, `src/components/useHandoff.ts`, `src/App.tsx`):** Added `--resume` handoff so each open window automatically switches to the newly installed version once all tabs are saved with paths, no dialog or tracked long-running command is active, and 2 seconds of idle time have passed—preserving window placement, tab order, active tab, page, zoom, and PDF passwords, reclaiming the primary single-instance mutex/pipe, revealing on the active tab first, and keeping the old window intact on any startup failure or timeout.
- **Standalone & In-App Update Reminder Window (`src-tauri/src/update_prompt.rs`, `update.html`, `src/update-prompt.tsx`, `vite.config.ts`):** Added the 440 × 190 frameless always-on-top reminder window (`rustpdf.exe update-prompt` when closed, or opened by the primary window when open) with 24-hour **Remind later** snoozing (`update_remind.json`), `SHQueryUserNotificationState` fullscreen/lock deferral, live install progress, bilingual EN/VI and Light/Dark theme sync, and **Open RustPDF** completion action.

### Changed
- **Notification Copy, Error Formatting & Dialog Alignment (`src/i18n/vi.ts`, `src/styles/app.css`, `src/App.tsx`, `src/components/UpdateUi.tsx`, `src/update-prompt.tsx`, `update.html`, `src/components/ScanCleanModal.tsx`, `src/markdown/MarkdownWorkspace.tsx`):** Standardized Vietnamese/English notification copy to concise, neutral phrasing aligned with shared app conventions, replaced raw technical backend errors with user-facing messages plus Windows OS error hints (logging raw details to `console.error`), trimmed file-path toasts to basenames, and centered toasts, confirmation dialogs, and the 440 × 190 update reminder window with balanced line wrapping.
- **Delayed Unified Tooltips (`src/utils/tooltip.ts`, `src/styles/app.css`, `src/App.tsx`):** Tooltips now appear only after the pointer rests on a control for 0.7 s (including disabled buttons), hide immediately on click, scroll, keypress, drag, or blur, stay within window bounds, and preserve live `title` updates.
- **In-Place NSIS File Replacement (`src-tauri/nsis/hooks.nsh`):** The installer now renames existing binaries and DLLs (`pdfium.dll`, `rustpdf_shell_preview.dll`, `tesseract55.dll`, `leptonica-1.87.0.dll`, and `rustpdf.exe` when `RUSTPDF_KEEP_RUNNING=1`) to `.old1`–`.old99` instead of deleting them, allowing silent updates while RustPDF keeps running and enabling rollback if an update fails mid-way.

### Fixed
- **Cancelling an installation started by hand (`src-tauri/nsis/hooks.nsh`):** Answering **Cancel** while RustPDF was running could leave its DLLs renamed, so the app no longer opened. The question now comes before any file is touched.
- **Tooltip returning after a click (`src/utils/tooltip.ts`):** When a click redraws the button under the pointer, its tooltip no longer pops up again until the pointer leaves and comes back.

---

## [1.0.0] - 2026-12-22

### Added
- **Automatic Updates (`src-tauri/src/updater.rs`, `src/components/UpdateUi.tsx`):** RustPDF checks `https://rustpdf.twan.io.vn/` shortly after launch and every six hours, downloads a newer installer in the background, verifies its size and SHA-256, and then shows **Version x.y.z available · Update** in the status bar. Nothing is installed until you confirm. The new **File → Updates** page shows the installed version, checks on demand, and turns automatic checks off. Only version information and the installer are downloaded; no user data is sent.
- **Website:** Installers are now published at [rustpdf.twan.io.vn](https://rustpdf.twan.io.vn/) as well as on GitHub Releases (same file, same SHA-256).

### Fixed
- **Crash (`0xC0000005`) after printing followed by Windows OCR (`crates/pdf-core/src/lib.rs`):** A printer driver shutting COM down could leave the cached Windows OCR objects dangling. COM now stays loaded for the life of the process.
- **Freeze when pressing `Ctrl+Z` / `Ctrl+Y` quickly while pages were rendering (`pdfium_ffi.rs`):** Undo and rendering waited for each other's lock.
- **Redaction no longer reports success for content it cannot remove (`redact.rs`):** When the marked area contains content inside a grouped (Form XObject) object, such as a page restored by Scan Clean or an N-Up sheet, redaction now stops and explains why instead of only drawing a box over it.
- **Dragging, resizing or rotating an object and releasing quickly (`PageCanvas.tsx`):** The drop could be ignored or use an earlier pointer position.
- **Scan Clean (`scan_clean.rs`, `ScanCleanModal.tsx`):** Leaves images used by other pages untouched, skips and reports pages whose image format cannot be read instead of discarding the whole run, honours **Cancel** on the last page, warns before cleaning a digitally signed file, and never mixes previews of two documents.

### Changed
- **Installer updates in place while Explorer shows PDF previews (`src-tauri/nsis/hooks.nsh`):** Loaded preview DLLs are moved aside and removed at the next restart.
- **Reproducible builds:** PDFium is pinned to build 8193 and verified by SHA-256 (`scripts/fetch-pdfium.ps1`).

---

## [0.2.3] - 2026-12-21

### Added
- **Print-Like Scan Clean Restoration (`crates/pdf-core/src/scan_clean.rs`, `src/components/ScanCleanModal.tsx`):** Detects full-page raster scans and restores them in-place as a crisp 600 dpi 1-bit CCITT G4 `/ImageMask` text layer combined with an optional 300 dpi JPEG background preserving red stamps, signatures, and greyscale elements—with auto-orientation, deskew, per-region dewarp, live before/after preview, cancellation, and Form XObject replacement that leaves existing invisible OCR layers intact.
- **Triple-Click Paragraph Selection & `Ctrl+A` Page Text Selection (`src/utils/pdfTextCopy.ts`, `PageCanvas.tsx`):** Triple-click selects an entire continuous paragraph in View mode; `Ctrl+A` selects all text on the current page ready for `Ctrl+C`.

### Fixed
- **Continuous, Paragraph-Aware PDF Text Copy & Extraction (`src/utils/pdfTextCopy.ts`, `crates/pdf-core/src/text_flow.rs`, `render.rs`, `pdfium_ffi.rs`, `PageCanvas.tsx`):** Eliminated fragmented line breaks when copying PDF text to Word, chat apps, or editors. Reconstructs visual lines geometrically across page aspect ratios (ignoring synthetic PDFium `\r\n`, handling baseline jitter, superscripts/subscripts, mid-word font splits, ligatures, and Windows Arial/Times CID `U+00AD`/`U+037E` CMap quirks), joins soft-wrapped prose lines and hyphenated words seamlessly, and preserves genuine paragraph, list, heading, key-value, multi-column, and table breaks. Also adds `FPDFText_GetCharBox` fallback, fixes `[0,0,0,0]` rect snapping during drag selection, and upgrades Export to Text (`extract_page_text`).
- **Aligned OCR Searchable Layer & Flowing OCR Copy (`crates/pdf-core/src/ocr.rs`):** Groups OCR word boxes by visual line so embedded invisible text layers share consistent baselines and font sizes (preventing word-by-word line breaks in both RustPDF and external PDF readers) and returns continuous paragraphs in the OCR results dialog.

---

## [0.2.2] - 2026-12-18

### Added
- **Interactive Rulers, Viewport Grid & Draggable Guides (`src/utils/rulerMath.ts`, `PageCanvas.tsx`, `Ribbon.tsx`, `RightInspector.tsx`):** Page-edge rulers (`Ctrl+R`) with `mm`/`cm`/`in`/`pt` units, toggleable viewport grid (`Ctrl+U`), draggable horizontal/vertical guides pulled from rulers, and live Snap-to-Grid / Snap-to-Guides + page-edge magnetic snap while moving or resizing objects.
- **Extended Vector Shapes, Transforms & Multi-Select Batch Operations (`crates/pdf-core/src/objects.rs`, `src/utils/editorGeometry.ts`, `PageCanvas.tsx`, `RightInspector.tsx`):** Added rounded rectangles, ellipses, lines, and arrows; clockwise rotation handle + horizontal/vertical flip; extended stroke/fill styling (opacity, dash patterns, line cap/join); multi-stream Z-order stepping (`coalesce_page_contents_for_zorder`); and multi-object marquee/Shift-click selection with group move, resize, rotate, align/distribute, duplicate, and delete.
- **Off-Page Object Drag/Resize & Magnetic Edge Snap:** Objects, images, and shapes can be dragged or resized beyond the PDF page bounds while magnetically snapping to page edges and peer object alignments.
- **Masked WYSIWYG Inline Text & Paragraph Editing (`src/components/InlineTextOverlay.tsx`, `src/utils/richTextRuns.ts`, `crates/pdf-core/src/reflow.rs`):** On-page inline text editor with 8-direction wrap-box resize handles, 4-edge outer border drag-to-move, live size readout, baseline-preserving drag commit (`first_baseline_norm`), single-line wrap reflow routing, and atomic `split_paragraph_text`.
- **Strict `< X` Target-Size PDF Compression Engine (`crates/pdf-core/src/compress.rs`, `CompressPanel.tsx`):** 4-stage pure-Rust compression pipeline keeping compressed output valid, text-selectable, and verified readable by PDFium before acceptance:
  - **Lossless Stage:** Two-pass SHA-256 XObject/font stream deduplication, metadata/thumbnail/`PieceInfo` junk removal, and `zopfli` non-image stream squeezing.
  - **MozJPEG & Bi-Level Scan Encoding:** `mozjpeg-rs` Baseline + Trellis + optional Grayscale JPEG re-encoding, opaque `/SMask` stripping, and `fax` CCITT Group 4 1-bit bi-level scan encoding with Otsu thresholding.
  - **Strict Under-Limit Target Solver & Minimal UI:** CTM-aware Form-recursive display DPI calculation and `rayon`-parallel Hybrid Binary + Log-Secant search calibrated ~5.5% below the chosen `< X` limit (`< 500 KB`, `< 1 MB`, `< 2 MB`, `< 5 MB`, `< 10 MB`, plus on-demand `Custom` input bar) so compressed `.pdf` files pass both binary (`1024`-based) and decimal (`1000`-based) upload limits, with live progress and cancellation (while keeping Export Image PNG/JPEG DPI untouched).
- **Native Markdown Reader, Editor & PDF Export (`src/markdown/`, `src-tauri/src/markdown.rs`, `src-tauri/src/md_export.rs`):** Multi-tab `.md`/`.markdown` workspace supporting **Reader**, **Source** (CodeMirror 6), and **Split** views with bidirectional synchronized scrolling; `markdown-it` + DOMPurify + `highlight.js` + KaTeX math + Mermaid diagrams; live disk-change watcher; configurable native PDF export (page margins, paper sizes, headers/footers, TOC); and a dedicated blue `.md` Explorer icon (`rustpdf-md.ico`) with `RustPDF.Markdown` file association.
- **Cargo Build Cache & Disk Hygiene (`scripts/target-sweep.cjs`, `scripts/session-start-sweep.cjs`, `scripts/remove-worktree.cjs`, `AGENTS.md`):** Automated `atime`-based Cargo `target/` sweep (`pnpm run sweep:target`), `SessionStart` hook, safe Windows long-path worktree removal, and dropped unused `staticlib` crate type.

### Changed
- **Unified Edit Objects & Simplified Editing Modes (`Ribbon.tsx`, `PageCanvas.tsx`, `RightInspector.tsx`, `src/types.ts`):** Removed redundant **Edit All** mode — **Edit Objects** now cleanly selects, hovers, drags, resizes, rotates, and marquee-selects all page objects (including text) without opening the text editor, while **Edit Text** / **Edit Paragraphs** focus strictly on inline text editing (with frame resize + border move). Refined selection borders to crisp `1px`, handles to `7×7px`, and 2-pass hit-testing with hollow stroke-only frame pass-through.
- **3× HiDPI Bayer-Dithered & Win32 `HALFTONE` NSIS Installer Graphics (`scripts/generate-installer-assets.ps1`, `src-tauri/nsis/sidebar.bmp`, `src-tauri/nsis/header.bmp`, `src-tauri/nsis/hooks.nsh`):** Replaced low-res GDI+ radial gradient bitmaps with 3× HiDPI 64-bit Gaussian-glow + 8×8 Bayer-dithered artwork rendered via Win32 GDI `HALFTONE` `StretchBlt` across Welcome, Header, and Finish installer pages (zero banding or pixelation on 100%–200% Windows DPI).
- **Test Coverage Expansion:** Expanded automated verification from 49 to **65 Rust workspace tests** (`55` `pdf-core` + `9` `rustpdf_lib` + `1` `rustpdf-shell-preview`, including strict `< target_bytes` compression, space audit/deduplication, CCITT G4 bi-level scan ratio, ISO 32000 multi-signature verification, Markdown traversal guard, BOM/CRLF watch, and object editing geometry) and **30 headless Edge E2E suites**.

### Fixed
- **ISO 32000-1 / DocMDP Multi-Signature Verification (`crates/pdf-core/src/signing.rs`, `App.tsx`, `SignSecurityModal.tsx`):** Eliminated false *"document was altered/updated after signing"* banner warnings on valid sequentially multi-signed PDFs (such as multi-step government/VGCA signatures and seals). Signatures are ordered chronologically by `ByteRange` end and checked across revisions (`pages`, geometry, decoded `/Contents`, `/Resources`, `/Annots`, and `/DocMDP /P` permission level) so clean subsequent signatures keep the green trusted status while actual page/content modifications or unauthorized trailing edits remain flagged.
- **Print Dialog `Enter` to Print (`PrintModal.tsx`, `MarkdownExportModal.tsx`):** Pressing `Enter` inside the `Ctrl+P` Print dialog now triggers printing reliably instead of inadvertently triggering non-print controls.
- **Compact `.md` Pill Badge Parity:** Matched the Markdown badge size and alignment to the compact `PDF` badge across tabs and the Recent Files list.
- **Multi-Select Drag Stability:** Replaced `requestAnimationFrame` drag-click suppression with a deterministic timestamp guard (`justDraggedUntilRef`) preventing accidental deselection immediately after move/resize/rotate/marquee drags.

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

[0.2.2]: https://github.com/twan507/rustpdf/releases/tag/v0.2.2
[0.2.1]: https://github.com/twan507/rustpdf/releases/tag/v0.2.1
[0.2.0]: https://github.com/twan507/rustpdf/releases/tag/v0.2.0
[0.1.1]: https://github.com/twan507/rustpdf/releases/tag/v0.1.1
[0.1.0]: https://github.com/twan507/rustpdf/releases/tag/v0.1.0
