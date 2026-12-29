<div align="center">
  <img src="public/logo.png" width="84" alt="Logo RustPDF" />
  <h1>RustPDF</h1>
  <p><strong>Phần mềm đọc, chỉnh sửa nội dung thật PDF &amp; Markdown, nén chặt theo dung lượng, đo đạc CAD và bảo mật trên Windows — xây dựng bằng Rust thuần &amp; Google PDFium.</strong></p>

  <p>
    <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue.svg" alt="Giấy phép: MIT" /></a>
    <img src="https://img.shields.io/badge/Platform-Windows%2010%2F11%20x64-0078D6?logo=windows&logoColor=white" alt="Nền tảng: Windows 10/11 x64" />
    <img src="https://img.shields.io/badge/Core-Rust%20%2B%20PDFium-EA580C?logo=rust&logoColor=white" alt="Lõi: Rust + PDFium" />
    <img src="https://img.shields.io/badge/Framework-Tauri%20v2-24C8DB?logo=tauri&logoColor=white" alt="Khung ứng dụng: Tauri v2" />
    <a href="https://rustpdf.twan.io.vn/"><img src="https://img.shields.io/badge/Download-v1.0.4%20Setup-16A34A?logo=windows&logoColor=white" alt="Tải về v1.0.4" /></a>
    <img src="https://img.shields.io/badge/Installer-~20%20MB-16A34A" alt="Bộ cài: ~20 MB" />
    <img src="https://img.shields.io/badge/Tests-448%20Rust%20%C2%B7%2040%20E2E-10B981" alt="Kiểm thử: 448 Rust · 40 E2E" />
  </p>

  <p>
    <a href="README.md">🇬🇧 English</a> · <strong>🇻🇳 Tiếng Việt</strong>
  </p>

  <p>
    <a href="#giao-diện-thực-tế">Giao diện</a> ·
    <a href="#vì-sao-chọn-rustpdf">Điểm nổi bật</a> ·
    <a href="#tính-năng-toàn-diện">Tính năng</a> ·
    <a href="#kiến-trúc-hệ-thống">Kiến trúc</a> ·
    <a href="#biên-dịch-từ-mã-nguồn">Biên dịch</a> ·
    <a href="#phím-tắt">Phím tắt</a> ·
    <a href="CONTRIBUTING.md">Đóng góp</a>
  </p>
</div>

---

## Giao diện thực tế

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/hero-light-vi.png" alt="Giao diện Ribbon Desktop của RustPDF — Chế độ Sáng (Tiếng Việt)" />
      <br /><sub><strong>Không gian làm việc Ribbon &amp; Đa thẻ</strong> — Chế độ Sáng (Tiếng Việt): nút xếp theo việc, biểu tượng hai màu, trang thu nhỏ bên trái, nhiều tệp mở trong thẻ</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/hero-dark-en.png" alt="Chế độ Tối & Đo đạc bản vẽ CAD đồng bộ Windows 11 DWM (Tiếng Anh)" />
      <br /><sub><strong>Chế độ Tối &amp; Đo đạc bản vẽ CAD</strong> — Giao diện tiếng Anh: đo khoảng cách, diện tích ngay trên mặt bằng tỷ lệ 1:100</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/print-duplex-vi.png" alt="Hộp thoại in vector Win32 GDI hỗ trợ in 2 mặt DEVMODEW và xem trước trực tiếp" />
      <br /><sub><strong>In vector Win32 GDI &amp; In 2 mặt thật</strong> — Xem trước bản in A4 trực tiếp 2 cột kèm <code>DEVMODEW</code> In 1 mặt / 2 mặt lật cạnh dài &amp; cạnh ngắn</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/shape-text-inspector.png" alt="Hình khối không màu tô/viền và ghi chữ Unicode căn 2 chiều trong hình" />
      <br /><sub><strong>Chữ trong hình &amp; Khung trong suốt</strong> — Chọn Không màu cho tô/viền và căn chữ Unicode 2 chiều tự đồng bộ khi di chuyển/co giãn</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/merge-files-vi.png" alt="Cửa sổ Gộp tệp hiện trang đầu, số trang và nút đổi chỗ của từng tệp" />
      <br /><sub><strong>Gộp tệp</strong> — Tệp xếp theo tên, hiện trang đầu và số trang; kéo hoặc bấm mũi tên để đổi chỗ, thêm được cả thẻ đang mở</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/combine-pages-vi.png" alt="Cửa sổ Ghép trang với các thẻ đang mở bên trái và tệp mới bên phải" />
      <br /><sub><strong>Ghép trang</strong> — Nhặt từng trang từ các thẻ đang mở bên trái, sắp thành tệp mới bên phải</sub>
    </td>
  </tr>
</table>

---

## Vì sao chọn RustPDF?

Phần lớn công cụ PDF trên desktop hiện nay hoặc quá nặng nề do đóng gói Electron/PDF.js hàng trăm MB, hoặc khóa các tính năng thiết yếu như sửa chữ thật, xóa mật hay ký số sau tường phí. **RustPDF** được thiết kế thuần bản địa cho Windows với tốc độ cao, dung lượng siêu gọn và xử lý **100% ngoại tuyến**:

