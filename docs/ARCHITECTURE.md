# RustPDF Engineering Architecture

RustPDF is a standalone, native Windows x64 PDF viewer, editor, imposition suite, and document security workstation built in **Rust**, **Google PDFium**, **Tauri v2**, and **React + TypeScript**. Every document operation runs locally with zero dependency on Electron, JavaScript PDF runtimes, Python, or external office suites.

---

## 1. Workspace & Crate Layout

The repository is structured as a three-crate Rust workspace paired with a Vite + React 18 frontend:

```mermaid
flowchart LR
    UI["Frontend UI\n(src/ · React 18 + TypeScript + Vite)"]
    IPC["Tauri v2 Bridge\n(src-tauri/ · Async Commands & Binary IPC)"]
    CORE["Pure-Rust PDF Engine\n(crates/pdf-core/)"]
    PDFIUM["Google PDFium\n(resources/bin/pdfium.dll · FFI)"]
    LOPDF["lopdf\n(Object Tree · AES-128 · PKCS#7)"]
    WIN["Win32 & WinRT APIs\n(GDI/Winspool · Crypt32 · WinRT OCR · DWM)"]
    SHELL["Explorer Shell Extension\n(crates/shell-preview/ · COM DLL)"]

    UI <-->|"JSON Commands & Binary PNG/JPEG"| IPC
    IPC -->|"Arc<DocumentManager> + spawn_blocking"| CORE
    CORE -->|"libloading FFI (PDFIUM_LOCK)"| PDFIUM
    CORE --> LOPDF
    CORE --> WIN
    SHELL -->|"Shared pdfium.dll"| PDFIUM
    SHELL -->|"IThumbnailProvider / IPreviewHandler"| WIN
```

### Component Responsibilities

| Module / Crate | Role | Key Files |
| :--- | :--- | :--- |
| **`crates/pdf-core`** | Core PDF engine: rendering, coordinate transforms, true text/object editing, paragraph reflow, annotations, CAD measurement, page organization, blank page detection, imposition, printing, compression, redaction, PKCS#7 signing, scan cleaning, and offline WinRT OCR. | `lib.rs`, `pdfium_ffi.rs`, `coords.rs`, `fonts.rs`, `render.rs`, `objects.rs`, `text_edit.rs`, `reflow.rs`, `annotations.rs`, `organize.rs`, `blank_pages.rs`, `document_ops.rs`, `printing.rs`, `security.rs`, `compress.rs`, `signing.rs`, `redact.rs`, `scan_clean.rs`, `ocr.rs`, `types.rs` |
| **`crates/shell-preview`** | Native Windows Explorer COM DLL (`rustpdf_shell_preview.dll`) providing File Explorer thumbnails and live preview panes (registered system-wide via NSIS `perMachine` or per-user via HKCU in-app). | `crates/shell-preview/src/lib.rs` |
| **`src-tauri`** | Tauri v2 desktop application shell, command router, Win32 DWM titlebar synchronization, CLI `.pdf` argument ingestion, and window-close guardrails. | `src-tauri/src/{main.rs, lib.rs, commands.rs}`, `tauri.conf.json` |
| **`src/`** | Desktop Ribbon & Multi-Pane Backstage frontend, 60fps canvas viewport with high-DPI tiling, interactive object/annotation/redaction overlays, Print Preview, and bilingual (`vi` / `en`) i18n layer. | `App.tsx`, `api/pdfApi.ts`, `i18n/vi.ts`, `components/*.tsx`, `styles/app.css` |

---

## 2. PDFium FFI, Concurrency & Binary IPC

### Dynamic Library Resolution (`pdfium_ffi.rs`)
`PdfiumApi::load` dynamically loads `pdfium.dll` via `libloading` using a deterministic fallback chain:
1. `RUSTPDF_PDFIUM_PATH` environment variable (used by tests and `rustpdf_shell_preview.dll`).
2. Executable directory (`<app-dir>/pdfium.dll` or `<app-dir>/bin/pdfium.dll`).
3. Development workspace fallback (`resources/bin/pdfium.dll`).

Once loaded, `FPDF_InitLibrary` executes inside a process-wide `OnceLock<Result<PdfiumApi, String>>`.

### Thread Safety & LRU `OwnedDoc` Read Cache
Because PDFium's C API is not re-entrant across concurrent threads, all FFI invocations serialize through a single `PDFIUM_LOCK` mutex (`Mutex<Vec<CachedReadDoc>>`).

- **`OwnedDoc<'a>` Zero-Copy `Arc<Vec<u8>>` Backing:** `FPDF_LoadMemDocument` borrows raw PDF bytes for the entire lifetime of the handle. `OwnedDoc` shares the immutable `Arc<Vec<u8>>` backing buffer with `DocSession` (zero multi-megabyte buffer clones on read/render) and implements `Drop` to guarantee `FPDFDOC_ExitFormFillEnvironment` and `FPDF_CloseDocument` always execute **before** the buffer is deallocated.
- **LRU Read Cache (`MAX_READ_CACHE = 6`) & 32 MiB Rust Thumbnail Cache:** Read-only operations resolve documents via `with_cached_doc(doc_id, revision, ...)` across up to 6 open tabs with zero re-parse latency, while `render_thumbnail_png` hits a 32 MiB compressed-PNG LRU cache inside `DocumentManager` before touching `PDFIUM_LOCK`. Mutations increment `session.revision` and purge stale cache entries automatically.
- **Multi-Tab Sessions & Bounded Undo/Redo (`lib.rs`):** `DocumentManager` manages concurrent open tabs (`HashMap<String, DocSession>`), caching page dimensions (`cached_pages`), chunking full-text search into 24-page slices so `PDFIUM_LOCK` never starves interactive rendering, and retaining per-document `Arc<Vec<u8>>` snapshots in `undo_stack` / `redo_stack` capped at **20 steps** or **150 MB** per document.

### Non-Blocking Async Commands & Zero-Copy Binary Transfer
All heavy PDF operations in `src-tauri/src/commands.rs` run asynchronously on Tokio's blocking pool via `tauri::async_runtime::spawn_blocking` holding an `Arc<DocumentManager>`.

- **Bitmap Rendering, Lossless PNG Transport (`render.rs`):** Interactive viewport renders (`render_page_bmp`) and >185% zoom tiles (`render_page_tile_bmp`) allocate a single 8-byte-aligned buffer (`56-byte` top-down `BI_RGB` BMP header + pixel array), instruct PDFium to rasterize directly into `&mut buf[56..]` with `FPDF_ANNOT | FPDF_LCD_TEXT | FPDF_FORCEHALFTONE`. `pack_page_bitmap` then packs the result as a PNG with the fast deflate level and the `Up` filter before it goes over `tauri::ipc::Response`. Handing a raw page of about 29 MB to the web view used to take most of the time of a page jump; the packed page holds the same pixels in a fraction of the size.
- **3-Tier Frontend Priority Scheduler & Cross-Tab LRU Cache (`src/api/renderCache.ts`):** Active viewport pages and tiles (Priority 0) always preempt directional neighbor prefetch (Priority 1) and sidebar/organize thumbnails (Priority 2, max 2 concurrent with cancellation). Rendered pages and thumbnails persist across tab switches for instant 0 ms tab switching and are evicted when a tab closes.

---

## 3. Coordinate Math: `/Rotate` & `CropBox` Normalization

PDF pages use bottom-left user-space coordinates (Y upward) and can carry both an arbitrary non-zero `CropBox` origin (`[cl, cb, cr, ct]`) and a `/Rotate` attribute (`0`, `1` = 90° CW, `2` = 180°, `3` = 270° CW).

`PageGeometry` (`crates/pdf-core/src/coords.rs`) centralizes all transformations between PDF points and UI normalized coordinates `[0..1, 0..1]` (top-left origin, Y downward):

