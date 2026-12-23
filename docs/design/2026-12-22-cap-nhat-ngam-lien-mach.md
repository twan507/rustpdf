# Cập nhật ngầm, liền mạch và cửa sổ nhắc có bản mới

Trạng thái: **đã duyệt và làm xong** (22/12/2026), có từ bản 1.0.1.

## Mục tiêu

- Bấm «Cập nhật ngay» một lần là xong: Windows không hỏi quyền, app không đóng trong lúc cài.
- Cài xong, cửa sổ tự chuyển sang bản mới trong khoảng một giây, mở lại đủ các tab đang mở, đúng trang và mức phóng.
- Có bản mới thì một cửa sổ nhỏ bật lên giữa màn hình, kể cả khi RustPDF không mở, có nút «Nhắc sau».
- Người dùng tắt được phần tự kiểm và phần nhắc.

Không làm: công tắc tắt từ xa, khoá app, đếm ngày, gửi dữ liệu người dùng. RustPDF vẫn không đọc trường `active`.

## Đã chốt

| Việc | Ai chốt |
|---|---|
| Cài ngầm hẳn, không hỏi quyền quản trị mỗi lần | Chủ dự án, 22/12/2026: «Cài ngầm hẳn» |
| App vẫn mở lúc cài, tự chuyển sang bản mới | Chủ dự án, 22/12/2026 |
| Cửa sổ nhắc riêng, hiện cả khi app không mở, có «Nhắc sau», thỉnh thoảng nhắc lại | Chủ dự án, 22/12/2026 |
| Không có công tắc | Chủ dự án, 22/12/2026 |

## Cách tiếp cận đã cân nhắc

| Cách | Được | Mất |
|---|---|---|
| Hỏi quyền một lần mỗi lần cập nhật | Không có thành phần chạy quyền hệ thống | Vẫn bị ngắt bởi bảng hỏi của Windows |
| **Tác vụ Windows quyền hệ thống (chọn)** | Không hỏi gì; kiểm và tải được cả khi không ai mở app | Thêm một tác vụ quyền cao, phải giữ rất chặt |
| Dịch vụ Windows chạy suốt | Như trên | Nặng hơn, chạy cả ngày để làm việc vài giây |

## Các phần

### 1. Tác vụ cập nhật `RustPDF Update` (quyền SYSTEM)

- Chạy `rustpdf.exe update-service` lúc khởi động máy, mỗi 6 giờ, và khi app gọi. Người dùng thường có quyền đọc và chạy tác vụ, không có quyền sửa.
- Mỗi lượt: dọn bộ cài thừa, đọc `status.json`, có bản mới thì tải, kiểm kích thước và SHA-256, ghi kết quả ra `%ProgramData%\RustPDF\update.json`, rồi gọi tác vụ nhắc.
- Dùng lại nguyên lớp `Updater` của 1.0.0, chỉ đổi thư mục tải sang `%ProgramData%\RustPDF\updates`.
- Khi có tệp yêu cầu `requests\install`: kiểm lại SHA-256, giữ tệp ở chế độ cấm ghi, chạy bộ cài `/S /UPDATE`, kiểm `rustpdf.exe --version` đúng bản mới, ghi kết quả.

