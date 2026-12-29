# Changelog

All notable changes to **RustPDF** are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

---

## [Unreleased]

### Added
- **Combine Pages across open tabs (`crates/pdf-core/src/document_ops.rs`, `lib.rs`, `src-tauri/src/commands.rs`, `src/components/CombinePagesStudio.tsx`, `pageGridShared.tsx`):** Pick, repeat, rotate, and interleave pages from any open PDF tabs into a new unsaved tab (`Combined yyyy-mm-dd.pdf` / `Ghép yyyy-mm-dd.pdf`) without modifying the source tabs. Accessible from **Merge & Split → Combine Pages** (always enabled, even before opening a file), right-clicking a PDF tab (**Combine pages with other tabs**), or **File → Create → Combine Pages**. Supports double-clicking, a hover/keyboard-focus `+` button, multi-group `Ctrl`/`Shift` selection with **Add N pages**, **Add whole file**, and pointer-event drag-and-drop with insertion indicators, auto-scroll, and `Esc` drag cancellation. Imports each unique source once via `FPDF_ImportPagesByIndex` and reorders via `FPDF_MovePages` so shared embedded fonts and images are not duplicated across interleaved pages; preserves unsaved edits, annotations, filled form fields, visual signature appearances, and password protection from the first protected source in page order. Uses virtualized left-pane groups and eviction-aware `renderCache` thumbnail loading for smooth scrolling on 500-page documents, and shares page-card, drop-hit, reorder, drag-ghost, and auto-scroll logic with **Organize Studio**.
- **Photos to Scan (`crates/pdf-core/src/photo_scan.rs`, `photo_rectify.rs`, `photo_light.rs`, `src/components/PhotoScanModal.tsx`, `src/utils/photoQuad.ts`):** Turn phone photos of paper documents into clean, scan-like PDFs opened directly as an unsaved tab (`Scan yyyy-mm-dd.pdf`). Accessible from **Home → Photos to Scan** (always enabled, even before opening a file), **File → Create → Photos to Scan**, or by dropping image files directly onto the main window (mixed PDF and image drops open the PDFs normally while adding the photos to the dialog). Supports automatic four-corner paper detection with a **Check corners** indicator and clickable review-jump reminder when confidence is low, interactive corner and edge dragging with a non-overlapping magnifier loupe and keyboard nudging (`Tab` + arrow keys, `Shift` for larger steps), clockwise/counter-clockwise rotation, list reordering (pointer drag and `Alt + Up/Down`), **Like a scan** (illumination flattening plus 600 dpi text + colour stamp preservation) or **Keep the photo** (quality-88 JPEG) output modes, live debounced previews backed by the exact same processing pipeline as final PDF creation, cancellation with progress reporting, bounded generation-guarded 2-image decode caching, and complete stripping of EXIF, GPS, and camera metadata.

- **What's new (`src/components/WhatsNew.tsx`, `src/release-notes.ts`, `src/components/UpdateUi.tsx`):** **File → Updates → What's new** lists the changes of each version in short, plain lines, in the language of the app and without a connection. The newest version is open, and the one in use is marked.