1. **Visible Box Selection:** Uses `CropBox` whenever its width and height exceed `0.5 pt`, falling back to `MediaBox`.
2. **Bidirectional Point Mapping:**
   - `pdf_point_to_norm_ui(px, py)`: normalizes `(px, py)` into unrotated `[0..1]` coordinates relative to `visible_box()`, then applies the exact rotation permutation for `0° / 90° / 180° / 270°`.
   - `norm_ui_to_pdf_point(nx, ny)`: applies the inverse rotation permutation before un-normalizing back into `[l..r, b..t]`.
3. **Visual Basis & Upright Text Matrix:**
   - `visual_basis()` returns orthogonal unit vectors `(right_vec, up_vec)` in PDF user-space aligned with the viewer's visual screen axes.
   - `upright_text_matrix(norm_x, norm_y, dx_vis_right, dy_vis_up, angle_deg)` synthesizes a 6-element PDF affine matrix `[a, b, c, d, e, f]` so newly added text, page numbers, watermarks, and shape captions always render upright regardless of `/Rotate` or offset `CropBox`.
4. **Object Transform Axis Swap:** When dragging or scaling objects on 90°/270° rotated pages (`transform_object`), scale factors `(sx, sy)` and displacements are mapped through `PageGeometry` so visual drag handles match on-screen movement 1:1.

---

## 4. High-DPI & >200% Viewport Tile Rendering

Zooming deeply into architectural plans or dense CAD sheets at 300%–600% cannot naively rasterize full pages without exhausting memory or stalling frames. RustPDF uses a two-tier rendering strategy:

1. **Base Layer (`render_page_bgra`):** Renders the full page with `FPDF_ANNOT | FPDF_FORCEHALFTONE`, clamping total pixels to **12 MP** (`MAX_PIXELS = 12_000_000`). This keeps full-page renders fast and ensures instant frontend LRU hits when panning or zooming.
2. **High-Resolution Viewport Tile Layer (`render_page_tile_bgra`):** Whenever zoom exceeds 180%–200%, the frontend computes the visible viewport rectangle in virtual page pixels `(virtual_w, virtual_h, tile_x, tile_y, tile_w, tile_h)` and invokes `render_page_tile`.
   - PDFium renders only the visible crop by passing **negative offsets** `(-tile_x, -tile_y)` with full virtual dimensions `(virtual_w, virtual_h)` into `FPDF_RenderPageBitmap`.
   - Tile buffers are bounded to **6 MP** (`MAX_TILE_PIXELS = 6_000_000`), composited smoothly over the base canvas as `.page-hi-tile` while preserving scroll center coordinates and pausing off-screen neighbor prefetch.
3. **Flicker-Free Frontend Pipeline:** Rendered blobs are pre-decoded off-DOM via `Image().decode()` before swapping `src`, stored in a 28-entry LRU cache with delayed `URL.revokeObjectURL` cleanup (`8000 ms`), eliminating white flashes during zoom transitions.

---

## 5. True Unicode CID Text Editing & Paragraph Reflow

### True Text Replacement (`text_edit.rs` & `fonts.rs`)
Unlike editors that paint white masking rectangles over existing text, RustPDF edits the PDF content stream natively:

1. `fonts::load_font_bytes` resolves requested system TrueType (`.ttf`) fonts directly from `C:\Windows\Fonts` (supporting full Vietnamese diacritics and Unicode).
2. `replace_text_object` loads the font into PDFium as a **CID TrueType font** (`FPDFText_LoadFont(doc, ptr, len, FPDF_FONT_TRUETYPE, /*cid=*/1)`), extracts the original object's affine orientation and baseline (`FPDFPageObj_GetMatrix`), **permanently removes and destroys** the old `FPDF_PAGEOBJ_TEXT` (`FPDFPage_RemoveObject` + `FPDFPageObj_Destroy`), inserts one or more new Unicode text objects (supporting multi-line `\n` edits), and regenerates the page stream (`FPDFPage_GenerateContent`). Submitting empty text cleanly removes the object.
3. **Scanned-Page OCR Guard (`objects.rs`):** When listing editable text objects, `list_page_objects` filters out invisible/clipped OCR layers (`FPDF_TEXTRENDERMODE_INVISIBLE == 3`, `FPDF_TEXTRENDERMODE_CLIP == 7`), transparent glyphs (`alpha <= 3`), and text occluded beneath scanned bitmaps—while keeping `extract_page_text` and `get_page_text_map` fully active for selection, copy, and search.

### Paragraph Reflow Engine (`reflow.rs`)
- `list_page_paragraphs` clusters co-linear fragments into visual lines and joins two lines only when the text runs on: same size and weight, and the upper line is full (the first word of the next line would not have fitted). Everything else (letterheads, titles, table cells, signature lines) is a block of its own. `flows` tells the editor whether a longer line may wrap.
- Text blocks the user edited, split or joined carry a marked-content tag (`/RustPDFTextBlock <</Id (n)>> BDC`). Objects with the same id always form one block and never merge with others, in this session and after reopening the file.
- `replace_paragraph_text` with `keep_lines` compares the new lines with the ones on the page and redraws only those that changed, each on its original baseline and alignment. Lines after the change, and content below when `push_below` is set, move by the number of lines gained or lost. A change of width, alignment, spacing or angle redraws the whole block.
- The `split_text` mode (`TextCutLayer.tsx`) finds the cut nearest to the pointer with `findTextCut`, using the real character positions of `get_page_text_map`; blanks are preferred over positions inside a word. A cut is passed on as the number of non-blank characters before it, which the page and the editor always count alike.
- `split_text_block` and `join_text_blocks` only change tags. A split inside a line redraws that line as two pieces at their original positions.
- `normalize_editable_text` turns the codes PDFium reports for visible hyphens (U+0002, U+FFFE, U+00AD) into `-`; `family_with_glyph` picks another installed font for characters the chosen font cannot draw.
- All new text goes through `draw_font.rs`. Fonts are embedded with our own character codes, `/CIDToGIDMap` and `/ToUnicode` (`CharCodes` in `fonts.rs`): PDFium's own map gives characters that share a glyph one common code, so a hyphen in Calibri was drawn as an empty box and one in Times New Roman read back as a soft hyphen. `FontSet::line` draws one line with as many fonts as its characters need.

### Letter Spacing of Untouched Text (`text_spacing.rs`)
`FPDFPage_GenerateContent` rewrites every text object of a changed content stream as a plain `Tj`, dropping `TJ` kerning, `Tc` and `Tw`. `mutate_page_in_place` measures the text objects before and after an edit; if any changed width in place, the strings of the regenerated stream are paired with those of the previous one and get their original spacing back, appended as an incremental update. Pages without such spacing cost nothing extra. Protected files are decrypted in memory for this step and get their original protection back; protected files that are also signed are left as PDFium wrote them.

---

## 6. PDF Marked-Content Shapes, Transparent Styles & 2D Shape Text

`crates/pdf-core/src/objects.rs` integrates **7 PDFium Marked-Content FFI bindings** (`FPDFPageObj_AddMark`, `CountMarks`, `GetMark`, `RemoveMark`, `GetName`, `SetStringParam`, `GetParamStringValue`) to store structured shape-text relationships directly inside standard PDF content streams:

- **Parent Shape Mark (`/RustPDFShape`):** Stores a stable shape ID (`sid`) and an ASCII-hex serialized `ShapeTextSpec` (`text`, `font_family`, `font_size`, `bold`, `italic`, `color_rgba`, `h_align`, `v_align`) in the `/Meta` string parameter. Because the metadata lives inside PDF Marked Content, shapes remain editable even after saving and reopening the file.
- **Child Text Marks (`/RustPDFShapeText`):** Each rendered text line belonging to a shape carries `/Sid` linking it back to its parent shape.
- **2D Alignment & Exact Glyph Wrapping (`set_shape_text`):** Measures real rendered widths via `FPDFPageObj_GetBounds`, wraps Unicode text to the shape's interior padding, and computes 2D placement for all 9 alignment combinations (`left | center | right` × `top | middle | bottom`) using `PageGeometry::visual_basis()` so alignment remains exact across `0° / 90° / 180° / 270°` page rotations.
- **Synchronized Lifecycle:** Moving or resizing a shape (`transform_object`) automatically re-wraps and re-aligns its child text lines; reordering z-index (`reorder_object_z`) moves the linked text lines together with the parent frame; deleting a shape (`delete_object`) purges all associated `/RustPDFShapeText` children.
- **No-Color Transparent Fill & Stroke:** When both Fill and Stroke are set to **No Color** (`alpha == 0`), `set_object_style` and `insert_rect_object` configure `FPDF_FILLMODE_ALTERNATE` with transparent fill alpha (`0`) instead of `FPDF_FILLMODE_NONE` without stroke—preventing `FPDFPage_GenerateContent` from pruning invisible borderless text frames during serialization.

