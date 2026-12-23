# Cập nhật ngầm, liền mạch và cửa sổ nhắc: kế hoạch thực hiện

> Làm lần lượt từng việc. Mỗi việc: viết test đỏ, chạy thấy đỏ, viết mã, chạy thấy xanh, commit.

**Mục tiêu:** bấm «Cập nhật ngay» một lần, RustPDF tự cài ngầm rồi chuyển sang bản mới, không hỏi quyền, không đóng app; có cửa sổ nhắc cả khi app không mở.

**Cách làm:** tác vụ Windows quyền SYSTEM (`rustpdf.exe update-service`) kiểm, tải, cài. App và cửa sổ nhắc chỉ đọc `%ProgramData%\RustPDF\update.json` và đặt tệp dấu hiệu rỗng trong `requests\`. Cài xong, mỗi cửa sổ app tự ghi chỗ đang làm, chạy exe mới với `--resume`, rồi thoát.

**Công nghệ:** Rust 2021, Tauri 2, NSIS (khuôn của Tauri + `hooks.nsh`), PowerShell 5.1, React 18 + TypeScript, Vite.

**Thiết kế:** [2026-12-22-cap-nhat-ngam-lien-mach.md](2026-12-22-cap-nhat-ngam-lien-mach.md). Đọc trước khi làm.

## Ràng buộc chung

- Không đổi số phiên bản ở bất kỳ tệp nào, không gắn tag. Ghi thay đổi vào `## [Unreleased]` của `CHANGELOG.md`.
- App không đọc trường `active`. Không thêm công tắc, khoá, đếm ngày, gửi dữ liệu người dùng.
- Không bao giờ xoá hay sửa tệp PDF, Markdown, `recent_files.json`, `preferences.json` của người dùng (trừ thêm khoá mới vào `preferences.json`).
- Mã chạy quyền SYSTEM không đọc nội dung bất kỳ tệp nào người dùng thường ghi được, không nhận đường dẫn, phiên bản hay tham số từ họ.
- Bản dựng không có `RUSTPDF_UPDATE_URL`: không tạo tác vụ, không gọi mạng, không hiện gì về cập nhật ngoài dòng «Bản dựng này không có tự động cập nhật».
- Tệp `.tsx` không chứa dấu tiếng Việt; mọi chữ nằm trong `src/i18n/vi.ts`, đủ hai thứ tiếng.
- Script PowerShell chạy được trên Windows PowerShell 5.1 (cả 32-bit), chỉ dùng ký tự ASCII.
- Luật giữ đĩa gọn trong `AGENTS.md`. Không chạy `cargo test` và E2E cùng lúc.
- Tên cố định: tác vụ `RustPDF Update`, `RustPDF Update Reminder`; thư mục `%ProgramData%\RustPDF`; biến môi trường cho bộ cài `RUSTPDF_KEEP_RUNNING=1`.

## Trọng tâm soát

Năm tình huống dễ gây hại nhất. Mỗi dòng đã có test ở việc ghi trong ngoặc.

1. Người dùng thường tạo trước `%ProgramData%\RustPDF`, hoặc đặt junction ở đó, để chiếm quyền SYSTEM (việc 1, 3).
2. Bộ cài hỏng giữa chừng sau khi đã đổi tên `rustpdf.exe`: máy không còn app (việc 2).
3. Hai cửa sổ RustPDF cùng mở, một cửa sổ còn tệp chưa lưu (việc 6).
4. Bản mới mở lên nhưng treo hay chết ngay: cửa sổ cũ phải còn nguyên (việc 6).
5. Máy mất mạng: không được báo «đã là bản mới nhất», và bản đã tải vẫn cài được (việc 2, 5).

---

# Gói 1: tác vụ quyền hệ thống và bộ cài

## Việc 1: Trạng thái dùng chung và thư mục máy

**Tệp:** tạo `src-tauri/src/update_state.rs`; sửa `src-tauri/src/lib.rs` (khai `mod`), `src-tauri/src/updater.rs` (cho `Release`, `is_newer`, `parse_version` dùng trong crate).