### Changed
- **Merge Files (`src/components/MergeFilesStudio.tsx`, `src/utils/fileOrder.ts`, `crates/pdf-core/src/document_ops.rs`, `lib.rs`, `src-tauri/src/commands.rs`):** The merge window is new. Every file shows its first page and page count, and the list can be rearranged by dragging, with the up and down buttons, with `Alt+↑/↓`, or sorted by name. Files can also be dropped in or taken from open tabs, protected files ask for their password in place, and the result opens in a new unsaved tab instead of going straight to disk.
- **Ribbon (`src/components/Ribbon.tsx`, `RibbonGroup.tsx`, `RibbonIcon.tsx`, `src/markdown/MarkdownRibbon.tsx`, `src/styles/app.css`):** Redrawn with its own two-tone icons, large buttons for the main tools and small stacked ones for the rest, two-line names, and the Segoe UI font on every button. Tools are grouped by purpose with a thin line between groups. **Layout** became **Merge & Split**, holding Merge Files, Combine Pages, Split, N-Up, Booklet and Compress; page numbers and watermark moved to **Pages**; the scan tools share one group on **Home**. Buttons that repeated a status bar control or a tool on another tab are gone. When the window is narrow, buttons shrink to icons with their name in a tooltip instead of running off the edge.
- **Faster pages, less memory (`crates/pdf-core/src/render.rs`, `src-tauri/src/commands.rs`, `src/App.tsx`):** Rendered pages reach the window losslessly packed instead of as raw pixels, and the Markdown editor loads only when a Markdown file is opened.
- **Less memory for large PDFs (`crates/pdf-core/src/lib.rs`, `pdfium_ffi.rs`):** Opening, editing, undoing, splitting, exporting and signing work on the bytes already in memory instead of a second copy of the file, and the document and its undo steps no longer hold on to unused buffer space.
- **End-to-end tests side by side (`scripts/e2e-full.mjs`, `scripts/e2e-parallel.mjs`):** `pnpm run test:e2e:parallel` runs the suites in several browsers at once.
- **Tests clean up after themselves (`scripts/edge-profile.mjs`, `e2e-full.mjs`, `e2e-parallel.mjs`, `src-tauri/src/test_dir.rs`, `updater.rs`):** The end-to-end tests wait for every Edge process to end before deleting its profile, name the folder when that fails, and first remove profiles older than a day that interrupted runs left behind. Edge no longer downloads extensions and components into each profile. The updater tests delete their folders in `%TEMP%`.
- **Build output stays small (`scripts/target-sweep.cjs`, `edge-profile.mjs`, `build-release.ps1`, `package.json`):** The Rust tests (`pnpm run test:rust`), the end-to-end tests and the release build now remove Cargo output that is no longer used, and keep `target/` below 10 GB where possible. Debug builds carry no debug info; `--profile debugging` brings it back.

### Fixed
- **Leftover window records (`src-tauri/src/window_ipc.rs`):** Small files that windows ended by a crash left in `%TEMP%\rustpdf-windows` are removed when the app starts.
- **"Apply to all pages" (`src/components/ToolModals.tsx`):** A tick left in Resize Page no longer carries over to Split Page, which could split the whole file by surprise. The same goes for OCR.
- **Inserted images (`src/App.tsx`):** A new image comes selected, like a new shape, ready to be moved, resized or deleted.
- **Ctrl+F (`src/App.tsx`):** The shortcut now goes to the search box and selects what is in it.
- **OCR of highlighted text (`crates/pdf-core/src/ocr.rs`):** Lines on yellow, green or pink highlighter and in brightly coloured table cells were left out. They are now read and put in their place; pages without such colours are read exactly as before.
- **OCR on sparse pages (`crates/pdf-core/src/ocr.rs`):** A page with little text, such as a cover with a large number or a coloured band, could come back empty. It is now read a second time without looking for columns and paragraphs.
- **Text below a large heading or number (`crates/pdf-core/src/text_flow.rs`):** Copied and exported text no longer runs the next line into the heading and drops the spaces between its words.
- **Merge order and content (`src/components/MergeFilesStudio.tsx`, `src/App.tsx`, `crates/pdf-core/src/lib.rs`, `document_ops.rs`):** Files picked or dropped together are added in name order, with `2` before `10`, rather than in the order Windows hands them over. Merging a file that is open in a tab now includes its unsaved changes, form fields stay fillable, and a file that cannot be read is named in the message.
- **Several files opened at once (`src/App.tsx`, `src/components/PhotoScanModal.tsx`):** Tabs and photos now follow the file names instead of whichever file finished loading first.
- **Phone photos rotated on their side (`crates/pdf-core/src/image_decode.rs`):** Photos and images carrying an EXIF Orientation tag (1 through 8) now stand upright when previewed as thumbnails or placed into a PDF, without double-rotating AVIF or HEIC files.
- **Image pages recognized by Scan Clean (`crates/pdf-core/src/image_decode.rs`, `organize.rs`, `objects.rs`):** Opaque images inserted, replaced, or merged into a PDF no longer carry an unused soft mask (`/SMask`), so Scan Clean detects and cleans pages created from JPEG, PNG, and WebP images while transparent images such as PNG stamps stay see-through.
- **Smaller PDFs from JPEG and lossy images (`crates/pdf-core/src/image_decode.rs`, `organize.rs`, `objects.rs`):** Upright 8-bit grayscale and 3-channel JPEGs are now embedded directly as `/DCTDecode` streams instead of being re-compressed with Flate, stripping EXIF, GPS, XMP, embedded thumbnails, comments, and trailing post-EOI data first while preserving colour profiles and Adobe markers. Oriented JPEGs (EXIF 2–8) and opaque lossy sources (HEIC, AVIF, lossy WebP) are encoded at JPEG quality 92, while CMYK/uncertain JPEGs and lossless formats keep their decoded pixel values.