---

## 7. Native Win32 `DEVMODEW` GDI Vector Duplex Printing

`crates/pdf-core/src/printing.rs` prints directly to Windows print drivers without rasterizing temporary PDFs or shelling out to third-party utilities:

1. **Printer Enumeration:** `EnumPrintersW` (`PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS`) + `GetDefaultPrinterW` report installed local/network printers and system default status.
2. **Real `DEVMODEW` Hardware Configuration (`build_printer_devmode`):** Opens the target printer via `OpenPrinterW` and queries/modifies its driver `DEVMODEW` structure through `DocumentPropertiesW` (`DM_OUT_BUFFER` → mutate → `DM_IN_BUFFER | DM_OUT_BUFFER`):
   - **Duplex (`DM_DUPLEX`):** Maps `simplex` → `DMDUP_SIMPLEX`, `long_edge` → `DMDUP_VERTICAL`, and `short_edge` → `DMDUP_HORIZONTAL`.
   - **Orientation (`DM_ORIENTATION`):** `DMORIENT_PORTRAIT` / `DMORIENT_LANDSCAPE`.
   - **Color (`DM_COLOR`):** `DMCOLOR_MONOCHROME` when grayscale is requested.
3. **Direct Vector Rendering to HDC:** Passes the configured `DEVMODEW` into `CreateDCW`, queries printable area and DPI via `GetDeviceCaps` (`HORZRES`, `VERTRES`, `LOGPIXELSX`, `LOGPIXELSY`, `PHYSICALWIDTH`, `PHYSICALHEIGHT`, `PHYSICALOFFSETX`, `PHYSICALOFFSETY`), and invokes `FPDF_RenderPage` inside `StartDocW` / `StartPage` / `EndPage` / `EndDoc` with `FPDF_PRINTING` (plus optional `FPDF_GRAYSCALE` and `FPDF_ANNOT`), supporting custom page ranges, odd/even subsets, reverse order, scale modes, and 1/2/4-per-sheet N-Up layouts.

---

## 8. PKCS#7 Digital Signing & Verification

`crates/pdf-core/src/signing.rs` implements standards-compliant detached PDF digital signatures (`/SubFilter /adbe.pkcs7.detached`) using Win32 **`crypt32.dll`** and **`lopdf`**:

- **Certificate Sources:**
  - **Windows Certificate Store / USB Hardware Token (`MY` store):** Enumerates X.509 certificates possessing private keys (supports both legacy CryptoAPI and modern CNG / `CERT_NCRYPT_KEY_SPEC`).
  - **`.pfx` / `.p12` Archive:** Imports credentials into an ephemeral memory store (`PKCS12_NO_PERSIST_KEY`) without polluting the user's Windows key store.
  - **Self-Signed X.509:** Generates an ephemeral RSA-SHA256 (`OID 1.2.840.113549.1.1.11`) certificate on the fly for local signing or testing.
- **Two-Pass `ByteRange` Assembly:**
  1. Optional visible signature stamp (signer CN, reason, location, timestamp) is rendered onto the target page corner.
  2. `lopdf` appends an AcroForm `/Sig` widget annotation and signature dictionary containing a fixed-length `/ByteRange` placeholder and an **8,192-byte** zero-padded hex `/Contents` reservation.
  3. The serialized PDF bytes are scanned to compute exact byte offsets `[0, contents_start, contents_end, trailing_len]`, `/ByteRange` is patched in-place, the concatenated byte ranges are signed into a detached PKCS#7 CMS envelope via `CryptSignMessage`, and the hex-encoded DER signature is written into `/Contents`.
- **Tamper Verification (`verify_pdf_signatures`):** Parses `/ByteRange` and `/Contents` from every `/Sig` dictionary, checks byte-coverage integrity, and verifies the detached CMS signature via `CryptVerifyDetachedMessageSignature`, reporting signer identity, signing time, and validity status.

---

## 9. True Permanent Object & Pixel Redaction

`crates/pdf-core/src/redact.rs` destroys sensitive data permanently rather than covering it visually:

1. Converts UI normalized redaction boxes into PDF user-space rectangles via `PageGeometry::norm_ui_rect_to_pdf`.
2. Iterates through every page object:
   - **Text & Vector Paths (`FPDF_PAGEOBJ_TEXT`, `FPDF_PAGEOBJ_PATH`):** Any object whose bounding box intersects a redaction rectangle is permanently removed (`FPDFPage_RemoveObject` + `FPDFPageObj_Destroy`).
   - **Embedded Images (`FPDF_PAGEOBJ_IMAGE`):** Extracts raw image pixels via `FPDFImageObj_GetBitmap` (supporting 1-bpp Grayscale, 3-bpp BGR, 4-bpp BGRx, and 4-bpp BGRA), projects intersecting redaction rectangles into bitmap pixel space, overwrites those pixels with the solid redaction color (`fill_rgba`), and writes the scrubbed bitmap back to the image object.
3. Stamps opaque cover rectangles (`FPDF_FILLMODE_WINDING`) and commits the modified page stream (`FPDFPage_GenerateContent`), pushing a pre-redaction snapshot to the Undo stack so accidental selections can still be reverted prior to saving.

---

## 10. Offline OCR & On-Demand Image Text Selection

`crates/pdf-core/src/ocr.rs` bundles **Tesseract 5.5** (`tesseract55.dll`, `leptonica-1.87.0.dll`, `vie.traineddata`, `eng.traineddata`, dynamically loaded via C API) with automatic fallback to Windows' built-in **`Windows.Media.Ocr::OcrEngine`** via `windows-rs`, delivering 100% offline Vietnamese and English recognition with zero cloud uploads:

1. **Quick OCR & Searchable PDF (`ocr_pages`):** `list_ocr_languages` reports bundled Tesseract languages first and falls back to `OcrEngine::AvailableRecognizerLanguages()`. Target pages are rasterized and recognized; when **Searchable PDF** mode is enabled, word bounding boxes are grouped by visual line (tracking mild scan skew) and injected onto the page using a shared CID TrueType font with `FPDF_TEXTRENDERMODE_INVISIBLE` (`3 Tr`), leaving the scanned image visually untouched. Tesseract separates ink from paper in each colour channel, which turns a highlighted line into a solid block, so `read_page` reads pictures with such colours once more in grey and takes the words standing on them from that reading. A page on which no text is found is read again as scattered text.
2. **On-Demand In-Memory Image Text Selection (`get_page_image_text_map`):** Enables direct text selection, copying, highlighting, and underlining over scanned pages and embedded images without modifying the PDF or marking the document dirty:
   - Inspects visible images across nested Form XObjects and clip paths, ignoring small icons/logos under `40 pt` on either side and skipping image regions already covered by an embedded `3 Tr` text layer.
   - Rasterizes full image-only pages at `200 DPI` (and embedded screenshots on mixed pages up to their native resolution, capped at `360 DPI`) while temporarily hiding native text objects under `PDFIUM_LOCK`, then releases both `sessions` and `PDFIUM_LOCK` before running OCR one page at a time (`ocr_run_lock`) with automatic inversion for light-on-dark images.
   - Rejects any OCR word overlapping existing native character boxes, splits remaining words into proportional per-character bounding boxes in `crates/pdf-core/src/text_flow.rs` with skew tracking (`< 3°`), orders multi-column tables row-by-row (separating cells with `\t` and keeping wrapped lines inside a cell together) while preserving column-major reading order for two-column prose and dual-column letterheads, and merges them into the same `PageTextMap` format used by `get_page_text_map`.
   - Caches results by `(doc_id, revision, page_index)` inside a shared `16 MiB` LRU cache (`OcrLruCache`) alongside smart search OCR.
   - In the viewer (`src/components/PageCanvas.tsx`), dwelling ~0.6 s on a page with unrecognized images in **Select**, **Highlight**, or **Underline** mode runs `get_page_image_text_map` as a single-flight background command (`src/utils/busy.ts`) with current-page priority; starting a drag before recognition finishes shows a small bottom-edge reading badge and applies the selection once ready.

