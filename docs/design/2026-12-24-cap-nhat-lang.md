# Cập nhật lặng

Trạng thái: **đã xong** (24/12/2026). Nối tiếp `2026-12-22-cap-nhat-ngam-lien-mach.md`.

## Mục tiêu

- Bản thường tự cài khi RustPDF đang đóng hoặc máy đang rảnh, không bật cửa sổ.
- Cài xong chỉ hiện một dòng nhỏ trong app: “Đã cập nhật lên bản X”, một lần.
- Bảy ngày chưa cài được mới bật cửa sổ nhắc, mỗi tuần nhiều nhất một lần. Có bản mới hơn cũng không nhắc sớm hơn.
- Bản khẩn (lỗi nặng, bảo mật) thì nhắc ngay.
- Có kênh thử cho máy của người phát triển.

Không đổi: hình và chữ của cửa sổ nhắc, nút “Kiểm tra cập nhật”, nhịp hỏi 6 giờ, không có công tắc tắt từ xa, không gửi dữ liệu người dùng.

## Luật

### 1. Khi nào tự cài

| Tình huống | Ai làm | Điều kiện |
|---|---|---|
| Không có tiến trình `rustpdf.exe` nào khác chạy từ thư mục cài, ở mọi phiên đăng nhập | Tác vụ `RustPDF Update` | Đủ điều kiện chung |
| Có cửa sổ RustPDF đang mở | Cửa sổ đó gửi yêu cầu `requests\install-auto` | Đủ điều kiện chung, máy rảnh, không cửa sổ RustPDF nào có việc dở |

**Điều kiện chung:** chế độ `service`; “tự động” đang bật (không có `requests\auto-off`); bộ cài đã tải và đúng SHA-256; trang tải đã xác nhận bản này trong 24 giờ qua (`last_ok`); bản này chưa cài hỏng trong 24 giờ qua.

**Máy rảnh:** máy đang khoá màn hình, hoặc 15 phút không ai chạm chuột, bàn phím. Đang trình chiếu hay chạy toàn màn hình thì không tính là rảnh. Không đọc được trạng thái thì coi là không rảnh.

**Việc dở:** tệp chưa lưu hoặc chưa có đường dẫn, hộp thoại hay menu Tệp đang mở, đang gõ hoặc kéo, lệnh đang chạy (nén, OCR, làm sạch, in…), và **còn lịch sử hoàn tác**. Lần chuyển bản không giữ được Ctrl+Z, nên tự ý chuyển lúc này sẽ làm mất nó mà người dùng không biết.

Cài hỏng thì giữ bản cũ và im lặng: không báo lỗi, không hẹn nhắc.

### 2. Chuyển sang bản mới sau khi tự cài

Cửa sổ đang mở chỉ chuyển khi máy vẫn rảnh và không có việc dở. Người dùng quay lại giữa chừng thì cửa sổ ở nguyên bản cũ tới lần rảnh sau, hoặc tới khi đóng app. Trong lúc đó thanh dưới không hiện gì. Người dùng tự bấm cập nhật thì mọi thứ như trước.

### 3. Dòng “Đã cập nhật lên bản X”

- Chỉ khi bản đang chạy do máy tự cài.
- Hiện ở thanh dưới, chỗ của nút cập nhật, từ lần đầu người dùng chạm chuột hay bàn phím vào cửa sổ. Tự ẩn sau 20 giây.
- Mỗi tài khoản Windows thấy một lần cho mỗi bản, chỉ ở một cửa sổ.

### 4. Nhắc

- Mốc chờ là lúc máy bắt đầu có bản chờ cài, tính theo bản đang chạy. Bản mới hơn tới sau không đặt lại mốc. Cài xong, hoặc trang tải báo không còn bản mới, thì xoá mốc.
- Đủ 7 ngày kể từ mốc mới bật cửa sổ. “Nhắc sau” hẹn 7 ngày.
- `status.json` có thêm trường tuỳ chọn `app.urgent_before`. Bản đang chạy thấp hơn số này thì bản chờ cài là khẩn: bật cửa sổ ngay, “Nhắc sau” hẹn 1 ngày. Chỉ khi `urgent_before` tăng so với lần bấm “Nhắc sau” thì mới nhắc trước hẹn. Giá trị sai khuôn thì bỏ qua, coi như không có.
- Người dùng tắt “Nhắc khi có bản mới” thì không bao giờ có cửa sổ, kể cả bản khẩn. Bản mới vẫn tự cài. Muốn không tự cài thì tắt ô “tự động”.
- Nút “Có bản X · Cập nhật” ở thanh dưới chỉ hiện khi đã đến hạn nhắc, hoặc khi máy này không tự cài được (chế độ `self`, hoặc đã tắt “tự động”).
- Tệp `update_remind.json` của bản cũ vẫn đọc được.

### 5. Kênh thử

- Có tệp thường `%ProgramData%\RustPDF\kenh-thu` thì tác vụ hệ thống đọc `status.json` trước, rồi đọc thêm `status-thu.json` cạnh đó và dùng bên có số bản cao hơn. Thư mục này chỉ SYSTEM và quản trị viên ghi được.
- Không có tệp đó thì không bao giờ gọi `status-thu.json`.
- `status.json` lỗi thì lượt kiểm tra lỗi như trước. `status-thu.json` thiếu, sai khuôn, hay bộ cài thử tải hỏng thì bỏ qua và dùng `status.json`.
- `urgent_before` lấy giá trị cao hơn trong hai tệp.

### 6. Máy cài ngoài Program Files (`self`)

Không có tác vụ quyền hệ thống nên không tự cài. Máy này chỉ theo luật nhắc ở mục 4.

## Đã cân nhắc

| Cách | Kết luận |
|---|---|
| Hỏi tác vụ hệ thống xem app có mở không bằng mutex | Bỏ. Mutex `Local\` chỉ thấy trong một phiên đăng nhập, và bản cũ không có. Đếm tiến trình thấy đủ mọi phiên |
| Cài ngay khi đóng cửa sổ cuối | Bỏ. Người dùng hay đóng tệp này rồi mở tệp khác liền, dễ trúng lúc đang thay tệp. Tác vụ chạy lúc bật máy và mỗi 6 giờ là đủ |
| Chỉ tự cài khi vừa hỏi được trang tải trong cùng lượt | Bỏ. Lúc bật máy thường chưa có mạng mà lại là lúc cài tốt nhất. Dùng mốc xác nhận trong 24 giờ |

## Kiểm thử

- Rust: từng luật ở trên, gồm thời gian lệch (đồng hồ lùi), tệp trạng thái của bản cũ, kênh thử, hai yêu cầu cài cùng lúc.
- Giao diện (E2E): không gửi yêu cầu khi có việc dở, chờ máy rảnh mới chuyển, dòng báo hiện một lần, nút ở thanh dưới theo hạn nhắc.
- Tập dượt bằng bộ cài thử: app đóng; app mở lúc máy đang dùng rồi để rảnh; còn tệp chưa lưu; bấm “Nhắc sau” rồi ra bản mới hơn; bản khẩn.