| Ưu điểm cốt lõi | Giá trị mang lại |
| :--- | :--- |
| **Bộ cài độc lập chỉ ~20 MB** | Một tệp cài đặt NSIS duy nhất (`RustPDF_1.0.4_x64-setup.exe`) chứa đầy đủ nhân Rust, `pdfium.dll`, bộ OCR Tesseract 5.5 Tiếng Việt + Tiếng Anh tích hợp sẵn, nén chặt `< X` dung lượng (`mozjpeg-rs`, `fax`, `zopfli`), đọc/sửa/xuất PDF cho `.md` và tiện ích xem trước Explorer — hoàn toàn không cần Electron, `PDF.js`, Python hay .NET. |
| **100% Rust thuần + PDFium FFI** | Kết nối trực tiếp Google PDFium qua `libloading` FFI, tuần tự hóa an toàn bằng `PDFIUM_LOCK`, bộ nhớ đệm LRU `OwnedDoc`, xử lý bất đồng bộ `spawn_blocking`, giải mã ảnh đa định dạng thuần Rust (gồm cả **AVIF** qua `av1oxide`) và truyền ảnh nhị phân không qua Base64. |
| **Lõi chỉnh sửa & bảo mật thật** | Chỉnh sửa đối tượng chữ thật hỗ trợ tiếng Việt Unicode bằng phông CID TrueType (không vẽ hộp trắng che chữ), xóa mật phá hủy hoàn toàn văn bản & điểm ảnh, ký số chuẩn PKCS#7 / X.509. |
| **OCR Tiếng Việt & Tiếng Anh tích hợp sẵn** | Đóng gói sẵn **Tesseract 5.5** (`vie.traineddata` + `eng.traineddata`) chạy 100% ngoại tuyến ngay khi cài xong (kèm tự động dự phòng `Windows.Media.Ocr`) — không cần cài thêm gói ngôn ngữ Windows. |
| **In vector GDI bản địa** | Gửi lệnh in vector thẳng xuống HDC máy in Windows kèm cấu hình phần cứng `DEVMODEW` (in 2 mặt lật cạnh dài/ngắn, N-Up, thang độ xám) sắc nét tối đa. |
| **Tích hợp Windows Explorer** | Đi kèm COM DLL viết bằng Rust thuần (`rustpdf_shell_preview.dll`) cung cấp ảnh thu nhỏ và khung xem trước trực tiếp trong File Explorer, tự động cài toàn máy vào `C:\Program Files\RustPDF` qua bộ cài NSIS và hỗ trợ quản lý HKCU ngay trong ứng dụng. |

---

## Tính năng toàn diện

### 1. Xem tài liệu, Điều hướng & Bảo vệ Đa thẻ
- **Thanh công cụ xếp theo việc:** Sáu thẻ (*Trang chủ*, *Chỉnh sửa*, *Đánh dấu*, *Trang*, *Gộp & Tách*, *Bảo mật & Ký số*), mỗi công cụ nằm đúng một chỗ. Công cụ chính là nút lớn, công cụ phụ là nút nhỏ xếp hai hàng, đều dùng biểu tượng hai màu. Cửa sổ hẹp thì nút thu về biểu tượng, rê chuột hiện tên, không bị tràn ra ngoài. **Kéo trang** và **Chọn chữ** có ở mọi thẻ, cả thanh có thể thu gọn.
- **Cửa sổ không viền kiểu Windows 11:** Một thanh tiêu đề gồm các nút truy cập nhanh, tên tệp, ô tìm kiếm (`Ctrl+F`), nút bật tắt bảng, đổi ngôn ngữ và đổi nền. Menu **Tệp** mở màn hình nhiều mục. Màn hình Bắt đầu có ba nút (*Mở tệp*, *Tạo PDF*, *Tạo Markdown*) và danh sách tệp mở gần đây.
- **Hai chế độ cuộn & Kéo thả khung nhìn trang bên trái:** Chuyển đổi tức thì giữa **Cuộn liên tục** và **Từng trang**; cầm kéo trực tiếp khung cam ở bảng Trang bên trái lên/xuống để cuộn mượt tài liệu 60fps kèm tự động cuộn tiếp khi kéo tới mép trên/dưới.
- **Trình chiếu toàn màn hình (`F11`):** Bật toàn màn hình Windows bản địa từ phím `F11`, nút **Trình chiếu** trên Ribbon hoặc thanh trạng thái trên nền tối `#0b0d12` kèm thanh điều khiển nổi tự ẩn, điều hướng slide bằng bàn phím (`Mũi tên`, `Space`, `Enter`, `Home`/`End`, `Esc`) và khôi phục nguyên trạng khi thoát.
- **Hiển thị siêu nét >200% bằng kỹ thuật chia ô (Viewport Tiling):** Giữ lớp nền toàn trang ở mức tối ưu 12 MP để chạm cache tức thì, gửi ảnh trang ra màn hình ở dạng nén không mất dữ liệu (nhảy trang nhanh hơn, tốn ít bộ nhớ hơn), đồng thời render lớp chi tiết vùng nhìn thấy (tối đa 6 MP/tile) khi phóng đại sâu kết hợp giải mã ảnh ngoài DOM (`Image().decode()`) loại bỏ hoàn toàn hiện tượng nhấp nháy.
- **Cập nhật ngầm liền mạch:** Bản mới được kiểm tra toàn vẹn rồi tự cài lặng lẽ khi đóng RustPDF, hoặc khi máy đang rảnh và không còn việc dở hay lịch sử hoàn tác; cửa sổ đang mở chuyển sang bản mới với đủ các thẻ và chỉ báo một lần ở thanh trạng thái. Hộp nhắc cách nhau 7 ngày, trừ bản khẩn. Muốn cài ngay thì bấm **Cập nhật ngay** trong **Tệp → Cập nhật**; tự cập nhật và nhắc cập nhật bật tắt riêng, không gửi dữ liệu người dùng.
- **Kéo giãn khung làm việc 60fps:** Bảng điều hướng (Trang thu nhỏ & Mục lục) và Bảng thuộc tính co giãn mượt qua biến CSS mà không gây re-render giao diện.
- **Chọn và sao chép chữ thẳng trong ảnh & trang scan:** Bôi chọn, tô sáng, gạch chân và sao chép (`Ctrl+C`) chữ tiếng Việt, tiếng Anh trực tiếp trên trang ảnh hoặc ảnh chụp màn hình nhúng trong trang — nhận dạng ngầm trong bộ nhớ, không làm thay đổi tệp PDF hay chuyển sang trạng thái chưa lưu.
- **Tìm kiếm thông minh song ngữ, tự động OCR & Mục lục:** Tìm kiếm không phân biệt hoa/thường & có dấu/không dấu tiếng Việt, gợi ý từ gần đúng (*Damerau-Levenshtein + Jaro-Winkler*), tự động chạy OCR trên trang ảnh scan, chuyển đổi **Tệp này ↔ Tất cả thẻ** với nhóm kết quả thu gọn/mở rộng theo từng thẻ, chế độ **Đọc cuộn chữ (Reflow Reader)** và cây Mục lục phân cấp.
- **Song ngữ 100% & Đồng bộ giao diện Windows 11:** Chuyển đổi mượt mà giữa **Tiếng Anh / Tiếng Việt** (`src/i18n/vi.ts`) cùng hai chế độ **Sáng / Tối** (mặc định **Sáng + Tiếng Anh**, tự lưu lựa chọn cuối vào `%APPDATA%\RustPDF\preferences.json` và `localStorage`), đồng bộ bo góc & viền cửa sổ Windows 11 qua Win32 DWM ngay từ khung hình đầu tiên.
- **Kéo thả thẻ xuyên cửa sổ & An toàn đa thẻ:** Kéo thả sắp xếp lại thứ tự thẻ, kéo tách ra cửa sổ mới, kéo thẻ sang cửa sổ RustPDF khác để nhập thẻ, hoặc **kéo cả cửa sổ thả vào thanh thẻ của cửa sổ kia** để gộp toàn bộ thẻ không mất dữ liệu qua Named Pipe IPC; tự thêm thẻ khi mở từ Explorer (single-instance), menu chuột phải trên thẻ, chống mở trùng và cảnh báo chưa lưu đầy đủ.

