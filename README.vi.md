<div align="center">
  <img src="public/logo.svg" width="84" alt="Logo RustPDF" />
  <h1>RustPDF</h1>
  <p><strong>Phần mềm đọc, chỉnh sửa nội dung thật, đo đạc bản vẽ CAD, dàn trang và bảo mật PDF độc lập trên Windows — xây dựng bằng Rust thuần &amp; Google PDFium.</strong></p>

  <p>
    <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue.svg" alt="Giấy phép: MIT" /></a>
    <img src="https://img.shields.io/badge/Platform-Windows%2010%2F11%20x64-0078D6?logo=windows&logoColor=white" alt="Nền tảng: Windows 10/11 x64" />
    <img src="https://img.shields.io/badge/Core-Rust%20%2B%20PDFium-EA580C?logo=rust&logoColor=white" alt="Lõi: Rust + PDFium" />
    <img src="https://img.shields.io/badge/Framework-Tauri%20v2-24C8DB?logo=tauri&logoColor=white" alt="Khung ứng dụng: Tauri v2" />
    <a href="https://github.com/twan507/rustpdf/releases/latest"><img src="https://img.shields.io/badge/Download-v0.1.0%20Setup-16A34A?logo=github&logoColor=white" alt="Tải về v0.1.0" /></a>
    <img src="https://img.shields.io/badge/Installer-~6.2%20MB-16A34A" alt="Bộ cài: ~6.2 MB" />
    <img src="https://img.shields.io/badge/Tests-34%20Rust%20%C2%B7%2026%20E2E-10B981" alt="Kiểm thử: 34 Rust · 26 E2E" />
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
      <br /><sub><strong>Không gian làm việc Ribbon &amp; Đa thẻ</strong> — Chế độ Sáng (Tiếng Việt) với thẻ cắt gọn tên dài, trang thu nhỏ và hiển thị sắc nét</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/hero-dark-en.png" alt="Chế độ Tối & Đo đạc bản vẽ CAD đồng bộ Windows 11 DWM (Tiếng Anh)" />
      <br /><sub><strong>Chế độ Tối &amp; Đo đạc bản vẽ CAD</strong> — Giao diện tiếng Anh 100% đồng bộ Windows 11 DWM kèm đo khoảng cách, diện tích và chú thích</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/print-duplex-vi.png" alt="Hộp thoại in vector Win32 GDI hỗ trợ in 2 mặt DEVMODEW và xem trước trực tiếp" />
      <br /><sub><strong>In vector Win32 GDI &amp; In 2 mặt thật</strong> — Xem trước bản in A4 trực tiếp 2 cột kèm <code>DEVMODEW</code> In 1 mặt / 2 mặt lật cạnh dài &amp; cạnh ngắn</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/shape-text-inspector.png" alt="Hình khối không màu tô/viền và ghi chữ Unicode căn 2 chiều trong hình" />
      <br /><sub><strong>Chữ trong hình &amp; Khung trong suốt</strong> — Chọn «Không màu» tô/viền và căn chữ Unicode 2 chiều tự đồng bộ khi di chuyển/co giãn</sub>
    </td>
  </tr>
</table>

---

## Vì sao chọn RustPDF?

Phần lớn công cụ PDF trên desktop hiện nay hoặc quá nặng nề do đóng gói Electron/PDF.js hàng trăm MB, hoặc khóa các tính năng thiết yếu như sửa chữ thật, xóa mật hay ký số sau tường phí. **RustPDF** được thiết kế thuần bản địa cho Windows với tốc độ cao, dung lượng siêu gọn và xử lý **100% ngoại tuyến**:

