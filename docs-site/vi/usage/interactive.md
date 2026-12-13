# Câu hỏi tương tác & Phê duyệt

Để ngăn mô hình tự ý thực hiện các thay đổi mang tính phá hủy hoặc đoán mò khi tồn tại nhiều hướng kiến trúc, JeikCode tích hợp **làm rõ tương tác với người dùng** và **cổng phê duyệt hành động**.

---

## Làm rõ tương tác (`request_user_input`)

Khi yêu cầu tác vụ chưa rõ ràng, có nhiều phương án khả thi hoặc thiếu thông tin bí mật/xác thực cụ thể, JeikCode chủ động hỏi ý kiến người dùng:

```text
? Please select the migration strategy:
  ❯ 1. Strategy A: Smooth migration with backward-compatible deprecation
    2. Strategy B: Breaking refactor directly to the new architecture
    3. Strategy C: Custom user approach
```

### Các định dạng câu hỏi được hỗ trợ
1. **Chọn một (Single Choice)**: Chọn một phương án trong số các tùy chọn kiến trúc hoặc cấu hình loại trừ lẫn nhau;
2. **Chọn nhiều (Multiple Choice)**: Đánh dấu nhiều thành phần, cờ hoặc bộ kiểm thử cần bao gồm;
3. **Nhập văn bản (Text Input)**: Nhắc nhập an toàn các API token chưa cấu hình, số cổng tùy chỉnh hoặc đường dẫn tệp.

Dùng phím mũi tên, Space và Enter trong terminal, hoặc nhấp trực tiếp vào các nút thẻ tương tác trong WebUI.

---

## Cổng phê duyệt hành động

JeikCode phân loại thao tác theo mức độ rủi ro để thiết lập ranh giới an toàn nghiêm ngặt:

### 1. Hành động đọc được tự động phê duyệt
- Kiểm tra tệp và cấu trúc thư mục (`read`), tìm kiếm mẫu (`grep`), khớp đường dẫn (`glob`);
- Truy vết ký hiệu qua đồ thị mã AST (`code_explore`);
- Các lệnh shell chỉ đọc an toàn (ví dụ: `git status`, `cargo check`).

### 2. Hành động phá hủy có kiểm soát
- Xóa thư mục quy mô lớn hoặc viết lại hàng loạt tệp;
- Lời gọi shell nguy hiểm (`rm -rf`, hủy tiến trình, leo thang đặc quyền);
- Yêu cầu mạng đi ra gửi dữ liệu chưa xác minh tới các endpoint không đáng tin cậy.

Khi một hành động có kiểm soát được kích hoạt, cả terminal và WebUI đều làm nổi bật bản diff hoặc lệnh, tạm dừng thực thi cho đến khi bạn cấp quyền phê duyệt rõ ràng.