- **Thước kẻ, Lưới khung nhìn & Đường dẫn căn lề:** Bật/tắt thước kẻ mép trang (`Ctrl+R`, hỗ trợ đơn vị `mm`, `cm`, `in`, `pt`) và lưới trên khung nhìn (`Ctrl+U`), kéo đường dẫn dọc/ngang trực tiếp từ thước và tự động bắt dính (snap) vào lưới, đường dẫn cũng như mép trang khi kéo/co giãn đối tượng.

### 2. Chỉnh sửa nội dung PDF thật
- **Công cụ Sửa đối tượng hợp nhất & Trình sửa chữ WYSIWYG tại chỗ:** Chọn, rê chuột, kéo thả, co giãn, xoay, lật và khoanh chọn nhiều đối tượng cùng lúc cho **mọi loại đối tượng (gồm cả chữ)** trong **Sửa đối tượng** với viền chọn `1px` sắc nét, tay nắm `7×7px`, kéo ra ngoài mép trang + tự bắt dính mép, hình khối mở rộng (chữ nhật bo góc, elip, đường thẳng, mũi tên, nét đứt/đầu mút/góc nối) và đổi thứ tự lớp; trong khi **Sửa văn bản** và **Sửa đoạn văn** tập trung sửa chữ trực tiếp có mặt nạ che chữ gốc với 8 tay nắm co giãn khung xuống dòng và 4 cạnh viền kéo di chuyển khung, kèm con trỏ thông minh theo ngữ cảnh.
- **Cắt khối & ghép khối chữ:** Rê chuột vào giữa hai dòng hoặc hai chữ rồi bấm để cắt khối ngay tại đó, hoặc chọn nhiều khối để ghép lại. Sửa một dòng không làm xô các dòng khác, ký tự mà phông không có được lấy từ phông khác trên máy.
- **Sửa chữ tiếng Việt Unicode thật & Đổi màu chữ không phình tệp:** Xóa hoàn toàn đối tượng văn bản cũ và tạo đối tượng Unicode mới từ phông `.ttf` hệ thống (hỗ trợ đầy đủ dấu tiếng Việt, xuống dòng nhiều dòng `\n`, xóa sạch khi bỏ trống — **tuyệt đối không dùng hộp chữ nhật trắng che chữ cũ**); khi chỉ đổi màu chữ sẽ cập nhật trực tiếp tại chỗ với **0 KB phình phông chữ**.
- **Tự động dàn đoạn văn (Paragraph Reflow):** Tự ghép liền các mảnh âm tiết tiếng Việt sát nhau không chèn khoảng trắng thừa, gom nhóm thành đoạn văn hoàn chỉnh, tự xuống dòng theo bề rộng cột khi chỉnh sửa và tùy chọn tự đẩy nội dung phía dưới xuống (`push_below`) khi đoạn văn dài ra.
- **Nhận diện trang ảnh quét (Scan) thông minh:** Tự động lọc bỏ lớp chữ OCR ẩn (`3 Tr`) hoặc chữ bị ảnh che khỏi chế độ *Sửa văn bản* kèm dải nhắc ngắn gọn và nút **Chọn chữ để copy** chuyển thẳng sang chế độ Chọn chữ, đồng thời giữ nguyên bôi đen, sao chép và tìm kiếm bình thường.
- **Tô & Viền Không màu (Trong suốt):** Bật/tắt chế độ *Không màu* độc lập cho Màu tô và Màu viền — hỗ trợ tạo khung văn bản hoàn toàn trong suốt không viền và bảo toàn nguyên vẹn khi lưu/mở lại tệp.
- **Ghi chữ Unicode vào hình & Căn 2 chiều:** Nhập văn bản nhiều dòng trực tiếp bên trong hình khối với **9 vị trí căn lề 2 chiều** (`Trái / Giữa / Phải` × `Trên / Giữa / Dưới`), lưu bền vững trong luồng PDF Marked Content (`/RustPDFShape` & `/RustPDFShapeText`). Chữ tự dàn lại khi kéo/co giãn hình, đi theo khi đổi lớp, tự xóa sạch khi xóa hình và có thể **nhấp đúp trực tiếp trên trang** hoặc chỉnh tức thì tại Bảng thuộc tính.
- **Hỗ trợ mọi định dạng ảnh & Hoàn tác:** Chèn ảnh hỗ trợ đầy đủ **PNG, JPEG/JFIF, WebP, AVIF** (thuần Rust qua `av1oxide`), **BMP, GIF, TIFF, ICO, TGA, PNM, QOI** cùng **HEIC/HEIF** qua Windows WIC; vẽ hình chữ nhật, di chuyển/co giãn 4 góc, đổi thứ tự lớp (*Lên trên / Xuống dưới*) cùng lịch sử **Hoàn tác / Làm lại 20 bước (150 MB)**.