**Cung cấp cho việc sau:**

```rust
pub const SERVICE_TASK: &str = "RustPDF Update";
pub const REMINDER_TASK: &str = "RustPDF Update Reminder";

pub struct MachineDirs { root: PathBuf }
impl MachineDirs {
    pub fn system() -> Option<Self>;          // %ProgramData%\RustPDF
    pub fn at(root: PathBuf) -> Self;
    pub fn root(&self) -> &Path;
    pub fn updates(&self) -> PathBuf;         // root\updates
    pub fn requests(&self) -> PathBuf;        // root\requests
    pub fn state_file(&self) -> PathBuf;      // root\update.json
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MachineState {
    pub last_check: Option<i64>,              // giây Unix, mọi lượt kiểm đã xong
    pub last_ok: Option<i64>,                 // lượt gần nhất máy chủ trả lời hợp lệ
    pub ready: Option<Release>,               // bộ cài đã tải và đúng SHA-256
    pub installed: Option<InstallOutcome>,    // lần cài ngầm gần nhất
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InstallOutcome { pub at: i64, pub version: String, pub ok: bool }

pub fn read_state(dirs: &MachineDirs) -> MachineState;                    // thiếu hay hỏng -> mặc định
pub fn write_state(dirs: &MachineDirs, s: &MachineState) -> io::Result<()>; // tệp tạm rồi đổi tên

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Marker { Check, Install, AutoOff }   // tên tệp: check, install, auto-off
pub fn has_marker(dirs: &MachineDirs, m: Marker) -> bool;   // không theo liên kết, không đọc nội dung
pub fn put_marker(dirs: &MachineDirs, m: Marker) -> io::Result<()>;
pub fn clear_marker(dirs: &MachineDirs, m: Marker);

/// Thư mục thật (không phải junction/symlink) và chủ sở hữu là SYSTEM hoặc Administrators.
pub fn is_trusted_dir(path: &Path) -> bool;
```

Test (`update_state::tests`):

- [ ] `state_roundtrip_and_broken_file_is_default`: ghi rồi đọc lại bằng nhau; tệp `{"last` và tệp thiếu đều trả `MachineState::default()`.
- [ ] `markers_are_files_only`: `put_marker` tạo tệp 0 byte; thư mục tên `install` không được tính là dấu hiệu.
- [ ] `junction_is_not_trusted`: tạo junction bằng `cmd /c mklink /J` tới một thư mục, `is_trusted_dir` trả `false`.
- [ ] `windows_program_data_is_trusted_but_missing_dir_is_not`: `%ProgramData%` trả `true`, đường dẫn không tồn tại trả `false`.
- [ ] Viết mã. Chủ sở hữu lấy bằng `GetNamedSecurityInfoW`, so với `S-1-5-18` và `S-1-5-32-544` (thêm `Win32_Security`, `Win32_Security_Authorization` cho crate `windows`).
- [ ] Commit `feat(update): machine-wide update state`.

## Việc 2: `rustpdf.exe update-service` và `--version`

**Tệp:** tạo `src-tauri/src/update_service.rs`; sửa `src-tauri/src/lib.rs::run` (rẽ nhánh trước khi đọc tham số mở tệp), `src-tauri/src/updater.rs`.

**Dùng:** `Updater::{new, pending, check, open_verified}` (đã có), việc 1.

**Cung cấp:**

```rust
pub struct ServiceOpts { pub dirs: MachineDirs, pub base_url: String, pub install_dir: PathBuf, pub current: String, pub now: i64 }
pub trait Installer { fn install(&self, setup: &Path, version: &str) -> bool; }
#[derive(Debug, PartialEq)]
pub struct Report { pub remind: bool }
pub enum ServiceError { UntrustedDir(PathBuf), Disk(String) }
pub fn run_once(opts: &ServiceOpts, installer: &dyn Installer) -> Result<Report, ServiceError>;
pub fn main_service() -> i32;                 // mã thoát: 0 xong, 3 thư mục không tin được, 4 lỗi đĩa
pub fn clean_replaced(install_dir: &Path, min_age: Duration);
pub fn restore_missing(install_dir: &Path);
```

