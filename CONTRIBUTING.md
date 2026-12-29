# Contributing to RustPDF

Thank you for your interest in contributing to **RustPDF**! This guide covers local environment setup, build and test commands, architectural conventions, and the pull request workflow.

---

## 1. Prerequisites (Windows 10/11 x64)

Make sure the following toolchains are installed before cloning and building:

| Tool | Minimum Version | Notes |
| :--- | :--- | :--- |
| **Rust** (`rustup`) | Stable (`x86_64-pc-windows-msvc`) | Install via [rustup.rs](https://rustup.rs) |
| **Node.js** | 20+ | LTS recommended |
| **pnpm** | 9+ | `corepack enable` or `npm install -g pnpm` |
| **Visual Studio 2022 C++ Build Tools** | 17.x | Select the **"Desktop development with C++"** workload (provides MSVC `link.exe` and Windows SDK) |
| **Microsoft Edge WebView2 Runtime** | Preinstalled on Windows 11 | Required at runtime by Tauri v2 and for headless E2E tests |

> **Note on MSVC `link.exe`:** On Windows machines where VS 2022 Build Tools is not on the default system `PATH`, run Cargo commands from **x64 Native Tools Command Prompt for VS 2022** or load `vcvars64.bat` first:
> ```bat
> call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat"
> ```
> The release script `scripts/build-release.ps1` discovers and imports the VS 2022 environment automatically.

---

## 2. Initial Setup

1. **Clone the repository** and enter the workspace root:
   ```powershell
   git clone https://github.com/twan507/rustpdf.git
   cd rustpdf
   ```
2. **Download the Google PDFium & bundled Tesseract 5.5 OCR runtimes** (`resources/bin/pdfium.dll`, `tesseract55.dll`, `leptonica-1.87.0.dll`, and `resources/tessdata/{vie,eng}.traineddata`):
   ```powershell
   pwsh -NoProfile -ExecutionPolicy Bypass -File scripts/fetch-pdfium.ps1
   pwsh -NoProfile -ExecutionPolicy Bypass -File scripts/fetch-ocr.ps1
   ```
3. **Install frontend dependencies:**
   ```powershell
   pnpm install
   ```

---

## 3. Running & Building

### Development Mode (Hot Reload)
Starts the Vite dev server (`http://localhost:1420`) and launches the native Tauri desktop app:
```powershell
pnpm tauri dev
```

### One-Command Production Release Build
Compiles the Windows Explorer Shell Extension COM DLL (`rustpdf_shell_preview.dll`), fetches PDFium + Tesseract OCR if missing, bundles the frontend, compiles the Rust backend in release mode, and generates the standalone NSIS installer (`target/release/bundle/nsis/RustPDF_1.0.4_x64-setup.exe`):
```powershell
pwsh -NoProfile -ExecutionPolicy Bypass -File scripts/build-release.ps1
```

---

## 4. Running Tests & Quality Checks

Before opening a pull request, ensure all three verification layers pass cleanly:

### 1. Frontend Type-Check & Production Bundle
```powershell
pnpm exec tsc --noEmit
pnpm run build
```

### 2. Rust Workspace Unit & Integration Tests
Covers all 3 crates (`pdf-core`, `rustpdf_lib`, `rustpdf-shell-preview`):
```powershell
pnpm run test:rust
```

### 3. End-to-End UI & Feature Verification (40 Suites)
Runs the headless Microsoft Edge CDP E2E test harness against the live Vite bundle and mock IPC contract:
```powershell
pnpm run test:e2e
# The same suites side by side in several browsers
pnpm run test:e2e:parallel
```
Expected result: **all 40 suites passed** with **0 uncaught JS exceptions**.

### Disk Space & Build Cache Hygiene
`pnpm run test:rust`, the end-to-end tests and `scripts/build-release.ps1` remove obsolete Cargo build variants from `target/`, so it does not grow without limit. Run `pnpm run sweep:target` to do it by hand (or `node scripts/target-sweep.cjs --dry-run` to preview). On Windows, measure directory sizes with PowerShell (`Get-ChildItem ... | Measure-Object Length -Sum`) rather than Git Bash `du` so NTFS access times remain accurate. See **[`AGENTS.md`](AGENTS.md)** for full build cache and worktree cleanup conventions.

---

## 5. Engineering & Code Conventions

### Strict Internationalization (i18n) Rule
RustPDF is 100% bilingual (**English** and **Vietnamese**).
- **ALL** user-visible UI labels, button captions, tooltips, modal text, and toast messages **MUST** be defined in **`src/i18n/vi.ts`** under both `vi` and `en` dictionaries.
- **0 hardcoded UI strings or Vietnamese diacritics** are permitted in `src/**/*.tsx`.
- Switching language at runtime must never leak untranslated strings across locales.

### Core Architecture Invariants
- **Pure Rust + PDFium Core:** Never introduce JavaScript PDF engines (`PDF.js`, `pdf-lib`, WASM PDF renderers) or external runtime dependencies (Python, .NET) for PDF parsing, rendering, or editing.
- **True Content Editing Only:** Text editing must replace or remove genuine `FPDF_PAGEOBJ_TEXT` objects with CID TrueType Unicode fonts—never draw whiteout rectangles over existing text.
- **Thread-Safe FFI & Async IPC:** Every PDFium call must run inside `PDFIUM_LOCK` (`with_pdfium` or `with_cached_doc`), heavy Tauri commands must run via `tauri::async_runtime::spawn_blocking`, and raster encoding (PNG/JPEG) must happen **after** releasing `PDFIUM_LOCK`.
- **Rotation-Safe Geometry:** Always convert between UI normalized coordinates and PDF user-space points through `PageGeometry` (`crates/pdf-core/src/coords.rs`) so features work identically on `0°`, `90°`, `180°`, and `270°` rotated pages and offset `CropBox` layouts.
- **Undo/Redo Compatibility:** Every document-mutating command must push a snapshot to `DocSession` so `Ctrl+Z` / `Ctrl+Y` remain consistent.

---

## 6. Pull Request Guidelines

1. **Branch from `main`** using a descriptive name (e.g., `feat/acroform-fields`, `fix/rotated-cropbox-handle`).
2. **Keep PRs focused:** Separate refactors from feature additions where practical.
3. **Add tests for new capabilities:**
   - Core PDF features → add Rust unit tests in `crates/pdf-core/src/tests.rs`.
   - Frontend workflows → add a suite in `scripts/e2e-full.mjs`.
4. **Update documentation:** If you add a new crate, IPC pattern, or user-facing shortcut, update `docs/ARCHITECTURE.md`, `README.md`, and `README.vi.md`.
5. **Release notes:** Record the technical change in `CHANGELOG.md`. If people who use the app will notice it, also add a short plain line in English and Vietnamese to the current version in `src/release-notes.ts`, which **File → Updates → What's new** shows (`pnpm run test:notes` checks both files).
6. **Verify CI cleanliness:** Confirm `tsc`, `vite build`, `cargo test --workspace`, `pnpm run test:e2e`, and zero hardcoded UI strings in `.tsx` before requesting review.
6. **Follow community standards:** Please review our [Code of Conduct](CODE_OF_CONDUCT.md), [Security Policy](SECURITY.md), and use the built-in Issue and Pull Request templates when opening discussions or submissions.
