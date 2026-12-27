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
- Windows NSIS installer, `RustPDF Update` SYSTEM scheduled task, or Explorer Shell Extension (`HKLM` / `HKCU`) privilege issues

## Automatic Update Tasks

When RustPDF is installed inside `Program Files`, the installer registers a `SYSTEM` scheduled task (`RustPDF Update`, running `rustpdf.exe update-service`) and a standard-user reminder task (`RustPDF Update Reminder`, running `rustpdf.exe update-prompt`). To prevent local privilege escalation:

- **Program Files only:** Neither task is created when installing outside `Program Files`, where non-administrators may be able to modify `rustpdf.exe`. Those installations fall back to user-confirmed UAC updates inside the app.
- **Hardened state directory:** `%ProgramData%\RustPDF` and `updates\` are owned by `Administrators` with protected ACLs (`D:PAI`: read-only for `Users`). Pre-existing directories not already owned and exclusively writable by `SYSTEM`/`Administrators` are wiped before trust is granted. Standard users can only create/delete empty marker files (`check`, `install`, `install-auto`, `auto-off`) in `requests\`. An optional pre-release test marker (`%ProgramData%\RustPDF\kenh-thu`) sits in the administrator-only root, must be a plain file (not a directory or link), and only enables checking `status-thu.json` at the same build-time origin.
- **Strict input and link boundaries:** `update-service` rejects extra CLI arguments, never reads marker file contents, never accepts user-supplied paths, versions, or URLs, and rejects any directory or file that is a junction, symlink, or reparse point.
- **Verified, gated execution:** Installers are downloaded strictly over HTTPS from the build-time `RUSTPDF_UPDATE_URL` with redirects disabled, re-verified by exact size and SHA-256, and held open without write sharing while executing. Silent automatic installs only run when automatic updates are enabled, the release was confirmed by the download server within the past 24 hours, the same version has not failed an automatic install in the past 24 hours, and either no `rustpdf.exe` process is running from the install directory or an idle session with no unfinished work requested `requests\install-auto`.
- **Control & removal:** Automatic downloads and installs can be turned off in **File → Updates** (or by disabling/deleting the tasks in Task Scheduler), and uninstalling RustPDF removes both tasks and `%ProgramData%\RustPDF`.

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