---

## [1.0.4] - 2026-12-24

### Added
- **Add Page, Delete Page, and Delete Blank Pages (`crates/pdf-core/src/organize.rs`, `blank_pages.rs`, `src/components/Ribbon.tsx`, `BlankPagesModal.tsx`):** The **Pages** tab now includes **Add Page** (inserting a blank page after or before the current page matching its visible size and orientation), **Delete Page** (removing the current page in one click, undoable with Ctrl+Z), and **Delete Blank Pages**. Page additions and deletions modify the document in place so bookmarks, form fields, document metadata, and password protection stay intact. Blank page detection excludes pages with visible text, annotations (other than links and popups), form fields, or signatures, compares scanned pages against local paper tone and colour to ignore dust, punch holes, and edge shadows, and shows certain blank pages (pre-checked) alongside nearly blank pages (unchecked for review) in a two-column preview dialog that deletes the chosen pages in one undo step. Every page in the preview has its own **Delete** button for removing just that page.
- **Direct text selection and copying from images (`crates/pdf-core/src/ocr.rs`, `text_flow.rs`, `render.rs`, `lib.rs`, `src-tauri/src/commands.rs`, `src/components/PageCanvas.tsx`, `src/utils/busy.ts`):** In **Select**, **Highlight**, and **Underline** modes, pausing briefly on a scanned page or a page containing embedded images recognizes text in the background and makes it directly selectable and copyable (including drag selection, double-click word, triple-click paragraph, `Ctrl+A`, `Ctrl+C`, highlight, and underline) without modifying the PDF or marking it unsaved. Existing page text and previously embedded invisible OCR layers (`3 Tr`) stay untouched, tiny icons below 40 pt are skipped, and starting a drag before recognition finishes shows a small bottom-edge reading status label and applies the selection once ready. Lines of coloured text that the first reading misses, such as pale blue links in a slightly blurred screenshot, are cut out and read again on their own.

### Changed
- **Start screen (`src/App.tsx`, `src/styles/app.css`, `src/i18n/vi.ts`):** Three plain buttons, **Open**, **New PDF** and **New Markdown**, above the recent files. The **Quick Tools** cards are gone; every tool stays on the ribbon and **Merge PDF** under **File → Create**.
- **Image-page notice in Edit Text and Split Text (`src/components/PageCanvas.tsx`, `src/i18n/vi.ts`, `src/App.tsx`, `src/styles/app.css`):** Replaced the **Quick OCR** button on the image-page notice with a short message and a **Select text to copy** button that switches directly to **Select** mode (**Quick OCR** remains available on the ribbon). **Reflow Reader** now shows its own message when a page has no reflowable text paragraphs.
- **Smaller development builds (`Cargo.toml`, `crates/shell-preview/Cargo.toml`, `scripts/target-sweep.cjs`, `AGENTS.md`):** Debug and test builds keep line numbers for RustPDF's own crates only, the unused direct dependency `windows-implement` is gone, and the `target/` sweep removes variants last used more than one day before the most recent build. Release builds and the installer are unchanged.