---

## 11. Pure-Rust Windows Explorer Shell Extension COM DLL & Default PDF App Registration

`crates/shell-preview` compiles to a native Windows DLL (`rustpdf_shell_preview.dll`, ~300 KB) registered under CLSID `{D94A2701-5255-5354-5044-465052455631}`:

- **Automatic `perMachine` NSIS Installer Hooks (`src-tauri/nsis/hooks.nsh`):** Configured with `installMode: "perMachine"`, the installer elevates via UAC, installs to `C:\Program Files\RustPDF` (64-bit native registry via `SetRegView 64`), and in `NSIS_HOOK_POSTINSTALL` writes `RustPDF.Document` (with `icons\rustpdf-doc.ico`), `Applications\rustpdf.exe`, `.pdf\OpenWithProgids`, Windows 10/11 `Software\RustPDF\Capabilities\FileAssociations`, `Software\RegisteredApplications`, and Explorer Preview COM DLL entries under `SHCTX` (`HKLM`), calls `SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_FLUSH)`, and—if Windows 10/11 `UserChoice` already locks `.pdf` to another handler during interactive install—launches `ms-settings:defaultapps?registeredAppMachine=RustPDF` via `nsis_tauri_utils::RunAsUser "$WINDIR\explorer.exe"` for 1-click confirmation (`NSIS_HOOK_POSTUNINSTALL` cleanly removes both `SHCTX` and any per-user `HKCU` entries).
- **In-App Default PDF & Preview Commands (`src-tauri/src/commands.rs`):** `get_default_pdf_status` and `get_shell_preview_status` inspect both `HKCU` and `HKLM`; `set_default_pdf_app` reuses an existing matching `HKLM` registration (opening `ms-settings:defaultapps?registeredAppMachine=RustPDF`) or falls back to elevation-free `HKCU` registration (`registeredAppUser=RustPDF`) for portable/dev builds.

- **COM Interfaces Implemented:**
  - `IClassFactory` (`DllGetClassObject`, `DllCanUnloadNow`)
  - `IInitializeWithStream` & `IInitializeWithFile` (with a **64 MB** memory safety cap for shell isolation)
  - `IThumbnailProvider` (IID `{E357FCCD-A995-4576-B01F-234630154E96}`): renders crisp page-1 `HBITMAP` thumbnails via `CreateDIBSection`.
  - `IPreviewHandler`, `IOleWindow`, and `IObjectWithSite` (IID `{8895b1c6-b41f-4c1c-a562-0d564250836f}`): hosts an interactive child Win32 preview window inside Windows' `prevhost.exe` surrogate (`AppID {6d2b5079-2f0b-48dd-ab7f-97cec514d30b}`) with keyboard and mouse-wheel page navigation (`StretchDIBits` `HALFTONE`).
- **Shared Engine & Dual-Scope Registration:** Automatically resolves sibling `pdfium.dll` next to the DLL via `GetModuleFileNameW`. The NSIS `perMachine` installer registers it system-wide under **`HKEY_LOCAL_MACHINE`** (all users), while RustPDF's File Backstage also supports elevation-free **`HKEY_CURRENT_USER`** registration for portable or dev builds (calling `SHChangeNotify(SHCNE_ASSOCCHANGED)`).

---

## 12. Desktop UI, Theming & Safety Guardrails

- **Desktop Ribbon & Multi-Pane Backstage (`src/components/`):** 4-row desktop chrome combining a Quick Access Toolbar (`.qat-bar`), 6 Ribbon tabs (`Home`, `Edit`, `Comment`, `Pages`, `Merge & Split`, `Protect & Sign`) plus a multi-pane `File` Backstage (`FileBackstage.tsx`), a persistent left navigation group (`Hand` + `Select`), and a multi-document tab strip (`.doc-tabs-bar`) with long-filename ellipsis truncation and right-click context menu. `RibbonGroup.tsx` lays the tools out in groups and shrinks them step by step until the bar fits its window; `RibbonIcon.tsx` holds the two-tone icons.
- **60fps Resizable Panels:** Left and right sidebars resize via CSS custom properties (`--left-sidebar-w`, `--right-sidebar-w`) directly on the DOM root without triggering React re-renders during drag, paired with `React.memo` and rAF-throttled `ResizeObserver`.
- **Win11 DWM Titlebar Sync (`src-tauri/src/commands.rs`):** Light and Dark themes synchronize the native Win32 caption bar via `DwmSetWindowAttribute` (`DWMWA_USE_IMMERSIVE_DARK_MODE`, `DWMWA_CAPTION_COLOR`, `DWMWA_TEXT_COLOR`) and `WebviewWindow::set_theme`.
- **Multi-Tab & Unsaved-Changes Guardrails:** `src-tauri/src/lib.rs` intercepts `WindowEvent::CloseRequested` whenever any tab has unsaved edits (`dirty`) or multiple tabs are open, emitting `app-close-requested` so the UI prompts cleanly (`Save & Close` / `Don't Save` / `Cancel`, or `Close All Tabs` / `Close Current Tab`) before invoking `force_exit_app`. Opening an already-open document focuses the existing tab (or asks whether to switch vs. reload from disk when unsaved edits exist).

---

## 13. Automatic Updates

RustPDF uses a custom updater (`updater.rs`, `update_state.rs`, `update_service.rs`, `handoff.rs`, `update_prompt.rs`, `idle.rs`) using the same `status.json` format shared across the download server instead of the Tauri updater plugin:

```json
{ "active": true, "app": { "version": "1.0.4", "file": "RustPDF_1.0.4_x64-setup.exe", "sha256": "<64 hex>", "size": 19306447, "urgent_before": "1.0.2" } }
```

- **Build-time address:** `RUSTPDF_UPDATE_URL` is embedded at build time (`https://rustpdf.twan.io.vn/` in release builds). Builds without it, such as `pnpm tauri dev`, never contact the network, do not create scheduled tasks, and display *"This build has no automatic updates."* Only `https://` folders (plus `http://127.0.0.1:<port>/` in tests) are accepted, and HTTP redirects are never followed.
- **Urgent releases (`urgent_before`):** `app.urgent_before` is optional; non-string or unparseable values are ignored as absent without invalidating `status.json`. A pending release is urgent when the running version is lower than `urgent_before`.
- **No remote control:** RustPDF ignores `active`. There is no remote kill switch, time lock, or telemetry; only `status.json` (plus `status-thu.json` when the administrator-only test channel file is present) and the installer binary are fetched.
- **Publishing order:** upload the installer first, then replace `status.json`.

### SYSTEM Scheduled Task (`RustPDF Update`)

When RustPDF is installed inside `Program Files`, the NSIS installer (`setup-update.ps1`) creates two Windows scheduled tasks and `%ProgramData%\RustPDF`:

