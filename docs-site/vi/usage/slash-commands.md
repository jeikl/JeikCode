# Phím tắt & Lệnh phổ biến

Trong terminal tương tác (TUI), bạn có thể điều hướng và chỉnh sửa hiệu quả bằng các phím tắt. Gõ `/` để mở menu lệnh gạch chéo với tính năng tự động hoàn thành mờ theo thời gian thực. Hầu hết các lệnh kiểm tra chỉ đọc (như `/diff`, `/cost`, `/context` và `/status`) có thể chạy song song trong lúc token đang stream mà không làm gián đoạn quá trình sinh phản hồi.

---

## 1. Tham chiếu phím tắt Terminal

| Phím tắt | Mô tả |
| :--- | :--- |
| <kbd>Enter</kbd> | Gửi prompt hiện tại trong ô nhập liệu |
| <kbd>Ctrl</kbd> + <kbd>J</kbd> | **Chèn dòng mới** (tổ hợp xuống dòng chuẩn ASCII LF, hoạt động trên mọi terminal, không bị terminal chặn) |
| <kbd>Shift</kbd> + <kbd>Enter</kbd> / <kbd>Alt</kbd> + <kbd>Enter</kbd> | Chèn dòng mới (cũng hỗ trợ ký tự `\` ở cuối dòng rồi nhấn Enter) |
| <kbd>Alt</kbd> + <kbd>V</kbd> / <kbd>Ctrl</kbd> + <kbd>Alt</kbd> + <kbd>V</kbd> | **Dán tệp ảnh đính kèm** (dán ảnh chụp màn hình từ clipboard, tổ hợp thay thế cho Windows Terminal) |
| <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>C</kbd> | Sao chép đoạn văn bản được bôi đen bằng chuột trong terminal vào clipboard hệ thống |
| <kbd>Ctrl</kbd> + <kbd>C</kbd> | Ngắt quá trình sinh phản hồi đang stream hoặc hủy lệnh công cụ đang chạy |
| <kbd>Ctrl</kbd> + <kbd>D</kbd> | Thoát phiên khi ô nhập liệu đang trống |
| <kbd>Ctrl</kbd> + <kbd>L</kbd> | Xóa màn hình terminal (giữ nguyên ngữ cảnh hội thoại) |
| <kbd>Up</kbd> / <kbd>Down</kbd> | Duyệt qua lịch sử prompt |
| <kbd>Ctrl</kbd> + <kbd>R</kbd> | Tìm kiếm ngược mờ trong lịch sử prompt và điền vào ô nhập liệu |
| <kbd>Tab</kbd> | Tự động hoàn thành lệnh gạch chéo và đường dẫn tệp |
| <kbd>Esc</kbd> | Xóa nhanh prompt đang nhập hoặc đóng thẻ lớp phủ trạng thái streaming |

---

## 2. Tham chiếu các lệnh gạch chéo cốt lõi

### 1. Phiên làm việc & Khôi phục

| Lệnh | Tham số / Bí danh | Mô tả |
| :--- | :--- | :--- |
| `/sessions` | - | Liệt kê tất cả các phiên lịch sử và chuyển đổi tương tác |
| `/new` | - | Bắt đầu phiên làm việc sạch mới (xóa bộ nhớ hội thoại hiện tại) |
| `/rename` | `<new-name>` | Đổi tên phiên đang hoạt động (cập nhật tiêu đề trong `/sessions` và thanh bên WebUI) |
| `/undo` | `[N]` | Hoàn tác bộ nhớ của lượt gần nhất (hoặc N lượt) và khôi phục prompt vào ô nhập liệu (không chạm tới tệp trên đĩa) |
| `/rewind` | - | Mở bộ chọn điểm kiểm tra du hành thời gian: tua lại bộ nhớ hội thoại, thay đổi tệp mã hoặc cả hai |
| `/clear` | `/cls` | Xóa hiển thị terminal mà không bắt đầu phiên mới (giữ nguyên ngữ cảnh) |
| `/cd` | `<path>` | Đổi thư mục làm việc và khởi tạo phiên mới (hoặc gõ trực tiếp `cd /path`) |

### 2. Rà soát mã & Tiện ích Git

| Lệnh | Tham số / Bí danh | Mô tả |
| :--- | :--- | :--- |
| `/diff` | - | Xem các thay đổi `git diff` chưa commit kèm tô sáng cú pháp và phân trang ngay trong terminal |
| `/review` | `staged`, `<base>` | Khởi chạy rà soát tự động kiến trúc và chất lượng mã trên thay đổi hiện tại, diff đã stage hoặc nhánh đích |
| `/commit` | - | Tự động phân tích các tệp đã sửa, soạn thông điệp Conventional Commit và commit an toàn |
| `/worktree` | `create`, `list`, `done` | Quản lý các Git Worktree cô lập cho các đợt tái cấu trúc lớn song song, kèm gộp nén một chạm về nhánh chính |

### 3. Trích xuất nội dung & Tiện ích

| Lệnh | Tham số / Bí danh | Mô tả |
| :--- | :--- | :--- |
| `/view` | `[path]` | Trình xem tệp chỉ đọc tích hợp sẵn. Mở bộ chọn tệp mờ toàn dự án khi chạy không có tham số |
| `/copy` | `[N]`, `all`, `msg` | Sao chép khối mã hoặc toàn bộ văn bản phản hồi Markdown vào clipboard hệ thống |
| `/save` | `[filename]` | Xuất toàn bộ bản ghi hội thoại và thay đổi mã dưới dạng tài liệu Markdown độc lập |
| `/todo` | `add <task>`, `clear` | Kiểm tra và quản lý danh sách tác vụ có cấu trúc được rút trích từ phiên đang hoạt động |
| `/paste` | - | Dán ảnh đính kèm từ clipboard (dự phòng khi phím tắt terminal bị hệ điều hành chặn) |

### 4. Ngữ cảnh, Chi phí & Cấu hình hệ thống

| Lệnh | Tham số / Bí danh | Mô tả |
| :--- | :--- | :--- |
| `/compact` | `[focus]` | Kích hoạt thủ công việc tóm tắt ngữ cảnh thông minh để giảm tiêu thụ token trong khi vẫn giữ các quyết định mã quan trọng |
| `/context` | - | Kiểm tra phân bổ ngân sách cửa sổ ngữ cảnh (system prompt, định nghĩa công cụ, trạng thái nén, mức dùng cửa sổ) |
| `/cost` | - | Thống kê tiêu thụ token tại máy theo thời gian thực và ước tính chi phí (tính chính xác ngay cả với mô hình tự lưu trữ) |
| `/model` | `/m` | Kiểm tra mô hình đang hoạt động hoặc chuyển đổi tương tác mô hình mặc định và nhà cung cấp |
| `/provider`| `/p` | Quản lý tài khoản nhà cung cấp, base URL, API key và tham số cửa sổ ngữ cảnh |
| `/reload` | - | Nạp nóng tức thì `config.toml`, `mcp.json` và Skills từ đĩa mà không cần khởi động lại tiến trình |
| `/webui` | `stop` | Khởi chạy trình khách WebUI cục bộ có đồng bộ trực tiếp (hoặc dừng daemon nền) |
| `/upgrade`| - | Kiểm tra và nâng cấp mượt mà JeikCode lên bản phát hành ổn định mới nhất |
| `/exit` | `/quit`, `/q` | Thoát phiên terminal tương tác |