| Ưu điểm cốt lõi | Giá trị mang lại |
| :--- | :--- |
| **Bộ cài độc lập chỉ ~6.2 MB** | Một tệp cài đặt NSIS duy nhất (`RustPDF_0.1.0_x64-setup.exe`) chứa đầy đủ nhân Rust, `pdfium.dll` và tiện ích xem trước Explorer — hoàn toàn không cần Electron, `PDF.js`, Python hay .NET. |
| **100% Rust thuần + PDFium FFI** | Kết nối trực tiếp Google PDFium qua `libloading` FFI, tuần tự hóa an toàn bằng `PDFIUM_LOCK`, bộ nhớ đệm LRU `OwnedDoc`, xử lý bất đồng bộ `spawn_blocking` và truyền ảnh nhị phân không qua Base64. |
| **Lõi chỉnh sửa & bảo mật thật** | Chỉnh sửa đối tượng chữ thật hỗ trợ tiếng Việt Unicode bằng phông CID TrueType (không vẽ hộp trắng che chữ), xóa mật phá hủy hoàn toàn văn bản & điểm ảnh, ký số chuẩn PKCS#7 / X.509. |
| **OCR ngoại tuyến WinRT** | Tận dụng trực tiếp bộ nhận dạng `Windows.Media.Ocr` có sẵn của Windows — nhận dạng tiếng Việt ngay trên máy không cần tải tệp lên đám mây. |
| **In vector GDI bản địa** | Gửi lệnh in vector thẳng xuống HDC máy in Windows kèm cấu hình phần cứng `DEVMODEW` (in 2 mặt lật cạnh dài/ngắn, N-Up, thang độ xám) sắc nét tối đa. |
| **Tích hợp Windows Explorer** | Đi kèm COM DLL viết bằng Rust thuần (`rustpdf_shell_preview.dll`) cung cấp ảnh thu nhỏ và khung xem trước trực tiếp trong File Explorer, tự động cài toàn máy vào `C:\Program Files\RustPDF` qua bộ cài NSIS và hỗ trợ quản lý HKCU ngay trong ứng dụng. |

---

## Tính năng toàn diện

### 1. Xem tài liệu, Điều hướng & Bảo vệ Đa thẻ
- **Giao diện Desktop Ribbon & Backstage đa khung:** Cấu trúc 4 tầng trực quan gồm Thanh truy cập nhanh (Quick Access Toolbar), 6 tab Ribbon (*Trang chủ*, *Chỉnh sửa*, *Đánh dấu*, *Trang*, *Dàn trang*, *Bảo mật & Ký số*), nhóm điều khiển **Kéo trang / Chọn chữ** luôn ghim trên mọi tab, giao diện **Tệp** Backstage đa khung và màn hình Bắt đầu tích hợp Công cụ thường dùng cùng danh sách Tệp mở gần đây.
- **Hai chế độ cuộn linh hoạt:** Chuyển đổi tức thì giữa **Cuộn liên tục** (khung chỉ báo thumbnail trượt mượt giữa các trang) và **Từng trang** căn giữa với thao tác lăn chuột chuyển trang mượt mà.
- **Hiển thị siêu nét >200% bằng kỹ thuật chia ô (Viewport Tiling):** Giữ lớp nền toàn trang ở mức tối ưu 12 MP để chạm cache tức thì, đồng thời render lớp chi tiết vùng nhìn thấy (tối đa 6 MP/tile) khi phóng đại sâu kết hợp giải mã ảnh ngoài DOM (`Image().decode()`) loại bỏ hoàn toàn hiện tượng nhấp nháy.
- **Kéo giãn khung làm việc 60fps:** Bảng điều hướng (Trang thu nhỏ & Mục lục) và Bảng thuộc tính co giãn mượt qua biến CSS mà không gây re-render giao diện.
- **Đọc cuộn chữ (Reflow), Mục lục & Tìm kiếm toàn văn:** Chế độ đọc **Reflow Reader** tối ưu đọc văn bản dài, duyệt cây Mục lục (Bookmarks) và tìm kiếm toàn tài liệu có nhảy nhanh tới từng kết quả.
- **Song ngữ 100% & Đồng bộ giao diện Windows 11:** Chuyển đổi mượt mà giữa **Tiếng Anh / Tiếng Việt** (`src/i18n/vi.ts`) cùng hai chế độ **Sáng / Tối** (mặc định **Sáng + Tiếng Anh**, tự lưu lựa chọn cuối vào `%APPDATA%\RustPDF\preferences.json` và `localStorage`), đồng bộ màu thanh tiêu đề cửa sổ Windows 11 qua Win32 DWM ngay từ khung hình đầu tiên.
- **An toàn đa thẻ chuyên nghiệp:** Tự động cắt gọn tên tệp dài bằng `...` kèm tooltip đường dẫn đầy đủ, menu chuột phải trên thẻ (*Đóng thẻ này*, *Đóng các thẻ khác*, *Đóng các thẻ bên phải*, *Đóng tất cả*), chống mở trùng tệp (tự chuyển thẻ hoặc hỏi tải lại khi có sửa đổi), cảnh báo lưu thay đổi chưa lưu và xác nhận khi đóng cửa sổ đang mở nhiều thẻ.