1. **`RustPDF Update` (runs as `SYSTEM`, `HighestAvailable`):** invokes `rustpdf.exe update-service` at boot, every 6 hours, and on demand (`schtasks /run`, granted read/execute `(A;;0x1200a9;;;AU)` to authenticated users).
   - Cleans leftover `rustpdf.exe.old*` and `bin\*.dll.old*` backups once unused.
   - Fetches `status.json` (and, when `%ProgramData%\RustPDF\kenh-thu` exists as a plain file—never a directory or reparse point—also fetches `status-thu.json` beside it within the same wall-clock and size limits, picking the higher version and the higher `urgent_before` across both; missing or malformed `status-thu.json`, or a trial installer that fails download or SHA-256 verification, falls back immediately to `status.json`, whereas a failing `status.json` still fails the check). Without `kenh-thu`, `status-thu.json` is never requested.
   - Downloads newer installers to `%ProgramData%\RustPDF\updates`, verifies exact size and SHA-256, and atomically writes `%ProgramData%\RustPDF\update.json`. A waiting timestamp (`waiting: { since, from }`) is recorded when a pending release is first observed for the current version, preserved when newer releases arrive or checks/installs fail, reset if the running version changes or the clock moves backwards, and cleared when an install succeeds or the site withdraws the release.
   - Runs a single shared install and rollback path in three cases:
     - **Manual request (`requests\install`, not expired):** installs regardless of `auto-off` or the 24-hour auto-install backoff, setting `auto: false`. If both `requests\install` and `requests\install-auto` are present, the request is treated as manual (`auto: false`) and both markers are cleared.
     - **Closed-app automatic install (no marker):** installs automatically (`auto: true`) when automatic updates are enabled (no `requests\auto-off`), a verified installer is ready, `last_ok` confirmed it within the past 24 hours (clock-skewed future timestamps count as unconfirmed), this version has not failed an automatic install in the past 24 hours (future timestamps do not block retries), and no other `rustpdf.exe*` process is running from the install directory across any logon session (process enumeration or image-path lookup failures are treated conservatively as running).
     - **Idle-window automatic install (`requests\install-auto`, not expired):** installs with `auto: true` using the same 2-minute site refresh as `requests\install`, except it skips installation if `auto-off` is set or the same version failed within 24 hours (still clearing the marker and updating `last_check` so the waiting window does not stall).
   - For marker-triggered installs (`install` or `install-auto`), it checks the download site within a 2-minute total wall-clock limit across lock wait, status query, and download: if a newer or different release is published, it downloads and verifies SHA-256, writes the new `ready` version to `update.json` immediately while holding `last_check` unchanged, and installs straight to the newest release. On network, validation, or timeout failure it cleans `.part` and falls back to the already-downloaded installer; if the site withdrew the release (`Ok(None)`), nothing is installed. It re-verifies SHA-256, holds the installer open without write sharing, runs `<setup> /S /UPDATE` with `RUSTPDF_KEEP_RUNNING=1`, and checks `rustpdf.exe --version`. `last_check` and the install outcome (including `auto`) are written together in `update.json`, and request markers are cleared only after that write succeeds. If the install fails or the new executable does not work, it rolls back from `.old*` backups and preserves the verified installer; failed automatic installs stay silent (no `service_error`, no snooze, no error state in `UpdateInfo`).
   - Never accepts extra CLI arguments, never reads marker file contents, and rejects any directory or file that is a junction, symlink, or reparse point, or not owned by `SYSTEM` / `Administrators`.
   - `%ProgramData%\RustPDF` and `updates\` are owned by `Administrators` with protected ACLs (`D:PAI`: full control for `SYSTEM`/`Administrators`, read-only for `Users`); `requests\` grants `Users` only file create/delete (`RX,WD,DC`) so standard users can create/clear the empty `check`, `install`, `install-auto`, and `auto-off` markers.

2. **`RustPDF Update Reminder` (runs in the logged-in user session, `S-1-5-32-545`, `LeastPrivilege`):** invokes `rustpdf.exe update-prompt` 3 minutes after logon and whenever `update-service` downloads a new version (or an automatic install fails while a verified release remains ready).
   - Standalone `update-prompt` and in-app reminders share the same due logic (`update_prompt.rs`): normal pending releases become due 7 days after `waiting` (missing `waiting` is not due) and **Remind later** snoozes for 7 days without resetting when newer non-urgent releases arrive; urgent releases (`current < urgent_before`) are due immediately and snooze for 1 day, breaking early only if `urgent_before` increases above the saved value in `%APPDATA%\RustPDF\update_remind.json`. Snooze timestamps further ahead than the allowed window (7 days, or 1 day when urgent) are treated as clock skew and considered due.
   - Exits immediately with code `0` when no verified newer installer is ready, `%APPDATA%\RustPDF` does not exist (account has never used RustPDF), reminders are disabled (which suppresses all reminder windows, including urgent ones, without affecting automatic installs), the release is not due, or any RustPDF window is already open (in which case the primary window polls `update.json` every 3 seconds after a 20-second startup delay and opens the same `update.html` reminder window when due).
   - Defers display via `SHQueryUserNotificationState` while the desktop is locked, presenting, or running fullscreen.
   - The reminder is for automatic checks only. `check_for_update` (the button in **File → Updates**) holds a `ManualCheck`: a named mutex, visible to every RustPDF process, that keeps the primary window from opening the reminder and closes an open one. Before the mutex is released, the version found is snoozed using the current normal or urgent window.
   - `UpdateInfo` exposes `due` (7 days elapsed or urgent, ignoring snooze and the reminder toggle) and `quiet` (installing or installed automatically). In the status bar, `UpdatePill` hides `installing`/`installed` when `quiet` and shows `ready` only when `due`, `auto` is off, or in `self` mode; **File → Updates** always displays the full state and **Update now**.
   - Displays the shared 380 × 188 frameless always-on-top window (`decorations(false)`, `shadow(true)` for native Windows 11 rounded border, `focused(false)`, hidden until the page calls `prompt_ready` after drawing its text and `/rustpdf.png` logo) styled via byte-identical `src/styles/cua-so.css` (`--mau: #cf4322`, `--mau-dam: #9c3115`, light `#ffffff` / dark `#20242c`) honoring the user's saved theme and language. Supports five states (offer, installing, done with **Close** / **Open app**, failed, and dedicated reopen-failed guidance), maps `Escape` to the left/single button (ignored while installing), and polls `prompt_info` while installing (both in-app and standalone) so the displayed version updates immediately if `update-service` advances `ready` to a newer release mid-install (matching the status bar and **File → Updates** via `update-info` events). In `self` mode, clicking **Update now** writes the snooze timestamp before focusing `main` so the 3-second poll does not re-open the reminder over the confirmation dialog; destroying `main` calls `app.exit(0)` so an open reminder window never leaves the process holding the single-instance mutex/pipe.

### Quiet Auto-Install, Seamless In-Place Handoff & Update Notice