**An toàn của phần quyền cao:**
- `%ProgramData%\RustPDF` chỉ SYSTEM và Administrators được ghi. Bộ cài đặt lại chủ sở hữu và xoá mọi quyền có sẵn, vì người dùng thường có thể đã tạo trước thư mục này.
- Người dùng thường chỉ ghi được vào `requests\`. Tệp ở đó là dấu hiệu rỗng, nội dung không bao giờ được đọc.
- Tác vụ từ chối thư mục hay tệp là liên kết (junction, symlink).
- Chỉ chạy bộ cài tự tải từ địa chỉ nhúng sẵn và đúng SHA-256. Không nhận đường dẫn, phiên bản hay tham số từ người dùng.

### 2. Tác vụ nhắc `RustPDF Update Reminder` (quyền người dùng)

- Chạy `rustpdf.exe update-prompt` sau khi đăng nhập 3 phút và khi tác vụ cập nhật gọi.
- Thoát ngay khi: không có bản mới đã tải, chưa tới giờ nhắc, người dùng đã tắt nhắc, tài khoản chưa từng mở RustPDF, hoặc RustPDF đang mở (khi đó app tự nhắc).
- Cửa sổ 380 × 188 theo mẫu chung (`decorations(false)` kèm `shadow(true)`), giữa màn hình, nằm trên cửa sổ khác, không cướp bàn phím. Chờ khi máy khoá, đang trình chiếu hay chạy toàn màn hình.
- «Nhắc sau» hoặc đóng cửa sổ: 24 giờ sau nhắc lại. Có bản mới hơn thì nhắc ngay.

```
┌──────────────────────────────────────┐
│            [logo] RustPDF            │
├──────────────────────────────────────┤
│           Có bản mới 1.0.3           │
│       Phiên bản hiện tại: 1.0.2      │
│  [   Nhắc sau   ] [ Cập nhật ngay ]  │
└──────────────────────────────────────┘
```

### 3. Chuyển sang bản mới không ngắt việc

- Bộ cài đổi tên `rustpdf.exe` và bốn DLL trong `bin\` thành tên tạm trước khi ghi bản mới. App đang mở chạy tiếp bằng tệp cũ, và bộ cài không còn thấy tiến trình nào giữ `rustpdf.exe` nên không tắt app. Lượt tác vụ sau dọn tệp tạm khi không ai còn dùng.
- Mỗi cửa sổ RustPDF là một tiến trình riêng, nên mỗi cửa sổ tự chuyển:
  1. Thấy `update.json` báo đã cài xong, chạy thử exe mới với `--version`.
  2. Còn tệp chưa lưu, hộp thoại đang mở, đang gõ hoặc đang chạy việc dài (nén, OCR, làm sạch, in): chờ. Thanh dưới ghi «Đã cài bản x.y.z, sẽ chuyển sau khi bạn lưu tệp».
  3. Ghi danh sách tab (đường dẫn, trang, mức phóng, mật khẩu nếu có), vị trí và trạng thái cửa sổ ra tệp tạm chỉ tài khoản đó đọc được, chạy exe mới với `--resume <tệp>`.
  4. Bản mới mở ẩn, nạp lại các tab, đặt đúng chỗ, hiện lên. Bản cũ thoát.
- Bản mới không nhận việc trong 60 giây thì cửa sổ cũ giữ nguyên, báo lỗi, không mất gì.
- Lịch sử hoàn tác (Ctrl+Z) của các tab đã lưu không giữ được qua lần chuyển.

### 4. Giao diện

- Trong app: nút ở thanh dưới giữ như 1.0.0. Bấm thì cài ngầm, hiện «Đang cập nhật lên bản x.y.z…», không còn hộp xác nhận nói app sẽ đóng.
- Mục **Tệp → Cập nhật** có hai ô bật/tắt: «Tự động kiểm tra và tải bản mới» (áp dụng cho cả máy) và «Nhắc khi có bản mới» (riêng từng tài khoản).
- Đủ tiếng Việt và tiếng Anh.

### 5. Cài, nâng cấp, gỡ

- Mọi kiểu cài đều tạo hoặc sửa hai tác vụ và thư mục `%ProgramData%\RustPDF`, nên máy đang ở 1.0.0 lên bản này là có đủ.
- Từ 1.0.0 lên bản này còn hỏi quyền một lần, vì bước cập nhật do bản đang cài điều khiển. Từ bản này trở đi mới cài ngầm.
- **Chỉ tạo tác vụ quyền hệ thống khi app nằm trong Program Files.** Cài ở chỗ khác (ví dụ `D:\RustPDF`) thì tài khoản thường sửa được `rustpdf.exe`, nên tác vụ sẽ thành lỗ hổng. Người dùng vẫn được chọn thư mục tuỳ ý.
- Máy không có tác vụ (cài ngoài Program Files, tác vụ bị xoá, chính sách công ty chặn): cập nhật như 1.0.0, tức là tải trong app, hỏi quyền quản trị rồi cài. Cửa sổ nhắc chỉ hiện khi app đang mở.
- Gỡ cài xoá cả hai tác vụ và `%ProgramData%\RustPDF`. Không đụng tệp PDF, Markdown, danh sách tệp gần đây, cài đặt.

## Kiểm thử

- Rust: từng luật ở mục 1 và 2 (yêu cầu cài, từ chối liên kết, dọn tệp, tới giờ nhắc, tắt nhắc), ghi và đọc tệp chuyển giao, hết giờ thì giữ cửa sổ cũ.
- Giao diện (E2E): trạng thái đang cài, chờ lưu tệp, hai ô bật/tắt, cửa sổ nhắc, không lẫn tiếng Việt vào bản tiếng Anh.
- Tập dượt thật bằng hai bộ cài thử trên máy chủ dự án: cập nhật khi app đang mở hai cửa sổ, khi app đóng, khi Explorer đang xem trước PDF. Bước này cần chủ dự án bấm Yes một lần để cài bản thử.

## Để lúc làm mới quyết

- Tên chính xác của tác vụ và tệp tạm.
- Cách phát hiện «đang chạy việc dài» trong giao diện.