### 2. Chỉnh sửa nội dung PDF thật
- **Tách biệt rạch ròi «Sửa văn bản» và «Sửa đối tượng»:** Chế độ *Sửa văn bản* chỉ chọn và sửa khối chữ (tránh kéo nhầm hình nền), còn *Sửa đối tượng* chuyên xử lý hình ảnh và đối tượng đồ họa vector.
- **Sửa chữ tiếng Việt Unicode thật & Đổi màu chữ không phình tệp:** Xóa hoàn toàn đối tượng văn bản cũ và tạo đối tượng Unicode mới từ phông `.ttf` hệ thống (hỗ trợ đầy đủ dấu tiếng Việt, xuống dòng nhiều dòng `\n`, xóa sạch khi bỏ trống — **tuyệt đối không dùng hộp chữ nhật trắng che chữ cũ**); khi chỉ đổi màu chữ sẽ cập nhật trực tiếp tại chỗ với **0 KB phình phông chữ**.
- **Tự động dàn đoạn văn (Paragraph Reflow):** Gom nhóm các dòng thành đoạn văn hoàn chỉnh, tự xuống dòng theo bề rộng cột khi chỉnh sửa và tùy chọn tự đẩy nội dung phía dưới xuống (`push_below`) khi đoạn văn dài ra.
- **Nhận diện trang ảnh quét (Scan) thông minh:** Tự động lọc bỏ lớp chữ OCR ẩn (`3 Tr`) hoặc chữ bị ảnh che khỏi chế độ *Sửa văn bản* (kèm thanh thông báo trực quan) trong khi vẫn cho phép bôi đen, sao chép và tìm kiếm bình thường.
- **Tô & Viền «Không màu» (Trong suốt):** Bật/tắt chế độ *Không màu* độc lập cho Màu tô và Màu viền — hỗ trợ tạo khung văn bản hoàn toàn trong suốt không viền và bảo toàn nguyên vẹn khi lưu/mở lại tệp.
- **Ghi chữ Unicode vào hình & Căn 2 chiều:** Nhập văn bản nhiều dòng trực tiếp bên trong hình khối với **9 vị trí căn lề 2 chiều** (`Trái / Giữa / Phải` × `Trên / Giữa / Dưới`), lưu bền vững trong luồng PDF Marked Content (`/RustPDFShape` & `/RustPDFShapeText`). Chữ tự dàn lại khi kéo/co giãn hình, đi theo khi đổi lớp, tự xóa sạch khi xóa hình và có thể **nhấp đúp trực tiếp trên trang** hoặc chỉnh tức thì tại Bảng thuộc tính.
- **Chèn hình, quản lý lớp & Hoàn tác:** Chèn ảnh, vẽ khung hình chữ nhật, di chuyển/co giãn 4 góc, đổi thứ tự lớp (*Lên trên / Xuống dưới*) cùng lịch sử **Hoàn tác / Làm lại 20 bước (150 MB)**.

### 3. Đánh dấu, Con dấu & Đo đạc bản vẽ CAD
- **Chú thích chuẩn PDF (`FPDFAnnot_*`):** Tô sáng (Highlight), Gạch chân (Underline), Ghi chú dán (Sticky Note), Mũi tên chỉ dẫn, Ký tay tự do (Ink), **Bảng ký tay điện tử** chuyên dụng và **Đóng dấu ảnh** tích hợp tính năng tự động tách nền trắng có thanh trượt ngưỡng.
- **Tương tác trực tiếp & Gộp phẳng:** Nhấp chọn chú thích ngay trên trang để di chuyển, co giãn 4 góc, đổi màu, sửa nội dung ghi chú, nhấn `Delete` để xóa hoặc **Gộp phẳng (Flatten)** vĩnh viễn vào nội dung trang (từng trang hoặc toàn tài liệu).
- **Bộ công cụ đo đạc bản vẽ CAD:** Đo **Khoảng cách**, **Chu vi** và **Diện tích** trên bản vẽ kỹ thuật với tỷ lệ chuẩn (`1:1` đến `1:1000`), **hiệu chuẩn tỷ lệ 2 điểm** trực quan, nhãn kết quả sắc nét, sao chép nhanh và **Ghi cố định lên PDF**.

