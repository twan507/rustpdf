import type { Lang } from "./i18n/vi";

export type NoteKind = "new" | "better" | "fixed";

export interface ReleaseNote {
  version: string;
  /** Release day, yyyy-mm-dd. */
  date: string;
  notes: Record<Lang, Partial<Record<NoteKind, string[]>>>;
}

/**
 * What changed in each version since 1.0.0, newest first, written for people who use the app: at most six short
 * lines, no technical names. The technical record is CHANGELOG.md. scripts/test-release-notes.mjs checks both.
 */
export const RELEASE_NOTES: ReleaseNote[] = [
  {
    version: "1.0.4",
    date: "2026-12-24",
    notes: {
      vi: {
        new: [
          "Ghép trang lấy trang từ nhiều tệp đang mở, xếp lại rồi tạo thành một tệp mới.",
          "Ảnh thành scan biến ảnh chụp giấy tờ bằng điện thoại thành PDF phẳng, sạch.",
          "Dừng chuột trên trang scan là chọn và sao chép được chữ trong ảnh.",
          "Thẻ Trang có thêm nút thêm trang, xóa trang và xóa trang trắng.",
        ],
        better: [
          "Gộp tệp cho xem trước từng tệp và kéo thả để đổi thứ tự.",
          "Thanh công cụ xếp lại theo việc cần làm. Mở và sửa tệp lớn tốn ít bộ nhớ hơn.",
        ],
      },
      en: {
        new: [
          "Combine Pages takes pages from several open files and puts them into a new one.",
          "Photos to Scan turns phone photos of paper into flat, clean PDFs.",
          "Rest the pointer on a scanned page to select and copy the text in the image.",
          "The Pages tab can add a page, delete a page and delete blank pages.",
        ],
        better: [
          "Merge Files shows a preview of every file and lets you drag them into order.",
          "The toolbar is grouped by task. Opening and editing large files needs less memory.",
        ],
      },
    },
  },
  {
    version: "1.0.3",
    date: "2026-12-23",
    notes: {
      vi: {
        new: ["Nút Cắt khối trong thẻ Chỉnh sửa: bấm vào đâu, khối chữ tách làm hai tại đó."],
        better: ["Bấm Cập nhật ngay là cài thẳng bản mới nhất, không phải cập nhật nhiều lần."],
        fixed: [
          "Sửa một dòng chữ không còn làm xô lệch các dòng khác trên trang.",
          "Dấu gạch nối, chữ số và ký tự như ✓ không còn biến thành ô trống.",
          "Tìm được số hiệu có dấu gạch nối, kể cả khi số hiệu ngắt sang dòng sau.",
          "Làm sạch scan xóa hết vệt đen ở mép giấy, giữ nguyên khung xám và đường kẻ mảnh.",
        ],
      },
      en: {
        new: ["Split Text on the Edit tab: click anywhere in a text block to split it there."],
        better: ["Update now always installs the newest version, so one update is enough."],
        fixed: [
          "Editing one line no longer shifts the other lines on the page.",
          "Hyphens, digits and characters such as ✓ no longer turn into empty boxes.",
          "Search finds numbers with hyphens, even when they continue on the next line.",
          "Clean scans removes dark streaks along paper edges and keeps grey boxes and thin lines.",
        ],
      },
    },
  },
  {
    version: "1.0.2",
    date: "2026-12-23",
    notes: {
      vi: {
        better: [
          "Mất điện hay đầy ổ đĩa khi đang lưu không còn làm hỏng tệp gốc.",
          "Tệp có mật khẩu vẫn giữ mật khẩu sau khi tách, nén, sửa trang hoặc ký số.",
          "Ghi chú hoặc ký thêm vào tệp đã ký vẫn giữ hiệu lực của chữ ký trước.",
        ],
        fixed: [
          "Làm sạch scan không còn xóa nhầm chữ viết tay, con dấu, bảng và nét chì nhạt.",
          "Xóa mật xóa hẳn nội dung bên dưới, kể cả trong ảnh xoay và trang đã làm sạch.",
          "Chọn chữ trên trang scan hơi nghiêng khớp đúng dòng chữ in.",
        ],
      },
      en: {
        better: [
          "A power cut or a full disk while saving no longer damages the original file.",
          "Protected files keep their password after splitting, compressing, page changes or signing.",
          "Adding comments or another signature to a signed file keeps earlier signatures valid.",
        ],
        fixed: [
          "Clean scans no longer erases handwriting, stamps, tables or light pencil notes.",
          "Redact fully removes what is underneath, also in rotated images and cleaned pages.",
          "Selecting text on a slightly tilted scan now follows the printed lines.",
        ],
      },
    },
  },
  {
    version: "1.0.1",
    date: "2026-12-22",
    notes: {
      vi: {
        new: [
          "App tự tải và cài bản mới. Bật hoặc tắt trong Tệp, mục Cập nhật.",
          "Cập nhật xong, app tự chuyển sang bản mới, giữ nguyên các thẻ và trang đang xem.",
          "Có cửa sổ nhắc khi có bản mới, bấm Nhắc sau nếu chưa muốn cập nhật.",
        ],
        better: [
          "Thông báo ngắn gọn hơn và nói rõ nguyên nhân khi có lỗi.",
          "Chú thích của nút chỉ hiện khi dừng chuột một lúc, không còn che màn hình.",
        ],
        fixed: ["Bấm Hủy khi đang cài đặt không còn làm app không mở được."],
      },
      en: {
        new: [
          "RustPDF downloads and installs new versions by itself. Turn this on or off in File, Updates.",
          "After an update the app switches to the new version with your tabs and pages as they were.",
          "A reminder appears when there is a new version. Choose Remind later to put it off.",
        ],
        better: [
          "Messages are shorter and say what went wrong.",
          "Button hints appear only after the pointer rests for a moment, so they stay out of the way.",
        ],
        fixed: ["Choosing Cancel during installation no longer stops the app from opening."],
      },
    },
  },
  {
    version: "1.0.0",
    date: "2026-12-22",
    notes: {
      vi: {
        new: ["App tự kiểm tra và báo khi có bản mới. Xem trong Tệp, mục Cập nhật."],
        fixed: [
          "Nhận dạng chữ ngay sau khi in không còn làm app tắt đột ngột.",
          "Bấm nhanh Ctrl+Z, Ctrl+Y khi trang đang tải không còn làm app treo.",
          "Xóa mật báo rõ khi có nội dung không xóa được, thay vì chỉ vẽ ô che lên.",
          "Kéo, đổi cỡ hoặc xoay đối tượng rồi thả nhanh không còn bị bỏ qua.",
        ],
      },
      en: {
        new: ["RustPDF checks for new versions and tells you about them. See File, Updates."],
        fixed: [
          "Recognizing text right after printing no longer closes the app.",
          "Pressing Ctrl+Z and Ctrl+Y quickly while pages load no longer freezes the app.",
          "Redact says so when it cannot remove something, instead of only covering it.",
          "Dragging, resizing or rotating an object and letting go quickly is no longer ignored.",
        ],
      },
    },
  },
];