### 3. Đánh dấu, Con dấu & Đo đạc bản vẽ CAD
- **Chú thích chuẩn PDF (`FPDFAnnot_*`):** Tô sáng (Highlight), Gạch chân (Underline), Ghi chú dán (Sticky Note), Mũi tên chỉ dẫn, Ký tay tự do (Ink), **Bảng ký tay điện tử** chuyên dụng và **Đóng dấu ảnh** (mọi định dạng ảnh gồm AVIF/WebP) tích hợp tự động tách nền trắng có thanh trượt ngưỡng.
- **Tương tác trực tiếp & Gộp phẳng:** Nhấp chọn chú thích ngay trên trang để di chuyển, co giãn 4 góc, đổi màu, sửa nội dung ghi chú, nhấn `Delete` để xóa hoặc **Gộp phẳng (Flatten)** vĩnh viễn vào nội dung trang (từng trang hoặc toàn tài liệu).
- **Bộ công cụ đo đạc bản vẽ CAD:** Đo **Khoảng cách**, **Chu vi** và **Diện tích** trên bản vẽ kỹ thuật với tỷ lệ chuẩn (`1:1` đến `1:1000`), **hiệu chuẩn tỷ lệ 2 điểm** trực quan, chốt đa giác Diện tích/Chu vi linh hoạt bằng **4 cách** (`Enter`, nhấp lại đỉnh đầu, nhấp đúp hoặc nút `✓ Chốt (Enter)`; `Backspace` lùi 1 đỉnh, `Esc` hủy), nhãn kết quả sắc nét, sao chép nhanh và **Ghi cố định lên PDF**.