Thứ tự trong `run_once`:

1. `root`, `updates`, `requests` đều phải `is_trusted_dir`, nếu không trả `UntrustedDir` và không ghi gì. Test cần thư mục tạm thì truyền hàm kiểm vào `ServiceOpts` (`trusted: fn(&Path) -> bool`), bản thật dùng `is_trusted_dir`.
2. `clean_replaced(install_dir, 10 phút)`: xoá `rustpdf.exe.old*` và `bin\*.dll.old*` khi `rustpdf.exe` đã nằm yên ít nhất chừng đó. Xoá không được thì bỏ qua.
3. `ready = updater.pending()`. Dấu hiệu `Install` có giờ sửa tệp lệch quá 10 phút so với `now` (cũ hơn hay ở tương lai) là sót lại của lần hỏng trước: xoá, coi như không có, để không tự cài bất ngờ.
4. Có dấu hiệu `Install` và có `ready`: bỏ qua mạng, sang bước 6.
5. Kiểm mạng khi không có `AutoOff`, hoặc có `Check`. Xoá `Check`. `Ok` thì ghi `last_ok = now` và thay `ready`; `Err` thì giữ `ready` cũ. Luôn ghi `last_check = now` rồi `write_state`.
6. Có dấu hiệu `Install` (xem lại sau bước 5, vì người dùng có thể bấm trong lúc đang tải): xoá dấu hiệu. Có `ready` thì `open_verified`, giữ handle mở suốt lúc `installer.install`, ghi `installed`. Cài được thì `ready = None` và xoá bộ cài; hỏng thì gọi `restore_missing` và giữ `ready`.
7. `remind = ready.is_some()` và lượt này không cài. `main_service` thấy `remind` thì chạy `schtasks /run /tn "RustPDF Update Reminder"`.

`NsisInstaller::install`: chạy `<setup> /S /UPDATE` với `RUSTPDF_KEEP_RUNNING=1`, không cửa sổ, chờ tối đa 10 phút; mã thoát 0; rồi `rustpdf.exe --version` (chờ 15 giây) in đúng `rustpdf <version>`.

`restore_missing`: `rustpdf.exe` hoặc một DLL trong `bin\` không còn mà có bản `.old*` thì đổi tên bản mới nhất trở lại.

Nhật ký `root\update.log`, mỗi dòng một sự kiện, quá 256 KB thì cắt còn nửa cuối. Không ghi tên hay đường dẫn tệp của người dùng.

Test (`update_service::tests`, dùng máy chủ HTTP giả đã có trong `updater::tests`, tách ra `src-tauri/src/test_site.rs` với `#[cfg(test)]`):

- [ ] `downloads_and_asks_to_remind`: bản mới -> `ready` có, `last_ok == last_check == now`, `remind == true`, trình cài giả không bị gọi.
- [ ] `installs_only_on_request_without_network`: đã có `ready`, tắt máy chủ, đặt `Install` -> trình cài được gọi đúng một lần, `installed.ok == true`, `ready == None`, thư mục `updates` không còn `.exe`, dấu hiệu đã xoá, `remind == false`.
- [ ] `failed_install_keeps_app_and_installer`: trình cài giả đổi tên `rustpdf.exe` thành `rustpdf.exe.old1` rồi trả `false` -> `rustpdf.exe` có lại đúng nội dung cũ, `installed.ok == false`, `ready` còn.
- [ ] `stale_install_request_is_dropped`: dấu hiệu `Install` đặt giờ lùi 11 phút -> trình cài không bị gọi, dấu hiệu bị xoá, `remind == true`.
- [ ] `install_request_without_download_does_nothing`: không có `ready` -> trình cài không bị gọi, dấu hiệu bị xoá.
- [ ] `offline_keeps_ready_and_last_ok`: `last_ok` không đổi, `last_check == now`, `ready` còn.
- [ ] `auto_off_skips_network_unless_asked`: có `AutoOff` thì máy chủ giả không nhận yêu cầu nào; thêm `Check` thì có, và `Check` bị xoá.
- [ ] `untrusted_dir_is_refused`: `trusted` trả `false` -> `UntrustedDir`, không tạo tệp nào, trình cài không bị gọi.
- [ ] `installer_cannot_be_swapped_while_running`: trong trình cài giả, ghi đè bộ cài phải lỗi.
- [ ] `replaced_files_are_cleaned_after_settling`: `.old1` còn khi exe vừa thay, mất khi `min_age` bằng 0.
- [ ] Test tích hợp `src-tauri/tests/cli.rs`: `rustpdf.exe --version` in `rustpdf <CARGO_PKG_VERSION>` và thoát 0; `rustpdf.exe update-service` ở bản dựng không có địa chỉ thoát 0, không tạo thư mục.
- [ ] Commit `feat(update): SYSTEM update service`.

