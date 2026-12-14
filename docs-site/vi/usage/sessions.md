# Phím tắt & Phiên làm việc

JeikCode kết hợp kho lưu trữ phiên bền vững, cơ chế tua lại theo điểm kiểm tra và phím tắt terminal để các tác vụ chạy dài vẫn an toàn qua các lần khởi động lại và những lượt chạy không như ý.

---

## Phím tắt Terminal

| Phím tắt | Mô tả |
| :--- | :--- |
| <kbd>Enter</kbd> | Gửi prompt hiện tại |
| <kbd>Shift</kbd> + <kbd>Enter</kbd> hoặc <kbd>Alt</kbd> + <kbd>Enter</kbd> | Xuống dòng mới |
| <kbd>Ctrl</kbd> + <kbd>C</kbd> | Ngắt streaming hoặc hủy công cụ đang chạy |
| <kbd>Ctrl</kbd> + <kbd>D</kbd> | Thoát phiên khi ô nhập liệu đang trống |
| <kbd>Ctrl</kbd> + <kbd>L</kbd> | Xóa màn hình nhưng vẫn giữ nguyên cuộc hội thoại |
| <kbd>Up</kbd> / <kbd>Down</kbd> | Duyệt qua lịch sử prompt |
| <kbd>Tab</kbd> | Tự động hoàn thành lệnh gạch chéo và đường dẫn tệp |

---

## Vòng đời & Quản lý phiên

### 1. Lệnh quản lý phiên

- **`/sessions`** (bí danh `/resume`, `/continue`): mở bộ chọn phiên tương tác và chuyển sang bất kỳ phiên đã lưu nào, bao gồm tin nhắn, thư mục làm việc và mô hình của phiên đó;
- **`/new`**: bắt đầu một cuộc hội thoại sạch mới trong thư mục hiện tại;
- **`/rename <name>`**: đổi tên phiên hiện tại trong bộ chọn và thanh bên WebUI;
- **`/cd <path>`**: đổi thư mục làm việc và bắt đầu một phiên mới tại đó.

### 2. Tự động lưu & Tiếp tục

Mọi lượt hội thoại, lời gọi công cụ và quyết định đều được lưu bền vững tại máy. Sau khi gặp sự cố, thoát nhầm hoặc khởi động lại máy, hãy chạy `jeikcode` trong cùng thư mục (hoặc dùng `/sessions`) để tiếp tục từ trạng thái đã ghi gần nhất.

---

## Bảo vệ KV Cache (Sacred Floor)

Để tối đa hóa tỷ lệ trúng prompt caching của nhà cung cấp:

- tiền tố hội thoại chỉ nối thêm ở cuối và giữ ổn định từng byte;
- thông tin môi trường và chỉ dẫn dự án (như `AGENTS.md`) được hợp nhất một lần khi bắt đầu phiên;
- các mục bộ nhớ được ghi qua `/remember` và `memory.md` được bảo vệ bởi `sacred_floor`, nên quá trình nén ngữ cảnh không bao giờ loại bỏ chúng.

---

## Hoàn tác, Tua lại & Điểm kiểm tra

### 1. `/undo` chỉ hoàn tác hội thoại

`/undo` (hoặc `/undo N`) lùi bộ nhớ hội thoại lại một hoặc N lượt và khôi phục prompt của lượt đó về ô nhập liệu. **Lệnh này không bao giờ sửa đổi tệp trên đĩa** — hãy dùng `/rewind` khi cần đưa cả mã nguồn quay lại.

### 2. Bộ chọn `/rewind` trong Terminal

`/rewind` (hoặc nhấn đúp <kbd>Esc</kbd> khi ô nhập liệu đang rảnh) mở bộ chọn điểm kiểm tra:

- duyệt các ảnh chụp trạng thái được ghi lại theo từng lượt;
- **khôi phục hội thoại hiện đã khả dụng**;
- khôi phục mã nguồn được đánh dấu là chưa khả dụng kèm lý do rõ ràng — kho lưu trữ bóng theo từng phiên chưa có cơ chế dọn rác/hạn mức giới hạn, nên việc bật tính năng này có thể làm đầy đĩa. Tua lại hội thoại không bị ảnh hưởng.

### 3. Tua lại trực quan trong WebUI

Mỗi thẻ lượt trả lời của trợ lý trong WebUI đều có nút thao tác tua lại. Thao tác này cắt ngắn cuộc hội thoại và trạng thái nhánh về đúng thời điểm đó để bạn chỉnh sửa prompt và tiếp tục. Khôi phục mã nguồn tuân theo cùng cổng giới hạn như bộ chọn trong terminal (hiện chưa khả dụng).