### 4. Tổ chức trang, Dàn trang in ấn, Nén & Chuyển đổi
- **Xưởng tổ chức trang (Organize Studio):** Giao diện lưới trực quan với **thanh công cụ icon đồng bộ Ribbon** (hover hiện tên đầy đủ), chọn trang chuẩn (**nhấp thường chọn 1 trang, giữ `Ctrl` chọn nhiều trang, giữ `Shift` chọn dải trang**), kéo thả đổi vị trí kèm **bóng đổ nổi & đường kẻ chèn dọc sắc nét**, **popover chèn trang trắng A4/A3 trước hoặc sau trang đang chọn**, hiển thị ảnh thu nhỏ thật cho tệp PDF/ảnh chèn vào (gồm cả AVIF/WebP), **Xoay tự động** ngay trong xưởng và **Trích xuất trang mở trực tiếp thành thẻ mới chưa lưu**.
- **Thêm trang, Xóa trang & Xóa trang trắng trực tiếp:** Chèn trang trắng ngay sau hoặc trước trang đang xem theo đúng khổ và chiều hiển thị, xóa nhanh trang đang xem bằng một lần bấm, hoặc tự động tìm trang trắng và trang gần trắng (bỏ qua bụi giấy, lỗ đục, bóng mép scan nhưng luôn giữ trang có chữ, chữ ký/dấu mờ, ghi chú, ô biểu mẫu hay chữ ký số) để xem trước hai cột rồi xóa từng trang hoặc xóa hết trong một bước hoàn tác — sửa ngay trong tệp nên giữ nguyên mục lục, biểu mẫu, thông tin tệp và mật khẩu.
- **Cắt xén, Chia trang & Đổi khổ giấy:** Cắt lề trực quan (`CropBox`) cho một hoặc toàn bộ trang, **Chia lưới vector** (`A3 → 2×A4`, cắt đôi dọc, chia `2×2`), **Đổi khổ giấy** (`A4`, `A3`, `US Letter` theo chế độ Vừa khít / Phủ kín / Kéo giãn) và **Xoay tự động thông minh** theo chiều văn bản.
- **Gộp tệp:** Gộp PDF, ảnh (đủ mọi định dạng gồm AVIF/WebP) và các thẻ đang mở thành một thẻ mới chưa lưu. Thêm nhiều tệp cùng lúc thì xếp theo tên, `2` đứng trước `10`; đổi chỗ bằng cách kéo, bấm mũi tên hoặc `Alt+↑/↓`. Mỗi dòng hiện trang đầu và số trang, tệp có mật khẩu thì hỏi ngay tại dòng đó, thẻ đang mở được gộp cả phần sửa chưa lưu. Trang giữ nguyên chất lượng gốc, hoặc chuyển thành ảnh 200 DPI mà vẫn giữ hình chữ ký.
- **Tách & Trích xuất:** Tách tệp theo số trang cố định, hoặc trích một dải trang ra thẻ mới.
- **Ghép trang từ các thẻ đang mở:** Mở cửa sổ hai cột từ **Gộp & Tách → Ghép trang**, nhấp phải vào thẻ PDF hoặc **Tệp → Tạo mới** để nhặt, lặp lại, xoay và kéo thả trang từ nhiều thẻ PDF đang mở thành một thẻ mới chưa lưu (`Ghép yyyy-mm-dd.pdf`) mà không thay đổi các thẻ nguồn — giữ nguyên sửa đổi chưa lưu, chú thích, ô biểu mẫu đã điền, hình chữ ký và mật khẩu của nguồn được bảo vệ đầu tiên theo thứ tự trang, đồng thời không phình dung lượng khi ghép xen kẽ.
- **Ảnh thành scan:** Chuyển ảnh chụp giấy tờ bằng điện thoại thành tệp PDF sạch như bản scan (mở thẳng trong thẻ mới chưa lưu) với tự động tìm bốn góc tờ giấy, kéo chỉnh góc/cạnh kèm kính lúp phóng to, khử bóng tay và ánh sáng lệch, làm sạch sắc nét (giữ màu dấu đỏ, chữ ký xanh) hoặc giữ ảnh màu, đồng thời loại bỏ hoàn toàn siêu dữ liệu EXIF/GPS — mở nhanh từ **Trang chủ → Ảnh thành scan**, **Tệp → Tạo mới**, hoặc kéo thả ảnh trực tiếp vào cửa sổ.
- **Dàn trang in ấn có xem trước trực tiếp & Đánh số trang phong phú:**
  - **Nhiều trang/tờ (N-Up `2 / 4 / 6 / 9`) & Đóng sách gấp đôi (Booklet):** Hộp thoại 2 cột tràn hết chiều cao có **xem trước trực tiếp toàn bộ tờ in** (nạp đầy đủ thumbnail cả trang đầu lẫn trang cuối ở chế độ Đóng sách), thẻ chọn bố cục trực quan, chọn khổ giấy (`A4 / A3 / Letter`), chỉnh lề/khe trang, thanh trượt lề gáy, đường gấp nét đứt và chiều đóng gáy Trái→Phải / Phải→Trái — tạo thẳng ra thẻ mới.
  - **Đánh số trang tự động:** **14 định dạng phổ biến có ví dụ hiển thị ngay** (`1`, `1/N`, `Trang 1/N`, `Trang 1 của N`, `- 1 -`, `— 1 —`, `[1]`, `01 / N`, số La Mã `i`/`I`, chữ cái `A`) + mẫu tùy chỉnh hỗ trợ chèn nhanh token (`{n}`, `{total}`, `{n:02}`, `{n:03}`, `{roman}`, `{ROMAN}`, `{alpha}`, `{ALPHA}`), **đủ 6 vị trí** (`Trên/Dưới × Trái/Giữa/Phải`) kèm **trang minh họa tương tác 6 điểm**, chỉnh cỡ chữ, cách mép và màu chữ; cùng công cụ **Hình mờ (Watermark)** nghiêng tùy chỉnh.
- **Nén PDF chặt `< X` theo dung lượng chỉ định:** Quy trình 4 tầng thuần Rust gồm khử trùng lặp luồng XObject/phông bằng SHA-256, dọn siêu dữ liệu/ảnh nháp/`PieceInfo`, nén luồng phi ảnh bằng `zopfli`, mã hóa lại ảnh bằng `mozjpeg-rs` (Baseline/Trellis/Đen trắng), nén scan 1-bit CCITT Group 4 qua `fax` với ngưỡng Otsu và dò tìm nhị phân + Log-Secant song song `rayon` theo DPI hiển thị, luôn kiểm tra mở đọc lại bằng PDFium. Giao diện tối giản gồm các mức `< 500 KB`, `< 1 MB`, `< 2 MB`, `< 5 MB`, `< 10 MB` (canh sẵn thấp hơn ngưỡng ~5,5% để đạt cả giới hạn `1024` lẫn `1000` trên cổng nộp hồ sơ) cùng nút **Tùy chọn** mở thanh nhập riêng khi cần (tính năng xuất ảnh PNG/JPEG giữ nguyên chọn DPI).
- **Xuất tệp & Lưu thành 4 biến thể:** Xuất từng trang sang ảnh **PNG**, **JPEG** hoặc trích xuất văn bản **UTF-8 TXT**; lưu tài liệu qua menu Backstage dưới 4 dạng: **PDF Tiêu chuẩn**, **PDF Đã gộp phẳng**, **PDF Đã nén dung lượng** và **PDF Bảo vệ bằng mật khẩu**.