## Việc 3: Script đặt thư mục và tác vụ

**Tệp:** tạo `src-tauri/nsis/setup-update.ps1`, `scripts/test-setup-update.ps1`; sửa `.github/workflows/ci.yml` (chạy script test trước bước dựng bộ cài).

Giao diện script:

```
setup-update.ps1 -Action Install|Remove|EmitXml -InstallDir <dir>
                 [-Root <mặc định %ProgramData%\RustPDF>] [-TaskPrefix <mặc định "RustPDF ">]
                 [-KeepExisting] [-OutDir <cho EmitXml>]
Mã thoát: 0 xong, 1 lỗi (in lý do)
```

`Install`, theo thứ tự:
1. `Root` là liên kết (thuộc tính ReparsePoint) thì gỡ chính liên kết đó bằng `[IO.Directory]::Delete($Root, $false)`, không đụng đích. Làm tương tự với `updates` và `requests`.
2. Tạo ba thư mục. Đặt chủ sở hữu Administrators cho cả cây (`icacls /setowner *S-1-5-32-544 /T /C`), `icacls /reset /T /C`, rồi trên `Root`: `/inheritance:r /grant:r` SYSTEM và Administrators toàn quyền, Users chỉ đọc (`(OI)(CI)RX`).
3. Trên riêng `requests`: thêm cho Users `(RX,WD,DC)`, tức là tạo và xoá được tệp, không tạo được thư mục con.
4. Đã khoá quyền thư mục gốc rồi thì đặt chủ sở hữu và `/reset` lại hai thư mục con, vì trong lúc chưa khoá người khác có thể kịp tạo.
   Thư mục có sẵn chỉ được giữ nội dung khi **đã tin được từ trước**: chủ sở hữu và mọi quyền ghi của gốc, `updates` và từng tệp trong đó đều thuộc SYSTEM hoặc Administrators. Không thì xoá hết nội dung, gồm cả `update.json` (kẻ khác tự khai được cả tên tệp lẫn SHA-256), chỉ giữ dấu hiệu `requests\auto-off`. `-KeepExisting` không bỏ qua bước này. Tệp đang bị giữ (bộ cài đang chạy) thì đặt lại chủ sở hữu và quyền.
   Cuối cùng đọc lại chủ sở hữu và quyền của cả ba thư mục. Còn ai khác ghi được thì thoát mã 1 và không đăng ký tác vụ.
5. Đăng ký hai tác vụ bằng `schtasks /create /xml /f`. Có `-KeepExisting` và tác vụ đã tồn tại thì để nguyên (nó có thể đang chạy chính lần cài này).
6. Nối ACE `(A;;0x1200a9;;;AU)` vào SDDL của tác vụ `RustPDF Update` rồi đọc lại để kiểm. Không dùng `CommonSecurityDescriptor`: DACL của tác vụ không theo thứ tự chuẩn nên lệnh đó ném lỗi.