- **Idle detection & quiet install (`idle.rs`, `useQuietInstall.ts`, `single_instance.rs`):** While in `service` mode with automatic updates enabled and `state === "ready"`, each open window reports its unfinished-work state every 5 seconds via `set_window_busy` (acquiring or releasing the shared mutex `Local\RustPDF_WindowBusy` so multiple busy windows can coexist). Every 30 seconds, when the window has no unfinished work—including no undo/redo history—it calls `get_auto_install_due`, which verifies the shared auto-install conditions, no active install or `ManualCheck`, machine idle (`idle.rs`: `QUNS_NOT_PRESENT`, or ≥ 15 minutes since `GetLastInputInfo` with wraparound-safe 32-bit tick subtraction while `SHQueryUserNotificationState` is not busy, D3D fullscreen, or presenting; query errors count as not idle), and no window holding `Local\RustPDF_WindowBusy`. If due, the hook re-checks unfinished work and invokes `install_update(auto: true)`, which re-verifies `get_auto_install_due`, closes any open reminder window, holds `Local\RustPDF_AutoInstall` across the request, and writes `requests\install-auto`.
- During a silent update (`RUSTPDF_KEEP_RUNNING=1`), `hooks.nsh` renames `rustpdf.exe` and the four runtime DLLs in `bin\` to `.old1`–`.old99` before writing the new files, so open RustPDF processes keep running undisturbed.
- Each open RustPDF window switches independently once `update.json` reports the newer version installed (`handoff.rs`, `useHandoff.ts`, `busy.ts`):
  - Waits while any tab has unsaved edits or no backing file path, any dialog/backstage is open, the user is typing/dragging, any tracked non-background IPC command or OS file dialog is running, or less than 2 seconds have elapsed since the last mouse/keyboard input. When `updateInfo.quiet` is true, undo/redo history (`canUndo`/`canRedo`) on any tab also counts as unfinished work, `get_machine_idle` must return `true` immediately before switching, and waiting or failed handoff stays completely silent (leaving the window on the old version until the next idle window or app close). Manual updates (`quiet: false`) retain the previous behavior, including showing the non-intrusive status-bar notice and ignoring undo history.
  - While `status === "switching"`, the UI sets `inert` on the app shell, blocks keyboard/input/paste/drop shortcuts in capture phase (showing a light overlay after 1 second), and restores focus on completion or failure.
  - Before launching the new executable, `switch_to_new_version` verifies every open tab still exists as a file on disk (`missing_file`) and verifies `<startup_exe> --version` is newer, then writes open tabs (path, page, zoom, optional Markdown `md_view`, and any PDF password) and Win32 `GetWindowPlacement` placement + `foreground` state to `%LOCALAPPDATA%\RustPDF\resume\<uuid>.json` and launches `<startup_exe> --resume <file>`.
  - Before deleting the resume file (signaling takeover), the new process verifies that PDFium loads cleanly and parses the resume JSON; if either fails, it leaves the file untouched and exits non-zero so the old window stays intact. Expired files (> 5 minutes) are deleted and open normally; normal launches also clean stale `.json` and `.json.tmp` files older than 5 minutes in `resume\` without following junctions.
  - After `wait_taken` observes the resume file removed, the old window re-checks dirty flags and the open PDF/Markdown `doc_id` sets before exiting; if anything changed (`changed`), it kills the child (still waiting on `old_pid` before creating any window) and keeps the old window open to retry automatically without showing an error.
  - The new process waits up to 10 seconds for the old PID to exit, re-claims the single-instance mutex and named pipe if free (otherwise runs as a secondary window without forwarding), opens the active tab first while hidden (racing `requestAnimationFrame` against a 50 ms timeout so hidden WebView2 windows do not stall), reveals via `SetWindowPlacement` at the old position and state (with a 3-second fallback timer), merges remaining tabs non-destructively into their original slots without overwriting live tab state, drains queued Explorer startup files via `get_startup_files` after registering `open-external-files`, and starts deferred background tasks.
  - The switch usually happens while the user works in another program, so the new window must never take the keyboard: it is created without focus, shown with `WS_EX_NOACTIVATE` while cloaked, and put back at its old depth: `WindowPlace.above` lists the nearest visible, not always-on-top windows of other programs that lay above it, and the first one still open decides. Without one it goes right below the program in front. Only a window that was in front before takes the focus. It has to be shown through tao's `show()`; otherwise tao believes it is still hidden and hides it on the next minimize, maximize or fullscreen.
  - A normal launch reveals its window the same way: it stays hidden until the page has opened the files it was started with and calls `window_ready`, or for 1.5 seconds at most (`LAUNCH_SHOW_FALLBACK`). Until then the page draws an empty area instead of the start page, so neither an empty window nor the start page flashes up before a file.
  - If WebView2 browser arguments ever change between two versions, the new process must wait for `EBWebView\lockfile` to disappear before creating its window.
  - If the new process fails to start or does not consume the resume file within 60 seconds, the old window kills the child, removes the resume file, keeps every open tab intact, and notifies the user (unless `quiet` is true).
- **One-time update notice (`UpdateUi.tsx`, `take_update_notice`):** When the running version matches a successful automatic install (`installed.ok && installed.auto`), `UpdateNotice` calls `take_update_notice` once on the first user input (`pointermove`, `pointerdown`, `keydown`, or `wheel`). Serialized across windows via `Local\RustPDF_UpdateNotice`, it records the seen version in `%APPDATA%\RustPDF\update_notice.json` so each Windows account sees “Updated to version X” once, in a single window, for 20 seconds on the status bar.

### Fallback Mode (`self`)

When RustPDF is installed outside `Program Files` (where standard users can modify the binary, so no `SYSTEM` task is created), or if the scheduled task is deleted or blocked by policy, the app automatically uses the in-app flow (`mode: "self"`, `quiet: false`): downloads into `%LOCALAPPDATA%\RustPDF\updates`, tracks the same waiting timestamp in `%LOCALAPPDATA%\RustPDF\updates\waiting.json` for 7-day/urgent reminders and `due`, asks for confirmation before closing, checks for unsaved files and other windows, refreshes against `status.json` within the same 2-minute total deadline (falling back to the cached installer on error, dropping withdrawn releases, locking the confirmation dialog with busy status, and rejecting duplicate runs), re-checks unsaved files and other windows immediately before launching the verified installer with `/P /R /UPDATE` (UAC prompt), and shows reminders only while the app is open.

### Disabling and Uninstalling

- **In the app:** open **File → Updates** to toggle **Download and install new versions automatically** in `service` mode (creates/removes `%ProgramData%\RustPDF\requests\auto-off` machine-wide) or **Check for and download new versions automatically** in `self` mode (`auto_update` in `preferences.json`), and **Remind me when a new version is available** (per-user `update_reminders` in `%APPDATA%\RustPDF\preferences.json`, suppressing all reminder windows including urgent ones while leaving automatic installs enabled).
- **Manually / by administrator:** disable or delete `RustPDF Update` and `RustPDF Update Reminder` in Windows Task Scheduler; RustPDF then falls back to `self` mode (or manual downloads from `https://rustpdf.twan.io.vn/`).
- **Uninstalling:** the NSIS uninstaller removes both scheduled tasks, `%ProgramData%\RustPDF`, `%LOCALAPPDATA%\RustPDF\updates`, and any `.old*` backups while leaving user documents, `recent_files.json`, and `preferences.json` untouched.

---

## 14. Scan Clean Pipeline (`crates/pdf-core/src/scan_clean.rs`)

`scan_clean.rs` restores scanned pages in place into a two-layer Form XObject (`/BBox [0 0 1 1]`, marked with `/RustPDFScanClean`) consisting of a **600 dpi CCITT Group 4 `/ImageMask`** text layer and an optional **300 dpi JPEG** background layer (omitted for pure black-on-white pages). Pages that already carry visible text, annotations, form fields, or vector drawings are cleaned without geometry warping (`straighten_skipped`), and full-page photos or coloured covers are skipped during all-page runs.

Each eligible scanned page passes through the following stages inside `clean_page_with_overlays_cancel`:

