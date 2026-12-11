# Security Policy

## Supported Versions

Security fixes are released for the latest minor version of **RustPDF**:

| Version | Supported |
| :--- | :--- |
| `0.2.x` | Yes |
| `< 0.2.0` | No (please upgrade to the latest release) |

## Scope

RustPDF processes untrusted PDF documents, images, digital certificates, and local IPC messages. We take security issues seriously in all of the following areas:

- Memory safety or crashes in Rust/FFI boundaries (`pdfium.dll`, `tesseract55.dll`, `rustpdf_shell_preview.dll`)
- Cryptographic or validation flaws in PKI digital signing/verification (`PKCS#7`, `ETSI.CAdES`, `RFC3161`, CA chain verification)
- AES-128 password encryption/decryption or permanent redaction bypasses (e.g., residual text/pixel leakage)
- Named Pipe IPC (`window_ipc.rs` / `single_instance.rs`) or Tauri capability escalation
- Windows NSIS installer or Explorer Shell Extension (`HKLM` / `HKCU`) privilege issues

## Reporting a Vulnerability

**Please do not report security vulnerabilities through public GitHub issues or discussions.**

Instead, please submit a private report via **[GitHub Security Advisories](https://github.com/twan507/rustpdf/security/advisories/new)**.

Please include as much of the following as possible:

- Affected RustPDF version and Windows version
- Detailed description of the vulnerability and potential impact
- Step-by-step reproduction instructions or a minimal proof-of-concept file
- Suggested fix or mitigation (if you have one)

### Response Timeline

- **Acknowledgment:** Within 72 hours of receiving your report.
- **Triage & Assessment:** Within 7 days, we will confirm reproducibility and severity.
- **Fix & Coordinated Disclosure:** We will work with you to release a patched version and publish an advisory with credit (unless you prefer to remain anonymous).