XML tác vụ `Update`: `S-1-5-18`, `HighestAvailable`; `BootTrigger`; `TimeTrigger` lặp `PT6H` từ `2000-01-01T00:00:00`; `IgnoreNew`; chạy cả khi dùng pin; `StartWhenAvailable`; `ExecutionTimeLimit` `PT1H`; lệnh `"<InstallDir>\rustpdf.exe"`, tham số `update-service`.
XML tác vụ `Update Reminder`: `GroupId` `S-1-5-32-545`, `LeastPrivilege`; `LogonTrigger` trễ `PT3M`; cho chạy theo yêu cầu; `IgnoreNew`; `ExecutionTimeLimit` `PT12H`; tham số `update-prompt`. Tên người dùng thấy trong mô tả: `Checks for new versions of RustPDF and installs them when you ask.` và `Tells you when a new version of RustPDF is ready.`

`Remove`: xoá hai tác vụ và `Root` (là liên kết thì chỉ gỡ liên kết). Xoá cây thư mục bằng `cmd /d /c rd /s /q`, không dùng `Remove-Item -Recurse` hay `RMDir /r` của NSIS: hai lệnh này đi xuyên qua junction và xoá luôn nơi nó trỏ tới.

`scripts/test-setup-update.ps1` (chạy trên thư mục tạm và `-TaskPrefix` ngẫu nhiên, luôn dọn trong `finally`):
- [ ] Không cần quyền quản trị: `EmitXml` ra hai XML đọc được, đúng principal, trigger, tham số; `InstallDir` có dấu cách và ký tự `&` vẫn đúng.
- [ ] Cần quyền quản trị (không có thì in `SKIP` và thoát 0; CI có quyền): người dùng thường đã tạo sẵn `Root` với quyền toàn quyền cho Everyone và một tệp lạ trong `updates` -> sau `Install` chủ sở hữu là Administrators, không còn ACE Everyone, tệp lạ bị xoá.
- [ ] Cần quyền quản trị: `Root` là junction tới thư mục khác có tệp -> sau `Install` `Root` là thư mục thật, tệp ở đích còn nguyên; `Remove` cũng không đụng đích.
- [ ] Cần quyền quản trị: `Root` có sẵn quyền riêng cho một tài khoản khác và một `update.json` giả -> sau `Install`, và sau `Install -KeepExisting`, quyền chỉ còn SYSTEM, Administrators, Users (chỉ đọc), `update.json` giả đã mất.
- [ ] Cần quyền quản trị: `requests` chứa một junction tới thư mục có tệp -> `Remove` xoá `Root`, tệp ở đích còn nguyên.
- [ ] Cần quyền quản trị: tác vụ `Update` có đúng một ACE `(A;;0x1200a9;;;AU)` sau khi chạy `Install` hai lần, bằng PowerShell 64-bit và 32-bit.
- [ ] Commit `feat(installer): update folders and scheduled tasks`.

## Việc 4: Bộ cài thay tệp khi app đang mở

**Tệp:** sửa `src-tauri/nsis/hooks.nsh`, `src-tauri/tauri.conf.json` nếu cần.

- [ ] Thay macro `RUSTPDF_MOVE_ASIDE`: luôn **đổi tên** (không xoá) sang tên trống đầu tiên trong `<tên>.old1` tới `<tên>.old99`. Áp dụng cho `bin\pdfium.dll`, `bin\rustpdf_shell_preview.dll`, `bin\tesseract55.dll`, `bin\leptonica-1.87.0.dll`.
- [ ] Trong `NSIS_HOOK_PREINSTALL`: chỉ khi biến môi trường `RUSTPDF_KEEP_RUNNING` bằng `1` thì đổi tên cả `rustpdf.exe` theo cùng quy tắc. Khuôn của Tauri tìm tiến trình qua Restart Manager theo đường dẫn `$INSTDIR\rustpdf.exe`, nên khi tệp đã đổi tên thì app không bị tắt. Cài bằng tay thì giữ nguyên hành vi cũ.
- [ ] Trong `NSIS_HOOK_POSTINSTALL`: chỉ khi bản dựng có địa chỉ cập nhật, giải `setup-update.ps1` ra `$PLUGINSDIR` rồi chạy `-Action Install` bằng `$SYSDIR\WindowsPowerShell\v1.0\powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass`; thêm `-KeepExisting` khi `${Silent}`. Biết bản dựng có địa chỉ hay không qua `!define` lấy từ biến môi trường `RUSTPDF_UPDATE_URL` lúc dựng (`!if "$%RUSTPDF_UPDATE_URL%" != ...`). Lỗi thì ghi `DetailPrint`, không làm hỏng việc cài.
- [ ] Trong `NSIS_HOOK_POSTUNINSTALL` (không phải `$UpdateMode`): chạy `-Action Remove`, xoá `$INSTDIR\rustpdf.exe.old*`, `$INSTDIR\bin\*.dll.old*`.
- [ ] Trong cùng hook, thay `RMDir /r "$LOCALAPPDATA\RustPDF\updates"` (1.0.0 đã phát với lệnh này) bằng `nsExec::ExecToLog '"$SYSDIR\cmd.exe" /d /c rd /s /q "$LOCALAPPDATA\RustPDF\updates"'`. Lý do như ở `Remove`: người dùng thường ghi được vào `%LOCALAPPDATA%`, còn bộ gỡ chạy quyền quản trị.
- [ ] Kiểm: `pnpm tauri build` thành công với và không có `RUSTPDF_UPDATE_URL`; `installer.nsi` sinh ra có đúng các lệnh trên. Không cài thử lên máy: bước đó do phiên quản lý làm.
- [ ] Commit `feat(installer): replace files while RustPDF keeps running`.