### 5. In vector bản địa, Bảo mật, Ký số PKI, OCR & Tích hợp Windows
- **Hộp thoại In 2 cột & In 2 mặt thật (`DEVMODEW`):** Chọn phạm vi trang tùy biến (`1, 3-5, 8`), tập con chẵn/lẻ, in ngược, thang độ xám, tỷ lệ hoặc N-Up `1/2/4` trang/tờ, chọn hướng giấy, chọn có in chú thích hay không và điều khiển trực tiếp phần cứng **In 1 mặt / In 2 mặt** (*Lật theo cạnh dài* / *Lật theo cạnh ngắn*) qua Win32 GDI vector.
- **Bảo mật AES-128 & Thông tin tệp:** Xem/sửa siêu dữ liệu (*Tiêu đề*, *Tác giả*, *Chủ đề*, *Từ khóa*) và đặt hoặc gỡ mật khẩu mở tệp mã hóa **AES-128**.
- **Ký số PKI đa chuẩn, Đối soát đa chữ ký nhiều lượt, Chuỗi tin cậy CA & Khôi phục bản gốc lúc ký:** Hiển thị và in đầy đủ mọi dấu chữ ký số `/Subtype /Widget` (`/FT /Sig`) và trường AcroForm qua PDFium `FPDF_FFLDraw`; ký số chuẩn ISO 32000 `/SubFilter /adbe.pkcs7.detached` (**Windows Certificate Store / USB Token**, tệp **`.pfx` / `.p12`** hoặc **Tự ký X.509**); xác minh **5 chuẩn chữ ký số** (`adbe.pkcs7.detached`, `ETSI.CAdES.detached`, `adbe.pkcs7.sha1`, dấu thời gian `ETSI.RFC3161`, `adbe.x509.rsa_sha1`) kèm kiểm tra chuỗi tin cậy **Windows Trusted Root CA** và đối soát biến đổi từng lượt ký theo chuẩn ISO 32000-1 / `/DocMDP` (xác nhận hợp lệ tự nhiên cho văn bản ký nhiều bước nối tiếp mà không báo nhầm file bị sửa, đồng thời phát hiện nếu nội dung trang bị chỉnh sửa giữa các lượt ký), thanh trạng thái chữ ký trên trang, tab **Chữ ký** bên trái, nhấp trực tiếp vào khung chữ ký trên trang, tự động lưu tăng dần (`FPDF_INCREMENTAL`) với PDF đã ký và nút **Khôi phục bản gốc lúc ký**.
- **Xóa mật vĩnh viễn (Permanent Redaction):** Khoanh vùng che đen hoặc che trắng để xóa vĩnh viễn các đối tượng chữ/vector chồng lấp và tẩy trực tiếp điểm ảnh trong hình ảnh bên dưới.
- **OCR Tiếng Việt & Tiếng Anh tích hợp sẵn:** Tích hợp sẵn **Tesseract 5.5** (`vie.traineddata` + `eng.traineddata`, chạy ngoại tuyến hoàn toàn không cần cài gói ngôn ngữ Windows) kèm tự động dự phòng `Windows.Media.Ocr` — cho phép bôi chọn và sao chép chữ trực tiếp trên ảnh trong bộ nhớ không sửa tệp, tùy chọn nhúng lớp văn bản tìm kiếm ẩn (`Searchable PDF`) và tự động chạy khi tìm kiếm thông minh. Chữ trên nền tô màu và trang chỉ có vài chữ như trang bìa cũng đọc được.
- **Tự động đặt trình mở PDF mặc định & Xem trước Windows Explorer:** Bộ cài NSIS chế độ toàn máy (`perMachine`, `src-tauri/nsis/hooks.nsh`) cài vào `C:\Program Files\RustPDF` và tự động đăng ký `RustPDF.Document`, `RegisteredApplications` + `Capabilities` chuẩn Windows 10/11, biểu tượng tệp `.pdf` riêng cùng COM DLL xem trước Explorer (`rustpdf_shell_preview.dll`) trên `HKLM` cho mọi tài khoản Windows (tự mở thẳng mục RustPDF trong Windows Default Apps nếu `UserChoice` đang bị khóa bởi ứng dụng khác), kèm nút quản lý 1 chạm ngay trong **Tệp → Xem trước Explorer** và màn hình Bắt đầu.

### 6. Đọc, Chỉnh sửa & Xuất PDF cho Markdown (`.md`)
- **Không gian làm việc `.md` / `.markdown` đa thẻ:** Mở, đọc và chỉnh sửa trực tiếp tệp Markdown cạnh tài liệu PDF với 3 chế độ **Trình đọc (Reader)**, **Mã nguồn (Source — CodeMirror 6)** và **Song song (Split)** có cuộn đồng bộ 2 chiều, cây mục lục, tự động theo dõi thay đổi trên ổ đĩa và phóng to ảnh.
- **Hiển thị kỹ thuật phong phú & Xuất PDF tùy biến:** Hỗ trợ GFM Markdown (`markdown-it` + DOMPurify), tô màu mã nguồn (`highlight.js`), công thức toán **KaTeX** và sơ đồ **Mermaid**; xuất thẳng ra PDF bản địa với tùy chọn lề trang, khổ giấy, đầu/chân trang và mục lục.
- **Biểu tượng tệp `.md` xanh riêng biệt:** Tích hợp biểu tượng tệp Markdown màu xanh riêng (`rustpdf-md.ico`) và liên kết `RustPDF.Markdown` giúp phân biệt rõ ràng `.md` và `.pdf` ngay trong Windows Explorer.