### 4. Tổ chức trang, Dàn trang in ấn, Nén & Chuyển đổi
- **Xưởng tổ chức trang (Organize Studio):** Giao diện lưới trực quan cho phép kéo thả sắp xếp lại thứ tự trang, xoay (`±90°`), chèn trang trắng A4/A3 hoặc chèn thêm tệp PDF/ảnh, trích xuất và xóa hàng loạt trang.
- **Cắt xén, Chia trang & Đổi khổ giấy:** Cắt lề trực quan (`CropBox`) cho một hoặc toàn bộ trang, **Chia lưới vector** (`A3 → 2×A4`, cắt đôi dọc, chia `2×2`), **Đổi khổ giấy** (`A4`, `A3`, `US Letter` theo chế độ Vừa khít / Phủ kín / Kéo giãn) và **Xoay tự động thông minh** theo chiều văn bản.
- **Tách, Gộp & Trích xuất:** Tách tệp PDF theo số trang cố định, trích xuất vùng trang và gộp nhiều tệp PDF/ảnh theo chế độ giữ nguyên vector gốc hoặc gộp dạng ảnh 200 DPI (bảo toàn chữ ký số trực quan).
- **Dàn trang in ấn chuyên nghiệp:** In **Nhiều trang / tờ (N-Up)** (`2 / 4 / 6 / 9` trang/tờ kèm tùy chọn viền mảnh), **Đóng sách gấp đôi (Booklet)** (lề gáy giữa, đường nét đứt gấp đôi, hỗ trợ RTL), tự động **Đánh số trang** và chèn **Hình mờ (Watermark)** nghiêng tùy chỉnh góc/cỡ chữ.
- **Nén PDF 2 tầng:** Kết hợp giảm độ phân giải ảnh bằng PDFium và nén cấu trúc đối tượng bằng `lopdf` theo 3 mức (*Chất lượng cao 220 DPI*, *Cân bằng 150 DPI*, *Nén tối đa 100 DPI*).
- **Xuất tệp & Lưu thành 4 biến thể:** Xuất từng trang sang ảnh **PNG**, **JPEG** hoặc trích xuất văn bản **UTF-8 TXT**; lưu tài liệu qua menu Backstage dưới 4 dạng: **PDF Tiêu chuẩn**, **PDF Đã gộp phẳng**, **PDF Đã nén dung lượng** và **PDF Bảo vệ bằng mật khẩu**.