- **Questions when closing files (`src/components/CloseDialogs.tsx`, `src/App.tsx`):** The save question names each file on one line and lists its answers in the usual Windows order: Save, Don't Save, Cancel. Closing the window with several open tabs now always asks about the tabs first, also when some have unsaved changes, so **Always close all tabs without asking** is offered there too. Ticking it takes effect when the tabs are closed; right-clicking a tab shows it and turns it off again. The question about unsaved changes always stays.

- **Side panels (`src/App.tsx`, `src/components/LeftSidebar.tsx`, `src/styles/app.css`):** The properties panel on the right no longer opens by itself when an object is selected or an editing, comment or measuring tool is chosen; its buttons in the title bar and the status bar open it, and so does a search with results. Crop and Redact are applied from it, so they bring it up and put it away afterwards. The left panel starts at its narrowest width.

- **Quiet automatic updates (`src-tauri/src/update_service.rs`, `updater.rs`, `update_state.rs`, `update_prompt.rs`, `idle.rs`, `src/components/useQuietInstall.ts`, `useHandoff.ts`, `UpdateUi.tsx`):** When installed in `Program Files` with automatic updates enabled, verified releases now install quietly when RustPDF is closed or while the machine is idle (screen locked or 15 minutes without input, not fullscreen or presenting) and no open window has unfinished work or undo history. Quietly installed updates switch open windows only while idle and show a one-time status-bar notice on the next input. Failed automatic installs roll back silently and wait 24 hours before retrying the same version. Update reminders and the status-bar update pill now wait 7 days (snoozing for 7 days even if newer non-urgent releases arrive), while urgent releases (`urgent_before`) remind immediately with a 1-day snooze. Turning off update reminders suppresses all reminder windows, including urgent ones, while automatic installs remain controlled by **Download and install new versions automatically** in **File → Updates**; choosing **Update now** still installs immediately. An administrator-only `%ProgramData%\RustPDF\kenh-thu` file enables checking `status-thu.json` alongside `status.json` for pre-release testing.

### Fixed
- **No start page before a file (`src/App.tsx`, `src-tauri/src/lib.rs`, `handoff.rs`):** Opening a file from Explorer flashed an empty window and then the start page before the file. The window now appears with the file already in it, or after 1.5 seconds without the start page when a file takes longer.
- **Notices over dialogs (`src/styles/app.css`):** A notice shown while a dialog is open covered its main button for three seconds, so clicks did nothing. It now appears at the bottom left and never catches clicks.
- **Repeated notices (`src/App.tsx`):** When the same notice came up twice in a row, for example after deleting two pages, the second one vanished early.
- **OCR button on image pages (`src/styles/app.css`):** The **Quick OCR** button on the notice shown over image pages in **Edit Text** did nothing, because clicks went through the notice to the page.
- **Page buttons in Print and Scan Clean (`src/components/ScanCleanModal.tsx`, `src/styles/app.css`):** The previous and next page buttons are dimmed at the first and last page, like the ones in the status bar, and the two in Scan Clean have tooltips.

---

## [1.0.3] - 2026-12-23

### Added
- **Split Text and joining text blocks (`src/components/TextCutLayer.tsx`, `src/utils/textCuts.ts`, `src/components/PageCanvas.tsx`, `crates/pdf-core/src/reflow.rs`):** The new **Split Text** button in the **Edit** tab shows a cut line under the pointer: horizontal between two lines, vertical between two characters of a line. Each click splits the block there, and the mode stays on for the next cut. In **Edit Text** and **Edit Paragraphs**, hovering between two lines of a text block shows a dashed cut line; clicking it splits the block there. Splitting at the cursor also works inside a single line. Splitting and joining no longer move or redraw any text, and the result is stored in the PDF, so it is still there after saving and reopening.