**Điểm dừng.** Viết báo cáo rồi dừng để soát phần quyền hệ thống.

---

# Gói 2: app, cửa sổ nhắc, chuyển bản liền mạch

## Việc 5: App dùng tác vụ thay cho tự tải

**Tệp:** sửa `src-tauri/src/updater.rs` (lớp `UpdateService`), `src-tauri/src/commands.rs` (`UserPreferences`), `src/types.ts`, `src/api/pdfApi.ts`, `src/components/UpdateUi.tsx`, `src/i18n/vi.ts`, `scripts/e2e-full.mjs`.

**Cung cấp cho giao diện:**

```ts
interface UpdateInfo {
  enabled: boolean; current_version: string;
  auto: boolean;              // không có dấu hiệu auto-off
  reminders: boolean;         // preferences.json: update_reminders, mặc định true
  state: "idle" | "checking" | "up_to_date" | "ready" | "installing" | "installed" | "error";
  new_version: string | null;
  error: "network" | "service" | "install" | null;
}
```

Lệnh Tauri: `get_update_info`, `check_for_update`, `install_update` (trả ngay, tiến độ qua sự kiện `update-info`), `set_auto_update(on: bool)`, `set_update_reminders(on: bool)`.

- `check_for_update`: đặt `Check`, chạy `schtasks /run`, chờ `last_check` đổi. Tối đa 60 giây, hoặc 30 phút khi còn tệp `.part` trong `updates`. `last_ok < last_check` là lỗi `network`, không phải «mới nhất».
- `install_update`: đặt `Install`, chạy tác vụ, chờ `installed.at` đổi, tối đa 10 phút. Hết giờ hoặc hỏng thì xoá dấu hiệu, lỗi `install`.
- Lúc mở app xem tác vụ `RustPDF Update` có không và chạy được không (`mode: "service" | "self"`). Không có thì dùng nguyên đường của 1.0.0: `Updater` tải vào `%LOCALAPPDATA%\RustPDF\updates`, bấm thì kiểm lại, mở bộ cài có hỏi quyền, app đóng rồi mở lại. Giữ hộp xác nhận và các lý do từ chối cho đường này.
- Đường `service` mà tác vụ gọi không được giữa chừng: lỗi `service`, giao diện dẫn tới `https://rustpdf.twan.io.vn/`.
- `installed` khi `installed.ok` và `installed.version` mới hơn bản đang chạy.
- Lúc mở app ở đường `service`: xoá `%LOCALAPPDATA%\RustPDF\updates` do 1.0.0 để lại.

