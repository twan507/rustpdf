# Third-Party Notices

RustPDF incorporates or dynamically links against the following open-source software components. Each component remains the property of its respective copyright holders and is governed by its respective license terms.

---

## Summary of Components

| Component | Purpose | License | Project / Distribution |
| :--- | :--- | :--- | :--- |
| **Google PDFium** (`pdfium.dll`) | Native PDF parsing, rendering, editing, annotations, and serialization | Apache-2.0 / BSD-3-Clause | [pdfium.googlesource.com](https://pdfium.googlesource.com/pdfium/) · Prebuilt binaries via [bblanchon/pdfium-binaries](https://github.com/bblanchon/pdfium-binaries) |
| **Tauri v2** (`tauri`, `@tauri-apps/api`, `tauri-plugin-dialog`) | Lightweight native desktop shell, WebView2 integration, binary IPC, and NSIS bundling | MIT / Apache-2.0 | [tauri.app](https://tauri.app) |
| **`lopdf`** | Pure-Rust PDF object-tree structural compression, metadata, AES-128 encryption, and PKCS#7 signature container assembly | MIT | [github.com/J-F-Liu/lopdf](https://github.com/J-F-Liu/lopdf) |
| **Microsoft `windows-rs`** (`windows`, `windows-core`, `windows-implement`) | Win32 GDI/Winspool printing, DWM titlebar theming, WinRT `Windows.Media.Ocr`, and Windows Explorer COM Shell Extensions | MIT / Apache-2.0 | [github.com/microsoft/windows-rs](https://github.com/microsoft/windows-rs) |
| **`libloading`** | Safe runtime dynamic library loading (`pdfium.dll` FFI bindings) | ISC | [github.com/nagisa/rust_libloading](https://github.com/nagisa/rust_libloading) |
| **`image`** | Fast RGB8 PNG and JPEG encoding/decoding for raster page transfer, thumbnails, and image downsampling | MIT / Apache-2.0 | [github.com/image-rs/image](https://github.com/image-rs/image) |
| **React** (`react`, `react-dom`) | Declarative desktop UI component layer | MIT | [react.dev](https://react.dev) |
| **Vite** (`vite`, `@vitejs/plugin-react`) | Frontend build toolchain and dev server | MIT | [vite.dev](https://vite.dev) |
| **TypeScript** (`typescript`) | Static type system for the frontend UI and IPC bindings | Apache-2.0 | [typescriptlang.org](https://www.typescriptlang.org) |
| **Lucide Icons** (`lucide-react`) | Crisp vector icon set for the ribbon, backstage, and inspectors | ISC | [lucide.dev](https://lucide.dev) |

Additional Rust ecosystem crates (`serde`, `serde_json`, `thiserror`, `uuid`, `rand`) are dual-licensed under **MIT / Apache-2.0**.

---

## Detailed Notices

### Google PDFium & Prebuilt Binaries

- **Upstream Engine:** Google PDFium — licensed under the **Apache License 2.0** and **BSD-3-Clause License** (with bundled sub-components such as FreeType, OpenJPEG, Little CMS, and Agg governed by their own permissive licenses).
- **Binary Distribution:** Windows x64 `pdfium.dll` is fetched at build time from [https://github.com/bblanchon/pdfium-binaries](https://github.com/bblanchon/pdfium-binaries) (`Copyright 2014-2025 Benoit Blanchon`, packaging scripts under the MIT License).
- **Local License File:** After running `pwsh scripts/fetch-pdfium.ps1`, the bundled archive license notice is placed at `resources/bin/PDFIUM_LICENSE` alongside `resources/bin/pdfium.dll`.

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