1. **Paper-Edge Cropping (`crop_paper_edges`, when `remove_borders` is enabled):** Runs first, before edge-shadow and background estimation. Each of the four edges is divided into 70 segments scanning inward (up to 8% of the page dimension) for the start of paper (bright and matching paper chroma for ≥ 1.5 mm) and fitted with a robust Theil–Sen line to track skewed paper edges without scaling or shifting page geometry. Exposed scanner backing (single- or multi-layer, woven or smooth, beige/grey/off-white/black) is replaced—together with a 0.9 mm edge-shadow inset (or 0.3 mm on thin `< 0.8 mm` secondary edges when another edge already has confident backing)—using the local nearby paper tone so tinted paper never shows white strips. Ultra-thin 1–2 px (≤ ~0.15 mm) dark or mildly pinkish CIS sensor edge columns with immediate clean paper inside are also replaced (capping unconditional overwrite at ≤ 0.3 mm and preserving ink/colour beyond the sensor column) so deskew does not rotate them inward into tilted edge streaks. A conservative multi-cue gate (≥ 85% edge contact, linear fit, clean paper interior, no text/artwork/strong chroma in the strip, backing-trough snap-back under mild shadows, and at least one scanner-backing cue such as weave/noise contrast, paper-edge shadow trough, tilt, multi-layer contrast, or adjacent exposed edges) protects printed edge bars, title banners, coloured covers, full-bleed photos, edge frames (including 3-px frames flush at the edge), near-edge signatures, and the on-paper half of `giáp lai` stamps. Legacy border/shadow cleanups (`detect_edge_shadows`, `strip_solid_edge_borders`, `paper_border`) continue to run downstream as a safety net.
2. **Edge Shadows, Background & Light Halftone Boxes (`detect_edge_shadows`, `Background::estimate`, `detect_light_gray_boxes`):** Compensates steep book-spine shadows, estimates a smooth paper illumination surface while separating large continuous-tone fills/photos (`core`/`content`), and detects straight-edged, uniform light halftone grey boxes (`LightGrayBox`). Surrounding true paper is harmonically interpolated across detected boxes so interior text stays crisp in the 600 dpi mask while the box itself is repainted uniformly in the background layer; soft stains without four straight sharp edges still whiten.
3. **Geometry Measurement & Single-Pass Resampling (`Geo`, `estimate_skew`, `estimate_dewarp`):** Measures skew and smooth page-curvature warp on a 300 dpi working copy (respecting portrait/landscape text orientation) and resamples once directly from the normalized source into the 300 dpi background (`clean`), unclipped normalized luma (`norm_l300`), and 600 dpi text mask (`mask`) with two-level hysteresis restricted to faint pencil strokes and small faded glyphs.
4. **Despeckle & Thin Halftone Rule Restoration (`despeckle`, `restore_thin_halftone_rules`):** Removes stray scanner specks without clipping thin lines or punctuation, then scans horizontal and vertical axes in parallel (using cache-friendly stride-2 pre-filtering on `norm_l300`) for broken 1–2 px neutral halftone divider rules. Confirmed rules are refitted to sub-pixel centerlines with exact endpoints and painted as a continuous, uniform 3-px stroke in the 600 dpi mask only when broken, while skipping dotted form leaders, intentional dashed lines, text rows, pale coloured notebook lines, and repeating lined-paper grids.

---

## 15. In-Place Page Edits & Blank Page Detection (`organize.rs`, `blank_pages.rs`)

- **In-Place Page Insertion & Deletion (`crates/pdf-core/src/organize.rs`):** `delete_pages` and `insert_blank_page` mutate the active document directly inside `mutate_in_place_ex` using `FPDFPage_Delete` and `FPDFPage_New` rather than rebuilding a new PDF via `organize_pages`. Outlines (bookmarks), AcroForm fields, document metadata, encryption, and incremental signed revisions remain intact, and each operation records a single Undo/Redo snapshot. `insert_blank_page` derives the new page's width and height from the reference page's visible `CropBox`/`MediaBox` and `/Rotate` so the inserted blank page matches its on-screen dimensions and orientation without needing a `/Rotate` entry.
- **Safety-First Blank Page Detection (`crates/pdf-core/src/blank_pages.rs`, `src/components/BlankPagesModal.tsx`):** `detect_blank_pages` snapshots the session bytes and metadata before iterating page by page, releasing the `DocumentManager` lock during rendering and checking an `AtomicBool` cancel token while emitting `blank-pages-progress` events so 500-page documents remain responsive and cancellable.
  1. **Fast Structural & Text Filter:** Any page containing an annotation other than `/Link` or `/Popup` (including form widgets and digital signatures) is skipped immediately. Non-OCR visible text objects (excluding invisible render mode `3` and clip mode `7`, and accounting for light or same-colour text on matching backgrounds) with at least 20 non-whitespace characters also skip rasterization.
  2. **100 dpi Local Paper Comparison:** Remaining pages are rasterized at ~100 dpi and compared against a smooth bilinear local background grid in both luminance and chroma (so faint blue signatures and light red stamps on grey or yellowed paper are never overlooked).
  3. **Artifact Filtering & Two-Tier Classification:** Continuous neutral scanner borders and shadows touching the outer edge are peeled without touching near-edge text, isolated tiny dust specks and neutral edge punch holes are filtered out, and connected components are scored conservatively. Confirmed empty pages return `blank` (pre-checked in `BlankPagesModal`); ambiguous pages (smudges, bleed-through, page numbers only, or same-colour text) return `nearly` (unchecked for review); any page with clear content is excluded.

---

## 16. Image Decoding & PDF Embedding (`crates/pdf-core/src/image_decode.rs`)

- **EXIF Orientation:** `decode_image_to_rgba` reads EXIF orientation metadata via `ImageDecoder::orientation` and applies it with `DynamicImage::apply_orientation` across all formats supported by `image` 0.25 (falling back safely to raw decoding on malformed or out-of-range tags). AVIF decoding (`av1oxide::avif::decode_rgba8`) already applies `irot`/`imir` container transforms, and the Windows WIC fallback (`BitmapDecoder::GetSoftwareBitmapAsync()` without parameters) already defaults to `ExifOrientationMode::RespectExifOrientation` (covering both EXIF and `WICHeifOrientation`), so neither branch rotates twice. Because `read_image_thumb_png` uses the same decoder, previews and embedded PDF images always share the same upright orientation.
- **Shared Embedding Path:** `append_image_page` (used by Merge and Organize Pages), `insert_image_object`, and `replace_image_object` all go through `prepare_image_for_pdf` and `load_prepared_image_into_obj`:
  - **Direct JPEG passthrough (`/DCTDecode`):** Upright 8-bit grayscale or 3-channel YCbCr/RGB JPEGs (EXIF orientation 1 or absent) are inspected at the marker level and stripped of privacy metadata (`APP1` EXIF/XMP/GPS/embedded thumbnails, `APP0` embedded thumbnails / `JFXX\0` / non-JFIF segments, non-ICC `APP2` such as `MPF\0` and `FPXR\0`, `APP13`, `COM`, other vendor `APPn`) plus any trailing data after `EOI`, while retaining only the 14-byte `APP0` `JFIF\0` header with zeroed thumbnail counts (dropping short or corrupt JFIF segments without rejecting the image), `APP2` `ICC_PROFILE\0` chunks, `APP14` (Adobe colour transform), and all decoding segments (`SOF0`–`SOF2`, `DQT`, `DHT`, `DRI`, `SOS`, `EOI`). The cleaned stream is loaded directly via `FPDFImageObj_LoadJpegFileInline`.
  - **Lossy re-encoding (quality 92):** Oriented JPEGs (EXIF 2–8) are decoded, oriented upright, and re-encoded via `encode_jpeg_moz` at quality 92. Opaque lossy sources (HEIC, AVIF, and lossy `VP8 ` WebP) likewise encode to JPEG quality 92.
  - **Lossless & fallback bitmaps:** CMYK/YCCK, malformed, or uncertain JPEGs (or any stream PDFium rejects inline) and lossless sources (PNG, BMP, TIFF, lossless `VP8L` WebP, etc.) embed via `FPDFImageObj_SetBitmap`. Fully opaque images (every alpha byte 255) use `FPDF_BITMAP_BGRX` so PDFium writes no `/SMask` stream and `detect_scanned_pages` recognizes image pages; images with actual transparent pixels use `FPDF_BITMAP_BGRA` to preserve `/SMask`.

---

## 17. Photos to Scan Pipeline (`photo_rectify.rs`, `photo_light.rs`, `photo_scan.rs`, `PhotoScanModal.tsx`)

The **Photos to Scan** feature converts camera photographs of paper documents into clean, multi-page PDF documents entirely offline through five coordinated stages:

1. **Quad Detection & Validation (`crates/pdf-core/src/photo_rectify.rs`):**
   - `detect_page_quad` downsamples the EXIF-upright RGB photo into a working image (`WorkImage`) with raw luminance, morphologically closed text-suppressed RGB/opponent channels, shadow-invariant `(r, g)` chromaticity, multi-channel Sobel gradients, an ink mask, and local smoothness range.
   - Two complementary proposal families—multi-mask region proposals and gradient-directed Hough line / edge-chain candidates—are scored in isotropic pixel space by a physics-based quad scorer, refined to sub-pixel edge positions, clamped cleanly to `[0, 1]`, and validated by `is_valid_quad` (strictly convex clockwise `TL → TR → BR → BL`, non-degenerate edges and area). Uncertain detections return `confident: false` so the UI flags the photo for corner review.
