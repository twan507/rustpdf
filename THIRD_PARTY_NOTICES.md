# Third-Party Notices

RustPDF incorporates or dynamically links against the following open-source software components. Each component remains the property of its respective copyright holders and is governed by its respective license terms.

---

## Summary of Components

| Component | Purpose | License | Project / Distribution |
| :--- | :--- | :--- | :--- |
| **Google PDFium** (`pdfium.dll`) | Native PDF parsing, rendering, editing, annotations, and serialization | Apache-2.0 / BSD-3-Clause | [pdfium.googlesource.com](https://pdfium.googlesource.com/pdfium/) · Prebuilt binaries via [bblanchon/pdfium-binaries](https://github.com/bblanchon/pdfium-binaries) |
| **Tesseract OCR 5.5 & Leptonica** (`tesseract55.dll`, `leptonica-1.87.0.dll`, `tessdata_fast`) | Bundled offline Vietnamese & English OCR text recognition | Apache-2.0 / BSD-2-Clause | [github.com/tesseract-ocr/tesseract](https://github.com/tesseract-ocr/tesseract) · [tessdata_fast](https://github.com/tesseract-ocr/tessdata_fast) |
| **`av1oxide`** | Pure-Rust AVIF / AV1 image decoder (`#avif`, grid, alpha, 8/10/12-bit, zero NASM) | BSD-2-Clause | [github.com/hakantr/av1oxide](https://github.com/hakantr/av1oxide) |
| **`mozjpeg-rs`** | SIMD-accelerated Baseline + Trellis JPEG encoding for target-size compression | BSD-3-Clause | [github.com/imazen/mozjpeg-rs](https://github.com/imazen/mozjpeg-rs) |
| **`fax`** | Pure-Rust CCITT Group 4 1-bit bi-level scan compression | MIT | [github.com/pdf-rs/fax](https://github.com/pdf-rs/fax) |
| **`zopfli`** | High-density Deflate compression for non-image PDF streams | Apache-2.0 | [github.com/zopfli-rs/zopfli](https://github.com/zopfli-rs/zopfli) |
| **`rayon` / `flate2` / `sha2`** | Parallel target-size search, Deflate decoding/encoding, and SHA-256 XObject deduplication | MIT / Apache-2.0 | [rayon-rs/rayon](https://github.com/rayon-rs/rayon) · [rust-lang/flate2-rs](https://github.com/rust-lang/flate2-rs) · [RustCrypto/hashes](https://github.com/RustCrypto/hashes) |
| **Tauri v2** (`tauri`, `@tauri-apps/api`, `tauri-plugin-dialog`) | Lightweight native desktop shell, WebView2 integration, binary IPC, and NSIS bundling | MIT / Apache-2.0 | [tauri.app](https://tauri.app) |
| **`lopdf`** | Pure-Rust PDF object-tree structural compression, metadata, AES-128 encryption, and PKCS#7 signature container assembly | MIT | [github.com/J-F-Liu/lopdf](https://github.com/J-F-Liu/lopdf) |
| **Microsoft `windows-rs`** (`windows`, `windows-core`, `windows-implement`) | Win32 GDI/Winspool printing, DWM titlebar theming, WinRT `Windows.Media.Ocr` & WIC, and Windows Explorer COM Shell Extensions | MIT / Apache-2.0 | [github.com/microsoft/windows-rs](https://github.com/microsoft/windows-rs) |
| **`libloading`** | Safe runtime dynamic library loading (`pdfium.dll` and `tesseract55.dll` FFI bindings) | ISC | [github.com/nagisa/rust_libloading](https://github.com/nagisa/rust_libloading) |
| **`image`** | Fast PNG, JPEG, WebP, BMP, GIF, TIFF, ICO, TGA, PNM, and QOI decoding/encoding | MIT / Apache-2.0 | [github.com/image-rs/image](https://github.com/image-rs/image) |
| **React** (`react`, `react-dom`) | Declarative desktop UI component layer | MIT | [react.dev](https://react.dev) |
| **Vite** (`vite`, `@vitejs/plugin-react`) | Frontend build toolchain and dev server | MIT | [vite.dev](https://vite.dev) |
| **TypeScript** (`typescript`) | Static type system for the frontend UI and IPC bindings | Apache-2.0 | [typescriptlang.org](https://www.typescriptlang.org) |
| **CodeMirror 6** (`codemirror`, `@codemirror/*`) | Native Markdown source editor with syntax highlighting and synchronized scroll | MIT | [codemirror.net](https://codemirror.net) |
| **`markdown-it`** | CommonMark / GFM Markdown parser for Reader & Split preview | MIT | [github.com/markdown-it/markdown-it](https://github.com/markdown-it/markdown-it) |
| **DOMPurify** (`dompurify`) | XSS sanitization of rendered Markdown HTML | MPL-2.0 / Apache-2.0 | [github.com/cure53/DOMPurify](https://github.com/cure53/DOMPurify) |
| **KaTeX** (`katex`) | Fast LaTeX math typesetting in Markdown preview & PDF export | MIT | [katex.org](https://katex.org) |
| **Mermaid** (`mermaid`) | Flowcharts, sequence, state, class, and ER diagrams in Markdown | MIT | [mermaid.js.org](https://mermaid.js.org) |
| **`highlight.js`** (`highlight.js`) | Code block syntax highlighting across languages in Markdown | BSD-3-Clause | [highlightjs.org](https://highlightjs.org) |
| **Lucide Icons** (`lucide-react`) | Crisp vector icon set for the ribbon, backstage, and inspectors | ISC | [lucide.dev](https://lucide.dev) |

Additional Rust ecosystem crates (`serde`, `serde_json`, `thiserror`, `uuid`, `rand`) are dual-licensed under **MIT / Apache-2.0**.

---

## Detailed Notices

### Google PDFium & Prebuilt Binaries

- **Upstream Engine:** Google PDFium — licensed under the **Apache License 2.0** and **BSD-3-Clause License** (with bundled sub-components such as FreeType, OpenJPEG, Little CMS, and Agg governed by their own permissive licenses).
- **Binary Distribution:** Windows x64 `pdfium.dll` is fetched at build time from [https://github.com/bblanchon/pdfium-binaries](https://github.com/bblanchon/pdfium-binaries) (`Copyright 2014-2025 Benoit Blanchon`, packaging scripts under the MIT License).
- **Local License File:** After running `pwsh scripts/fetch-pdfium.ps1`, the bundled archive license notice is placed at `resources/bin/PDFIUM_LICENSE` alongside `resources/bin/pdfium.dll`.

### Tesseract OCR 5.5, Leptonica & `tessdata_fast`

- **Tesseract OCR:** Licensed under the **Apache License, Version 2.0**.
- **Leptonica:** Licensed under the **BSD-2-Clause License**.
- **Language Models (`vie.traineddata`, `eng.traineddata`):** Fetched from [https://github.com/tesseract-ocr/tessdata_fast](https://github.com/tesseract-ocr/tessdata_fast), licensed under the **Apache License, Version 2.0**.

### `av1oxide`

- Pure-Rust AV1 & AVIF decoder licensed under the **BSD-2-Clause License**.

### Tauri v2

- Copyright (c) Tauri Programme within The Commons Conservancy.
- Dual-licensed under the **MIT License** or **Apache License, Version 2.0**, at your option.

### `lopdf`

- Copyright (c) 2016 Junfeng Liu and contributors.
- Licensed under the **MIT License**.

### Microsoft `windows-rs`

- Copyright (c) Microsoft Corporation.
- Dual-licensed under the **MIT License** or **Apache License, Version 2.0**.

### `libloading`

- Copyright (c) 2015, Simonas Kazlauskas.
- Licensed under the **ISC License**.

### `image`

- Copyright (c) The image-rs Developers.
- Dual-licensed under the **MIT License** or **Apache License, Version 2.0**.

### React & Vite

- **React:** Copyright (c) Meta Platforms, Inc. and affiliates. Licensed under the **MIT License**.
- **Vite:** Copyright (c) 2019–present VoidZero Inc. & Vite Contributors. Licensed under the **MIT License**.

### TypeScript

- Copyright (c) Microsoft Corporation.
- Licensed under the **Apache License, Version 2.0**.

### Lucide Icons

- Copyright (c) for portions of Lucide are held by Cole Bemis 2013–2022 as part of Feather (MIT). All other copyright (c) for Lucide are held by Lucide Contributors 2022–present.
- Licensed under the **ISC License**.