---

## Kiến trúc hệ thống

```mermaid
flowchart LR
    UI["Giao diện React 18 + TypeScript\n(Desktop Ribbon, Backstage, Canvas 60fps, Markdown)"]
    IPC["Vỏ ứng dụng Tauri v2\n(Lệnh bất đồng bộ spawn_blocking + Binary IPC)"]
    CORE["crates/pdf-core\n(Lõi PDF Rust thuần & DocumentManager)"]
    PDFIUM["Google PDFium\n(pdfium.dll qua libloading FFI)"]
    TESS["Tesseract 5.5 + av1oxide\n(OCR vie/eng tích hợp · AVIF thuần Rust)"]
    COMP["mozjpeg-rs · fax G4 · zopfli · rayon\n(Nén PDF chặt < X dung lượng)"]
    LOPDF["lopdf\n(Nén cấu trúc · AES-128 · PKCS#7)"]
    WIN["API Windows bản địa\n(Win32 GDI/Winspool · Crypt32 · WinRT OCR/WIC · DWM)"]
    SHELL["crates/shell-preview\n(COM DLL Explorer IThumbnailProvider & IPreviewHandler)"]

    UI <-->|"Lệnh JSON & Ảnh PNG/JPEG nhị phân"| IPC
    IPC --> CORE
    CORE --> PDFIUM
    CORE --> TESS
    CORE --> COMP
    CORE --> LOPDF
    CORE --> WIN
    SHELL --> PDFIUM
    SHELL --> WIN
```

### Cấu trúc thư mục dự án

```text
rustpdf/
├── crates/
│   ├── pdf-core/            # Lõi xử lý PDF thuần Rust (FFI, tọa độ, render, image_decode, search,
│   │                        # sửa chữ/đối tượng, reflow, chú thích, tổ chức trang, tìm trang trắng,
│   │                        # dàn trang, in, bảo mật, nén < X, ký số, xóa mật, OCR)
│   └── shell-preview/       # Tiện ích COM DLL cho Windows Explorer (IThumbnailProvider & IPreviewHandler)
├── src-tauri/               # Vỏ Tauri v2, IPC bất đồng bộ, markdown.rs, md_export.rs, window_ipc, NSIS
├── src/                     # Giao diện React 18 + TypeScript + Vite
│   ├── api/                 # pdfApi.ts, mdApi.ts & renderCache.ts (bộ đệm Blob LRU xuyên thẻ)
│   ├── components/          # Ribbon (RibbonGroup, RibbonIcon), FileBackstage, PageCanvas, LeftSidebar, RightInspector,
│   │                        # OrganizeStudio, CombinePagesStudio, pageGridShared, BlankPagesModal,
│   │                        # MergeFilesStudio, ScanCleanModal, PhotoScanModal, PrintModal,
│   │                        # SignSecurityModal, CompressPanel, ToolModals
│   ├── markdown/            # MarkdownWorkspace, MarkdownEditor, MarkdownExportModal, mdParser, mdPrintTemplate
│   ├── i18n/vi.ts           # Từ điển song ngữ hoàn chỉnh (Việt / Anh)
│   └── styles/app.css       # Giao diện Sáng/Tối & bố cục co giãn 60fps bằng biến CSS
├── scripts/                 # fetch-pdfium.ps1, fetch-ocr.ps1, build-release.ps1, e2e-full.mjs, e2e-parallel.mjs, edge-profile.mjs
├── resources/               # Thư viện pdfium.dll & Tesseract 5.5 + tessdata, Shell DLL, icon .pdf/.md
├── docs/
│   ├── ARCHITECTURE.md      # Tài liệu kiến trúc kỹ thuật chi tiết
│   └── screenshots/         # Ảnh chụp màn hình độ phân giải cao
├── CONTRIBUTING.md          # Hướng dẫn phát triển, quy chuẩn i18n, kiểm thử & gửi PR
├── THIRD_PARTY_NOTICES.md   # Ghi nhận bản quyền mã nguồn mở bên thứ ba
└── LICENSE                  # Giấy phép MIT
```