### 5. In vector bản địa, Bảo mật, Ký số PKI, OCR & Tích hợp Windows
- **Hộp thoại In 2 cột & In 2 mặt thật (`DEVMODEW`):** Chọn phạm vi trang tùy biến (`1, 3-5, 8`), tập con chẵn/lẻ, in ngược, thang độ xám, tỷ lệ hoặc N-Up `1/2/4` trang/tờ, chọn hướng giấy, chọn có in chú thích hay không và điều khiển trực tiếp phần cứng **In 1 mặt / In 2 mặt** (*Lật theo cạnh dài* / *Lật theo cạnh ngắn*) qua Win32 GDI vector.
- **Bảo mật AES-128 & Thông tin tệp:** Xem/sửa siêu dữ liệu (*Tiêu đề*, *Tác giả*, *Chủ đề*, *Từ khóa*) và đặt hoặc gỡ mật khẩu mở tệp mã hóa **AES-128**.
- **Ký số PKI đa chuẩn, Chuỗi tin cậy CA & Khôi phục bản gốc lúc ký:** Hiển thị và in đầy đủ mọi dấu chữ ký số `/Subtype /Widget` (`/FT /Sig`) và trường AcroForm qua PDFium `FPDF_FFLDraw`; ký số chuẩn ISO 32000 `/SubFilter /adbe.pkcs7.detached` (**Windows Certificate Store / USB Token**, tệp **`.pfx` / `.p12`** hoặc **Tự ký X.509**); xác minh **5 chuẩn chữ ký số** (`adbe.pkcs7.detached`, `ETSI.CAdES.detached`, `adbe.pkcs7.sha1`, dấu thời gian `ETSI.RFC3161`, `adbe.x509.rsa_sha1`) kèm kiểm tra chuỗi tin cậy **Windows Trusted Root CA**, thanh trạng thái chữ ký trên trang, tab **Chữ ký** bên trái, nhấp trực tiếp vào khung chữ ký trên trang, tự động lưu tăng dần (`FPDF_INCREMENTAL`) với PDF đã ký và nút **Khôi phục bản gốc lúc ký**.
- **Xóa mật vĩnh viễn (Permanent Redaction):** Khoanh vùng che đen hoặc che trắng để xóa vĩnh viễn các đối tượng chữ/vector chồng lấp và tẩy trực tiếp điểm ảnh trong hình ảnh bên dưới.
- **OCR ngoại tuyến Windows WinRT:** Nhận dạng chữ từ trang scan ngay trên máy (ưu tiên tiếng Việt nếu hệ thống đã cài gói ngôn ngữ Windows) và tùy chọn nhúng lớp văn bản tìm kiếm ẩn (`Searchable PDF`).
- **Tự động đặt trình mở PDF mặc định & Xem trước Windows Explorer:** Bộ cài NSIS chế độ toàn máy (`perMachine`, `src-tauri/nsis/hooks.nsh`) cài vào `C:\Program Files\RustPDF` và tự động đăng ký `RustPDF.Document`, `RegisteredApplications` + `Capabilities` chuẩn Windows 10/11, biểu tượng tệp `.pdf` riêng cùng COM DLL xem trước Explorer (`rustpdf_shell_preview.dll`) trên `HKLM` cho mọi tài khoản Windows (tự mở thẳng mục RustPDF trong Windows Default Apps nếu `UserChoice` đang bị khóa bởi ứng dụng khác), kèm nút quản lý 1 chạm ngay trong **Tệp → Xem trước Explorer** và màn hình Bắt đầu.

---

## Kiến trúc hệ thống

```mermaid
flowchart LR
    UI["Giao diện React 18 + TypeScript\n(Desktop Ribbon, Backstage, Canvas 60fps)"]
    IPC["Vỏ ứng dụng Tauri v2\n(Lệnh bất đồng bộ spawn_blocking + Binary IPC)"]
    CORE["crates/pdf-core\n(Lõi PDF Rust thuần & DocumentManager)"]
    PDFIUM["Google PDFium\n(pdfium.dll qua libloading FFI)"]
    LOPDF["lopdf\n(Nén cấu trúc · AES-128 · PKCS#7)"]
    WIN["API Windows bản địa\n(Win32 GDI/Winspool · Crypt32 · WinRT OCR · DWM)"]
    SHELL["crates/shell-preview\n(COM DLL Explorer IThumbnailProvider & IPreviewHandler)"]

    UI <-->|"Lệnh JSON & Ảnh PNG/JPEG nhị phân"| IPC
    IPC --> CORE
    CORE --> PDFIUM
    CORE --> LOPDF
    CORE --> WIN
    SHELL --> PDFIUM
    SHELL --> WIN
```

### Cấu trúc thư mục dự án