- [ ] Test Rust cho hàm thuần `info_from(state: &MachineState, current: &str, ...) -> UpdateInfo`: từng `state` ở trên, và mất mạng không ra `up_to_date`.
- [ ] Suite 31 giữ nguyên cho đường `self`, thêm các ca của đường `service`: nút ở thanh dưới, đang cài, lỗi mạng, lỗi tác vụ có link trang tải, hai ô bật/tắt gọi đúng lệnh, không lẫn tiếng Việt.
- [ ] Commit `feat(update): app talks to the update service`.

## Việc 6: Chuyển sang bản mới

**Tệp:** tạo `src-tauri/src/handoff.rs`, `src/utils/busy.ts`, `src/components/useHandoff.ts`; sửa `src-tauri/src/lib.rs`, `src-tauri/src/single_instance.rs`, `src/App.tsx`, `src/api/pdfApi.ts`, `src/api/mdApi.ts`.

**Cung cấp:**

```rust
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct ResumeTab { pub path: String, pub password: Option<String>, pub page: usize, pub zoom: f64 }
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Resume { pub at: i64, pub old_pid: u32, pub window: Option<WindowPlace>, pub tabs: Vec<ResumeTab>, pub active: usize }
pub fn write_resume(dir: &Path, r: &Resume) -> io::Result<PathBuf>;      // %LOCALAPPDATA%\RustPDF\resume\<uuid>.json
pub fn take_resume(file: &Path, now: i64) -> Option<Resume>;              // đọc rồi xoá; quá 5 phút thì bỏ
pub fn check_new_exe(exe: &Path, current: &str) -> Result<String, String>;
pub fn wait_taken(file: &Path, child: &mut Child, timeout: Duration) -> bool;
```

Lệnh Tauri: `switch_to_new_version(tabs, active) -> Result<(), String>`, `get_resume_tabs() -> Option<{tabs, active}>`.

- Đường dẫn exe nhớ ngay lúc mở app: sau khi bộ cài đổi tên tệp, `current_exe()` trỏ tới bản cũ.
- Bản mới (`--resume <tệp>`): `take_resume` (dấu hiệu cho bản cũ thoát), chờ `old_pid` thoát tối đa 10 giây, rồi mới giành vai cửa sổ chính (mutex và pipe trong `single_instance.rs`). Không giành được thì chạy như cửa sổ phụ, không chuyển tệp cho cửa sổ khác. Cửa sổ tạo ẩn, đặt vị trí, hiện khi **tab đang xem** nạp xong hoặc sau 3 giây; các tab khác nạp lần lượt sau đó. Mọi việc nền lúc khởi động (kiểm chữ ký, mục lục, liệt kê phông, cửa sổ nhắc) hoãn tới khi cửa sổ đã hiện: cqdt-qn từng bị màn chuyển kéo dài 8 giây vì việc này.
- Bản cũ: `wait_taken` 60 giây. Không được nhận thì tắt tiến trình con, xoá tệp resume, giữ cửa sổ, trả lỗi.
- Giao diện chỉ gọi khi: `state === "installed"`, không tab nào `dirty`, mọi tab có đường dẫn, không hộp thoại nào mở, không đang gõ, `isBusy()` là `false`, và đã 2 giây không có thao tác chuột hay phím. Chưa đủ thì thanh dưới ghi «Đã cài bản x.y.z, sẽ chuyển sau khi bạn lưu tệp».
- `busy.ts`: `invokeTracked(cmd, args)` đếm lệnh đang chạy, trừ các lệnh vẽ và đọc nền (`render_*`, `get_*`, `list_*`, `check_markdown_disk_changed`, `probe_tab_drop_target`, `extract_page_text`, `get_page_text_map`). `pdfApi` và `mdApi` gọi qua hàm này.
- Tệp không mở lại được sau khi chuyển: báo tên tệp, vẫn mở các tab còn lại.