### Changed
- **Shared update reminder window (`update.html`, `src/styles/cua-so.css`, `src/update-prompt.tsx`, `src-tauri/src/update_prompt.rs`):** Adopted the shared 380 × 188 update reminder layout with native Windows 11 border and shadow, RustPDF brand header (`#cf4322`), Escape shortcut handling, and a dedicated message when reopening the app fails.

### Fixed
- **No reminder window for checks you start yourself (`src-tauri/src/update_prompt.rs`, `src-tauri/src/updater.rs`):** Choosing **Check for updates** no longer opens the update reminder on top of the answer already on screen, in any RustPDF window. A reminder that is open closes, and the version found is put off for a day. Automatic checks remind as before.
- **Text editing keeps the rest of the page intact (`crates/pdf-core/src/reflow.rs`, `text_spacing.rs`, `text_edit.rs`, `fonts.rs`, `src/components/InlineTextOverlay.tsx`):** Only the lines you change are redrawn. A single line stays a single line instead of breaking in two, hyphens no longer turn into empty boxes, digits drawn slightly apart are no longer separated by a space, and characters missing from the font are drawn with one that has them. Letter spacing of every untouched line (Word and Excel exports) is preserved after any edit on the page. Applying without changes leaves the page as it is.
- **Typed characters no longer turn into empty boxes (`crates/pdf-core/src/draw_font.rs`, `fonts.rs`, `text_edit.rs`, `reflow.rs`, `objects.rs`, `document_ops.rs`, `annotations.rs`, `signing.rs`):** Hyphens in Calibri, digits in some older fonts and characters the font lacks, such as `✓`, are drawn correctly wherever RustPDF writes text: editing and adding text, text in shapes, page numbers, watermarks, measurement labels and signature stamps. A character missing from the chosen font is taken from another installed font.
- **Text written by RustPDF can be searched and copied exactly (`crates/pdf-core/src/draw_font.rs`, `fonts.rs`, `ocr.rs`):** Hyphens, semicolons and brackets were stored as look-alike characters, so searching edited or recognised text for a number such as `441/QĐ-QLĐT` found nothing. The recognised text layer also embeds its font once instead of once per page.
- **Searching for document numbers (`crates/pdf-core/src/search.rs`):** Find treats every kind of dash alike, including in files made with earlier versions, and finds a number that continues after a hyphen on the next line.
- **Protected PDFs keep their letter spacing when edited (`crates/pdf-core/src/text_spacing.rs`, `lib.rs`):** Editing one line of a password-protected file no longer shifts the letters of the other lines.
- **Text blocks follow real paragraphs (`crates/pdf-core/src/reflow.rs`):** Lines are grouped only when the text runs on from one to the next, so letterheads, titles and signature lines are separate blocks from the start.
- **Install the latest release on "Update now" (`src-tauri/src/update_service.rs`, `src-tauri/src/updater.rs`, `src/components/UpdateUi.tsx`, `src/update-prompt.tsx`):** Choosing **Update now** now checks the download site (within a 2-minute total limit) and installs the newest release in one step instead of an older cached installer, falling back to the cached file on network or download errors. This takes effect from the update after this release, because the running build performs the install.
- **Scan Clean paper-edge cropping (`crates/pdf-core/src/scan_clean.rs`):** Exposed scanner backing along skewed or multi-layer page edges, as well as thin 1–2 px dark or slightly tinted sensor edge lines that would otherwise rotate inward as streaks during deskew, are detected with robust line fitting and replaced with nearby paper colour before background estimation, while keeping printed edge bands, frames, full-bleed photos, signatures, and on-paper stamp portions intact.
- **Scan Clean light grey boxes (`crates/pdf-core/src/scan_clean.rs`):** Straight-edged light halftone grey boxes are kept uniformly shaded in the background layer with crisp 600 dpi text above, while soft stains without straight edges still whiten.
- **Scan Clean thin halftone rules (`crates/pdf-core/src/scan_clean.rs`):** Broken 1–2 px printed halftone divider rules are restored as continuous, evenly dark lines with exact endpoints, without joining dotted form leaders, intentional dashed lines, or text.

