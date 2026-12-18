# Danh mục công cụ tích hợp sẵn

JeikCode được trang bị bộ công cụ gốc chuẩn công nghiệp, bao gồm đọc/ghi tệp, chỉnh sửa mã chính xác từng đoạn, thực thi shell, duyệt đồ thị mã ngữ nghĩa và tự kiểm tra hệ thống.

---

## Tham chiếu công cụ

| Công cụ | Mục đích | Thuộc tính chính & An toàn |
| :--- | :--- | :--- |
| `read` | Đọc nội dung tệp, kiểm tra hình ảnh hoặc xem cây thư mục | Tên chuẩn `read` (bí danh `read_file`); đánh số dòng, hỗ trợ phân trang offset/limit và neo từ khóa |
| `edit` | Thay thế chuỗi mã chính xác cục bộ | Tên chuẩn `edit` (bí danh `edit_file`); khớp chuỗi chính xác giúp tránh sai lệch do viết lại toàn bộ tệp |
| `write` | Tạo mới hoặc thay thế toàn bộ tệp | Tên chuẩn `write` (bí danh `write_file`); tự động tạo đệ quy các thư mục cha |
| `glob` | Tìm tệp khớp mẫu ký tự đại diện trên các thư mục | Khớp mẫu đường dẫn tệp đa nền tảng tốc độ cao |
| `grep` | Tìm kiếm nội dung bằng biểu thức chính quy (hoặc văn bản nguyên văn) trên nhiều tệp | Phân biệt hoa thường thông minh, lọc glob, chế độ đầu ra, phân trang offset, loại trừ đường dẫn nhạy cảm; dùng `read` để xem ngữ cảnh xung quanh |
| `run_command` | Thực thi lệnh shell trong terminal gốc | Tên chuẩn `run_command` (bí danh `bash`); cơ chế bảo vệ khi rảnh, tác vụ chạy nền trả về PID và cổng |
| `code_explore` | Khám phá đồ thị mã ngữ nghĩa & ký hiệu | Khớp từ điển đồng nghĩa song ngữ để phân giải định nghĩa ký hiệu sâu và đồ thị lời gọi |
| `todo_write` | Duy trì danh sách công việc nhiều bước có cấu trúc | Tên chuẩn `todo_write` (bí danh `todo`); lập kế hoạch, theo dõi và gộp các lô hành động |
| `request_user_input` | Hỏi và làm rõ tương tác với người dùng | Chọn một/chọn nhiều và nhập văn bản cho quyết định kiến trúc hoặc thiếu token |
| `jeikcode_config` | Quản lý cấu hình toàn cục & workspace | Truy vấn hướng dẫn mô-đun (`guide`) hoặc nạp nóng cấu hình trong phiên đang chạy (`reload`) |
| `task` | Điều phối các subagent song song | Subagent `explore` chỉ đọc và `worker` giới hạn theo đường dẫn |

---

## Đồ thị mã ngữ nghĩa & Từ điển đồng nghĩa song ngữ (`code_explore`)

Trong các codebase doanh nghiệp, truy vấn `grep` cơ bản thường tạo ra quá nhiều nhiễu và kết quả dương tính giả. JeikCode tích hợp trí tuệ mã nguồn ngữ nghĩa dựa trên AST:

### 1. Đối chiếu từ điển đồng nghĩa song ngữ
JeikCode tích hợp từ điển đồng nghĩa song ngữ. Khi truy vấn bằng khái niệm nghiệp vụ (ví dụ: "xác thực người dùng hoạt động như thế nào?"), engine đối chiếu chéo sang các ký hiệu mã tiếng Anh (như `AuthClaims`, `verify_token`) và ánh xạ chính xác hệ thống phân cấp lời gọi.

### 2. Phân giải tham chiếu & đồ thị lời gọi chính xác
Nhờ phân tích ở cấp độ AST, `code_explore` tách bạch rõ:
- Các **định nghĩa** ký hiệu;
- Chính xác các **điểm gọi đọc và ghi**;
- Toàn bộ **đồ thị lời gọi đầu nguồn và cuối nguồn**.