Xem chi tiết kỹ thuật về cơ chế khóa `PDFIUM_LOCK`, toán học tọa độ `/Rotate` & `CropBox`, render ô chi tiết >200%, luồng Marked Content cho chữ trong hình, in hai mặt `DEVMODEW` và COM Shell Extension tại **[`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md)**.

---

## Biên dịch từ mã nguồn

### Yêu cầu môi trường (Windows 10/11 x64)
- **Rust** (`stable-x86_64-pc-windows-msvc`) cài qua [rustup.rs](https://rustup.rs)
- **Node.js 20+** và **pnpm 9+**
- **Visual Studio 2022 C++ Build Tools** (gói *Desktop development with C++*)

### Khởi chạy phát triển

```powershell
# 1. Tải thư viện Google PDFium & bộ OCR Tesseract 5.5 Tiếng Việt/Tiếng Anh
pwsh -NoProfile -ExecutionPolicy Bypass -File scripts/fetch-pdfium.ps1
pwsh -NoProfile -ExecutionPolicy Bypass -File scripts/fetch-ocr.ps1

# 2. Cài đặt các gói giao diện
pnpm install

# 3. Chạy chế độ phát triển (Vite HMR + cửa sổ Tauri)
pnpm tauri dev
```

### Đóng gói bản phát hành (Một lệnh duy nhất)

Tự động biên dịch `rustpdf_shell_preview.dll`, tải PDFium + Tesseract OCR nếu chưa có, đóng gói giao diện, biên dịch `rustpdf.exe` tối ưu và tạo bộ cài đặt NSIS độc lập (`target/release/bundle/nsis/RustPDF_1.0.4_x64-setup.exe`):

```powershell
pwsh -NoProfile -ExecutionPolicy Bypass -File scripts/build-release.ps1
```

### Kiểm thử

```powershell
# Kiểm tra kiểu TypeScript & đóng gói giao diện
pnpm exec tsc --noEmit && pnpm run build

# Chạy toàn bộ kiểm thử Rust trên cả 3 crate
# Lưu ý: chạy trong VS 2022 x64 Native Tools Command Prompt hoặc nạp vcvars64.bat trước
cargo test --workspace -- --nocapture

# Chạy bộ kiểm thử E2E toàn diện qua Edge CDP không giao diện (40 nhóm, 0 lỗi JS)
pnpm run test:e2e
# Vẫn các nhóm đó, chạy song song trên nhiều trình duyệt (khoảng một phút)
pnpm run test:e2e:parallel
```

---

## Phím tắt

| Phím tắt | Chức năng |
| :--- | :--- |
| `Ctrl + S` | Lưu tài liệu đang mở |
| `Ctrl + W` | Đóng thẻ hiện tại (hỏi lưu nếu có chỉnh sửa) |
| `Ctrl + F` | Tới ô tìm kiếm |
| `Ctrl + P` (`Enter` trong hộp thoại) | Mở hộp thoại In ấn có xem trước trực tiếp (nhấn `Enter` để in ngay) |
| `Ctrl + R` / `Ctrl + U` | Bật/tắt Thước kẻ mép trang / Lưới khung nhìn |
| `Ctrl + Z` / `Ctrl + Y` | Hoàn tác / Làm lại (tối đa 20 bước) |
| `Ctrl + C` | Sao chép văn bản đang chọn vào khay nhớ tạm |
| `Ctrl + Cuộn chuột` | Phóng to / Thu nhỏ mượt mà |
| `F11` | Bật/tắt chế độ Toàn màn hình trình chiếu (`Mũi tên`/`Space`/`Enter` chuyển trang, `Esc` để thoát) |
| `H` hoặc giữ `Space` | Bật nhanh chế độ **Kéo trang (Hand)** |
| `V` | Quay lại chế độ **Chọn chữ (Select)** |
| `Esc` | Đóng hộp thoại/menu, bỏ chọn hoặc thoát công cụ hiện tại |
| `Page Up` / `Page Down` | Chuyển tới trang trước / trang sau |
| `Phím mũi tên` (`Shift + Mũi tên`) | Dịch chuyển nhẹ đối tượng đang chọn (bước mịn khi giữ `Shift`) |
| `Delete` | Xóa đối tượng hoặc chú thích đang chọn |
| `Enter` / `Backspace` | Chốt hình đo Diện tích/Chu vi CAD / lùi 1 đỉnh khi đang vẽ |
| `Ctrl + Nhấp` / `Shift + Nhấp` | Chọn nhiều trang / chọn dải trang trong Tổ chức trang |
| `Nhấp đúp` | Mở trình sửa chữ nhanh trên khối chữ (Sửa văn bản / Sửa đoạn) hoặc trên hình khối (Sửa đối tượng) |
| `Ctrl + Enter` | Áp dụng nhanh nội dung trong khung nhập văn bản / chữ trong hình |

---

## Lộ trình phát triển

- **Hỗ trợ biểu mẫu AcroForms:** Điền biểu mẫu tương tác, hộp kiểm, danh sách chọn và tạo mới trường biểu mẫu.
- **So sánh tệp PDF trực quan (PDF Compare):** Đối chiếu hai phiên bản tài liệu song song hoặc chồng lớp kèm làm nổi bật điểm khác biệt.
- **Đánh dấu mây sửa đổi CAD (Revision Cloud):** Công cụ vẽ đám mây vector chuyên dụng cho rà soát bản vẽ kiến trúc & xây dựng.

---

## Đóng góp

Mọi đóng góp mã nguồn, báo lỗi hoặc đề xuất tính năng đều được hoan nghênh! Vui lòng tham khảo **[`CONTRIBUTING.md`](CONTRIBUTING.md)** để nắm quy trình cài đặt, kiểm thử và nguyên tắc song ngữ nghiêm ngặt (`src/i18n/vi.ts`).

---

## Giấy phép & Bản quyền bên thứ ba

- **RustPDF** được phát hành theo **[Giấy phép MIT](LICENSE)** (`Copyright (c) 2026 RustPDF Contributors`).
- Chi tiết ghi nhận bản quyền cho Google PDFium, Tesseract OCR / Leptonica, `av1oxide`, `mozjpeg-rs`, `fax`, `zopfli`, `rayon`, Tauri v2, `lopdf`, `windows-rs`, `libloading`, `image`, React, Vite, TypeScript, CodeMirror 6, `markdown-it`, DOMPurify, KaTeX, Mermaid, `highlight.js` và Lucide Icons xem tại **[`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md)**.