2. **Perspective Rectification & Paper Sizing (`rectify_page`):**
   - Solves a `3×3` `f64` homography from the validated quad to a flat upright page, estimating the true 3D aspect ratio from orthogonal vanishing-point geometry (`estimate_perspective_aspect_ratio`) with a smartphone-focal-length fallback for fronto-parallel or single-axis tilts.
   - `target_page_size_pt` fits the rectified sheet into ISO A4 bounds (snapping aspects within 6% of `√2` to exact A4) and clamps working pixel density within `150..=300 DPI` and `MAX_DECOMPRESS_BYTES`. Full-frame quads already in range bypass resampling.
3. **Illumination Flattening & Gain-Adaptive Denoising (`crates/pdf-core/src/photo_light.rs`):**
   - `flatten_photo_light` estimates raw and `3×3`-box noise levels, summarizes the image on a coarse block grid, and exits early on dark/coloured covers, full-page photographs, or already evenly lit clean scans.
   - Printed continuous-tone content (grey table headers, coloured bands, highlighters, embedded photos) and dense ink cores are separated so an edge-preserving joint-RGB bilateral filter estimates illumination strictly on exposed paper, followed by coarse-to-fine harmonic interpolation across printed content (plus uniform-box refinement when a shadow or crease crosses a shaded box).
   - Dividing by the estimated illumination removes hand/phone shadows, uneven lighting, and illuminant casts, while a gain-adaptive pixel stage preserves thin strokes, Vietnamese diacritics, stamps, signatures, and thin rules while smoothing amplified shadow noise on exposed paper.
4. **Unified Page Pipeline, Caching & PDF Assembly (`crates/pdf-core/src/photo_scan.rs`):**
   - `process_photo_page` is the single code path shared by both `preview_photo_scan` and `photos_to_scan_pdf`: decode (EXIF-upright, alpha composited over white) → `rectify_page` → clockwise quarter-turn rotation (swapping `width_pt` and `height_pt` on odd turns) → either **Scan** mode (`flatten_photo_light` → `scan_clean::clean_page_with_overlays_cancel` with `straighten`, `despeckle`, and `remove_borders` enabled → `write_cleaned_page` Form XObject marked `/RustPDFScanClean`, so Scan Clean will not re-flag cleaned pages and on-demand OCR still recognizes text) or **Photo** mode (quality-88 `/DCTDecode` JPEG via `encode_jpeg_moz`).
   - Because pixels are always re-encoded from decoded RGB buffers into a fresh `lopdf::Document`, no EXIF, GPS, camera make/model, or comment metadata from the original photos can reach the output PDF.
   - `DocumentManager` keeps a metadata-checked LRU `PhotoDecodeCache` bounded to **2 decoded images** and **96 MiB** with a generation counter incremented on `clear()` (evicting before decoding misses so batches of 20+ 12 MP photos never hold more than 2 decoded frames simultaneously, and preventing in-flight decodes started before closing the modal from repopulating memory after clear), cancels superseded preview requests for the same path, runs batch conversion outside `sessions.lock()` with `photo-scan-progress` events and `AtomicBool` cancellation, and opens the finished PDF as an unsaved dirty tab named `Scan yyyy-mm-dd.pdf`.
5. **Interactive Modal & Entry Points (`src/components/PhotoScanModal.tsx`, `src/utils/photoQuad.ts`, `Ribbon.tsx`, `FileBackstage.tsx`, `App.tsx`):**
   - Extends the `.scanclean-*` two-column modal layout, opens from **Pages → Photos to Scan**, **File → Create**, or dropping image files onto the main window (appending if already open, or warning if another dialog is active), and shares a single `IMAGE_FILE_EXTENSIONS` registry in `src/api/pdfApi.ts`.
   - List reordering uses pointer events (5 px drag threshold, top/bottom insertion indicator, edge auto-scroll, and `Esc`/`pointercancel` abort) rather than HTML5 drag-and-drop so it works reliably alongside Tauri WebView2 native file drops; the corner-check reminder acts as a button that cycles to the next unreviewed photo.
   - `src/utils/photoQuad.ts` enforces the same convex non-self-intersecting bounds during corner drags (with a 28 px hit target and diagonally opposite magnifier loupe), edge drags, and `Tab` + arrow-key adjustments, debouncing result previews 250 ms after release, sizing the result sheet to the rendered preview image's `naturalWidth / naturalHeight`, and guarding accidental closure with a discard confirmation when edits or multiple photos are present.

---

## 18. Combining Pages Across Open Tabs (`document_ops.rs`, `CombinePagesStudio.tsx`, `pageGridShared.tsx`)

The **Combine Pages** workflow assembles pages from multiple open PDF sessions into a new unsaved tab without mutating any source document:

1. **Snapshot-First Assembly & Shared-Resource Deduplication (`crates/pdf-core/src/document_ops.rs`, `lib.rs`):**
   - `DocumentManager::combine_pages_to_doc` snapshots every unique open source via `read_snapshot_with_enc` in first-seen page order before releasing `sessions.lock()`, so unsaved in-memory edits are included and other tabs are never blocked during PDF construction.
   - Inside a single `with_pdfium` call, all page indices are validated up front (including the source file name in out-of-range errors, creating no document on failure). Each unique source is imported **exactly once** via a single `FPDF_ImportPagesByIndex` batch call (preserving PDFium's per-call object map so shared embedded fonts and large images are copied once even when pages from multiple sources are interleaved or repeated), `rotate_delta` is added modulo 4 onto each imported page's existing `/Rotate`, and `FPDF_MovePages` rearranges the page tree into the final requested sequence without duplicating resources.
   - **Annotations, Form Fields & Signature Visuals:** Regular annotations survive natively in `/Annots`. When an annotated page is repeated, a targeted `lopdf` pass gives each copy its own `/Annots` array and annotation dictionaries (appearance streams, images and fonts stay shared), so editing one copy never changes another. When any imported page carries a `/Widget` annotation, the same pass flattens `/Parent` field inheritance onto each terminal widget, disambiguates colliding `/T` field names across sources, merges source `/AcroForm /DR` resources (with a `/Helv` fallback) and sets `/NeedAppearances true` when any widget lacks `/AP /N`. Signature widgets (`/FT /Sig`) with `/AP` are converted to visible `/Stamp` annotations (and empty `/Sig` widgets whose visual stamp is already painted into page content are dropped along with unreferenced `/Type /Sig` dictionaries) so signature appearances remain visible without triggering broken-signature warnings on the new file.
   - **Encryption & Opening:** Protection from the first encrypted source in page order (if any) is captured with `security::extract_protection` and re-applied with `security::maybe_reapply_protection`. The output opens via `open_detached_bytes` as an unsaved dirty tab with the UI-supplied filename (`Combined yyyy-mm-dd.pdf` / `Ghép yyyy-mm-dd.pdf`), and `DocInfo` exposes `is_encrypted` so the dialog can display the password-inheritance notice accurately.
2. **Shared Page-Grid Primitives & Eviction-Safe Virtualized UI (`pageGridShared.tsx`, `CombinePagesStudio.tsx`, `renderCache.ts`):**
   - `src/components/pageGridShared.tsx` extracts the page card shell (`PageCardShell`), floating multi-card drag ghost (`PageDragGhost`), drop-target hit solver (`computeGridDropHit`), reorder helper (`reorderItemsByUid`), and edge auto-scroll (`stepAutoScroll`) shared by both `OrganizeStudio` and `CombinePagesStudio`.
   - `CombinePagesStudio` (`modal === "combine_pages"`) uses pointer events (8 px drag threshold, `Esc` drag cancellation) rather than HTML5 drag-and-drop, virtualizes each expanded source tab's thumbnail grid for smooth scrolling on 500-page PDFs, and subscribes to `onThumbCacheEvict` in `src/api/renderCache.ts` (plus image `onError` recovery and LRU touching of visible right-pane cards) so thumbnails evicted from the 160-entry cache never render as broken images when scrolling back or collapsing/expanding groups.