---

## [1.0.2] - 2026-12-23

### Added
- **Photo pages are left out of Scan Clean (`crates/pdf-core/src/scan_clean.rs`, `src/components/ScanCleanModal.tsx`):** When cleaning every scanned page, full-page photos and coloured covers are skipped and named in the dialog. They can still be cleaned one page at a time.
- **Text copy tests (`scripts/test-pdf-text-copy.mjs`):** `node --test scripts/test-pdf-text-copy.mjs` checks text selection and copying, including a point-by-point comparison with the 1.0.1 behaviour.

### Changed
- **Edits on signed PDFs are appended (`crates/pdf-core/src/signing.rs`, `lib.rs`):** Annotations, metadata changes and further signatures keep every signed revision byte for byte, so earlier signatures stay valid and the signed revision can still be restored. Compression and redaction still rewrite the file.
- **Files are saved safely (`crates/pdf-core/src/atomic_io.rs`):** PDFs and image, text and HTML exports are written to a temporary file beside the target and swapped in, so a full disk or a power cut no longer destroys the original. Network drives and files held open by other programs fall back to a direct write. Saves of the same document run one after another.
- **Protected PDFs keep their protection (`crates/pdf-core/src/security.rs`, `lib.rs`):** Passwords, permissions and cipher now survive scan cleaning, metadata edits, compression, page operations, splitting, extracting, N-up, booklets, redaction and signing. Operations that cannot keep the protection report an error and leave the document unchanged. Undo and redo restore the password of each step.

### Fixed
- **Scan Clean removed real content (`crates/pdf-core/src/scan_clean.rs`):** Text and tables on grey or noisy paper, handwriting on ruled paper, stamps and drawing frames touching the page edge, dark title bands and light pencil notes are no longer erased. Colour boxes, charts, highlighter and embedded photos keep their colours.
- **Scan Clean straightening (`crates/pdf-core/src/scan_clean.rs`):** Pages with black scanner borders are straightened. Pages that already carry text, annotations, form fields or drawings are cleaned without being moved, and the dialog says so. Straight pages, charts and drawings are no longer bent. Extremely long or wide images no longer crash.
- **Redaction left content in the file (`crates/pdf-core/src/redact.rs`):** Rotated, skewed, masked and clipped images are scrubbed in the right place. Redaction now works on scan-cleaned pages, and also removes annotations, form fields, page thumbnails, hidden accessibility text and unused resources under the marked area. Images shared with other pages are not affected. If content cannot be removed, the page is left unchanged and an error is shown.
- **Digital signatures (`crates/pdf-core/src/signing.rs`):** Signing a second time no longer invalidates the first signature, a first signature keeps existing form fields, and stamps stand upright on rotated pages. Verification also checks that the signed range matches the signature and detects content added over existing text.
- **Copying and exporting text (`crates/pdf-core/src/text_flow.rs`, `render.rs`, `src/utils/pdfTextCopy.ts`):** Text rotated by 90° or 270° stays on one line, single-character columns stay on separate lines, and characters such as `𝑥` or emoji are copied correctly.
- **Recognised text layer (`crates/pdf-core/src/ocr.rs`):** On slightly skewed scans the text layer follows the printed lines, while straight pages stay level. OCR search also works on scan-cleaned pages.
- **Passwords in temporary files (`src-tauri/src/commands.rs`, `handoff.rs`):** Temporary files used to move a protected tab to another window are removed after failures and swept at startup.
- **Document details error (`src/components/ToolModals.tsx`):** A failed change of document details now shows its own message instead of the general one.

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