Test:
- [ ] Rust: ghi/đọc một lần, quá hạn, tệp hỏng; `wait_taken` trả `false` ngay khi tiến trình con chết và khi hết giờ; `check_new_exe` từ chối bản không mới hơn.
- [ ] Rust: `parse_cli_args` hiểu `--resume <tệp>`.
- [ ] E2E suite 32: có tab chưa lưu thì không gọi `switch_to_new_version`, lưu xong thì gọi đúng một lần với đủ đường dẫn, trang, mức phóng, thứ tự; đang mở hộp thoại hay đang có lệnh chạy dài thì chờ; lệnh trả lỗi thì tab còn nguyên và có thông báo; mở với `get_resume_tabs` thì tab đang xem được mở trước, rồi đủ các tab còn lại đúng thứ tự.
- [ ] Commit `feat(update): switch windows to the new version in place`.

## Việc 7: Cửa sổ nhắc

**Tệp:** tạo `src-tauri/src/update_prompt.rs`, `update.html`, `src/update-prompt.tsx`; sửa `vite.config.ts` (hai trang vào), `src-tauri/capabilities/default.json` (cửa sổ `update-prompt`), `src-tauri/src/lib.rs`, `src/i18n/vi.ts`.

- `rustpdf.exe update-prompt`: thoát 0 ngay khi không có địa chỉ, không có `%APPDATA%\RustPDF`, không có `ready` mới hơn, `update_reminders` tắt, chưa tới giờ, hoặc có RustPDF đang mở. Chỉ một tiến trình nhắc mỗi phiên đăng nhập (mutex `Local\RustPDF_UpdatePrompt`).
- App đang mở: cửa sổ giữ vai chính đọc lại `update.json` mỗi 3 giây (lần đầu sau 20 giây; mỗi phút thì cửa sổ nhắc bật chậm tới 45 giây, cqdt-qn đã gặp) và tự mở cùng cửa sổ này.
- Giờ nhắc: `%APPDATA%\RustPDF\update_remind.json` `{version, until}`, 24 giờ. Bản khác thì nhắc ngay. `until` xa hơn 24 giờ kể từ bây giờ là do đồng hồ từng sai: coi như tới giờ.
- `SHQueryUserNotificationState` báo khoá máy, trình chiếu hay toàn màn hình: chờ, xem lại mỗi phút, tối đa 6 giờ.
- Cửa sổ 380 × 188 theo mẫu chung (`src/styles/cua-so.css`), `decorations(false)` kèm `shadow(true)` (bo góc và viền của Windows 11), giữa màn hình, luôn ở trên, `focused(false)`, theo ngôn ngữ và giao diện sáng (`#ffffff`) / tối (`#20242c`) đã lưu.
- Bấm «Cập nhật ngay»: trong app thì đi theo việc 5 và 6; tiến trình riêng thì hiện tiến độ, xong ghi «Đã cập nhật lên bản x.y.z» với nút «Đóng» và «Mở app» (lỗi mở app thì hiện trạng thái «Không mở được app»), hỏng thì báo «Cập nhật không thành công» với nút «Đóng» (không link); phím Esc như nút bên trái.

Test:
- [ ] Rust, hàm thuần: `is_due(remind: Option<&Remind>, version: &str, now: i64) -> bool` (chưa có, đúng bản chưa tới giờ, tới giờ, bản khác, `until` quá xa) và `should_prompt(...)` cho từng lý do thoát.
- [ ] E2E suite 33 mở `update.html` ở khung 380 × 188: đủ 5 trạng thái × VI/EN × sáng/tối, đúng số bản và câu mẫu chung, tiêu đề một dòng, không tràn/cắt chữ, hai nút bằng nhau và thanh chạy kéo hết bề ngang, phím Esc, không có link, đổi số bản giữa chừng.
- [ ] Commit `feat(update): reminder window`.

## Việc 8: Tài liệu

- [ ] `docs/ARCHITECTURE.md` mục 13 viết lại theo cách mới, nói rõ có một tác vụ quyền SYSTEM, nó làm gì, tắt và gỡ thế nào. `README.md`, `README.vi.md`, `SECURITY.md` (thêm một đoạn về tác vụ này), `CHANGELOG.md` mục chưa phát hành.
- [ ] Commit `docs: silent updates`.

## Kiểm trước khi bàn giao mỗi gói

```powershell
pnpm exec tsc --noEmit
cargo test --workspace
pnpm run test:e2e
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/test-setup-update.ps1
```