```text
rustpdf/
├── crates/
│   ├── pdf-core/            # Lõi xử lý PDF thuần Rust (FFI, tọa độ, render, sửa chữ/đối tượng,
│   │                        # reflow, chú thích, tổ chức trang, dàn trang, in, bảo mật, nén, ký số, xóa mật, OCR)
│   └── shell-preview/       # Tiện ích COM DLL cho Windows Explorer (IThumbnailProvider & IPreviewHandler)
├── src-tauri/               # Vỏ ứng dụng Tauri v2, cầu nối lệnh bất đồng bộ, đồng bộ DWM, cấu hình đóng gói NSIS
├── src/                     # Giao diện React 18 + TypeScript + Vite
│   ├── api/pdfApi.ts        # Giao tiếp Tauri IPC định kiểu & tải ảnh nhị phân Blob
│   ├── components/          # Ribbon, FileBackstage, PageCanvas, LeftSidebar, RightInspector,
│   │                        # OrganizeStudio, PrintModal, SignSecurityModal, ToolModals
│   ├── i18n/vi.ts           # Từ điển song ngữ hoàn chỉnh (Việt / Anh)
│   └── styles/app.css       # Giao diện Sáng/Tối & bố cục co giãn 60fps bằng biến CSS
├── scripts/                 # fetch-pdfium.ps1, build-release.ps1, register-pdf-assoc.ps1, e2e-full.mjs
├── resources/               # Thư viện pdfium.dll (tải tự động), Shell Preview DLL & biểu tượng tệp .pdf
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
# 1. Tải thư viện Google PDFium cho Windows x64 (resources/bin/pdfium.dll)
pwsh -NoProfile -ExecutionPolicy Bypass -File scripts/fetch-pdfium.ps1

# 2. Cài đặt các gói giao diện
pnpm install

# 3. Chạy chế độ phát triển (Vite HMR + cửa sổ Tauri)
pnpm tauri dev
```

### Đóng gói bản phát hành (Một lệnh duy nhất)

Tự động biên dịch `rustpdf_shell_preview.dll`, đóng gói giao diện, biên dịch `rustpdf.exe` tối ưu và tạo bộ cài đặt NSIS độc lập (`target/release/bundle/nsis/RustPDF_0.1.0_x64-setup.exe`):

```powershell
pwsh -NoProfile -ExecutionPolicy Bypass -File scripts/build-release.ps1
```

### Kiểm thử

```powershell
# Kiểm tra kiểu TypeScript & đóng gói giao diện
pnpm exec tsc --noEmit && pnpm run build

# Chạy toàn bộ kiểm thử Rust trên cả 3 crate (34 bài kiểm thử: 30 pdf-core + 3 rustpdf_lib + 1 shell-preview)
# Lưu ý: chạy trong VS 2022 x64 Native Tools Command Prompt hoặc nạp vcvars64.bat trước
cargo test --workspace -- --nocapture

# Chạy bộ kiểm thử E2E toàn diện qua Edge CDP không giao diện (26 bộ kiểm thử, 0 lỗi JS)
pnpm run test:e2e
```

---

## Phím tắt

| Phím tắt | Chức năng |
| :--- | :--- |
| `Ctrl + S` | Lưu tài liệu đang mở |
| `Ctrl + W` | Đóng thẻ hiện tại (hỏi lưu nếu có chỉnh sửa) |
| `Ctrl + P` | Mở hộp thoại In ấn có xem trước trực tiếp |
| `Ctrl + Z` / `Ctrl + Y` | Hoàn tác / Làm lại (tối đa 20 bước) |
| `Ctrl + C` | Sao chép văn bản đang chọn vào khay nhớ tạm |
| `Ctrl + Cuộn chuột` | Phóng to / Thu nhỏ mượt mà |
| `H` hoặc giữ `Space` | Bật nhanh chế độ **Kéo trang (Hand)** |
| `V` | Quay lại chế độ **Chọn chữ (Select)** |
| `Esc` | Đóng hộp thoại/menu, bỏ chọn hoặc thoát công cụ hiện tại |
| `Page Up` / `Page Down` | Chuyển tới trang trước / trang sau |
| `Phím mũi tên` (`Shift + Mũi tên`) | Dịch chuyển nhẹ đối tượng đang chọn (bước mịn khi giữ `Shift`) |
| `Delete` | Xóa đối tượng hoặc chú thích đang chọn |
| `Nhấp đúp` | Mở trình sửa chữ nhanh trên khối chữ hoặc trên hình khối |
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
- Chi tiết ghi nhận bản quyền cho Google PDFium, Tauri v2, `lopdf`, `windows-rs`, `libloading`, `image`, React, Vite, TypeScript và Lucide Icons xem tại **[`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md)**.
