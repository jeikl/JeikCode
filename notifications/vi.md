## Bản phát hành lớn: JeikCode v7.8.0-beta.0

Bản thử nghiệm cột mốc này mang lại **tốc độ phản hồi nhanh hơn và mức tiêu thụ tài nguyên thấp hơn**, cùng bước tiến lớn về **kiến trúc lưu trữ, bộ nhớ, hệ sinh thái nhà cung cấp, độ ổn định và bảo mật**, với các tối ưu cốt lõi **áp dụng chung trên Windows, macOS và Linux**.

### 1. Tối ưu bộ nhớ vượt trội: Dịch vụ lõi chỉ còn 20.8 MB

![Ảnh chụp mức sử dụng bộ nhớ thực tế của JeikCode v7.8.0-beta.0](https://raw.githubusercontent.com/jeikl/JeikCode/beta/assets/notifications/v7-8-0-beta-0-memory.png)

| Trạng thái | Mức đo thực tế / điển hình |
| :--- | :--- |
| Khởi động nguội dịch vụ lõi (`jeikcode.exe`) | **`20.8 MB`** |
| Khởi động nguội vỏ desktop (`jeikcode-desktop.exe`) | **`24.9 MB`** |
| Chờ nền khi nhàn rỗi | **Khoảng `16–50 MB`** |
| Đang hội thoại tích cực | **Khoảng `170 MB`** |

- **Chia sẻ đa nền tảng**: tra cứu `models.dev` theo yêu cầu qua SQLite, làm phẳng đồ thị mã nguồn và tinh gọn ký hiệu, cơ chế ngủ/thu hồi bộ nhớ đệm theo tầng khi nhàn rỗi, giảm bộ nhớ đệm trang SQLite, IndexedDB phân đoạn và trì hoãn tô sáng cú pháp — nâng cao rõ rệt khả năng tương thích cho thiết bị ít RAM.
- **Tinh chỉnh theo hệ điều hành**: Mọi nền tảng đều mặc định dùng bộ cấp phát gốc `System` của hệ điều hành (Windows chuyển về `HeapAlloc` gốc để loại bỏ tình trạng giữ đoạn bộ nhớ phình to, vẫn giữ tùy chọn `JEIKCODE_ALLOCATOR=mimalloc`); macOS và Linux tự động bật `mmap` cho SQLite khi RAM khả dụng ≥ 1.5 GiB.

### 2. Tái cấu trúc lưu trữ: SQLite phân mảnh và di chuyển nhanh hơn 12 lần

- Chuyển phiên làm việc từ các tệp JSON rời rạc sang **kiến trúc SQLite phân mảnh** (tự chọn `1 | 4 | 8` phân mảnh theo RAM, tối đa `16` qua `JEIKCODE_SQLITE_SHARDS`), kết hợp kho phương tiện khử trùng lặp toàn cục và `telemetry.db` thống nhất.
- Giữ đầy đủ và lập chỉ mục các sự kiện nén, thử lại, lỗi, cảnh báo, cắt bớt, giới hạn tốc độ, hết thời gian chờ cùng đầu ra công cụ; hỗ trợ sao lưu `.tar.zst` và hoàn tác một chạm không mất dữ liệu.
- Công cụ di chuyển song song theo lô rút ngắn 1.092 phiên (2.28 GB) từ **~13 phút xuống ~1 phút**, kèm hộp thoại bật tức thì, quét nền, tiến trình tuyến tính và cảnh báo khi thoát giữa chừng (thu nhỏ vào khay hệ thống vẫn tiếp tục an toàn).

### 3. Thiết kế lại cấu hình mô hình: Tích hợp sẵn 337 nhà cung cấp

- Tách bạch Nhà cung cấp / Giao thức / Tài khoản / Điểm cuối với thiết lập một chạm, danh sách thả xuống có tìm kiếm, tái sử dụng và nhân bản thông tin xác thực, cờ đa phương thức, sắp xếp thông minh và hiển thị mức tắt suy luận là `None`.

### 4. Độ tin cậy tiền nén và tăng cường bảo mật từ xa

- Yêu cầu tóm tắt nén chuyển sang `ToolChoice::Auto`, tự động rơi về bản ghi văn bản thuần không dùng công cụ khi gặp lỗi 400 xác định hoặc gọi công cụ lặp lại, kèm cổng ngân sách, thử lại HTTP 413 và nén hạ cấp chéo mô hình.
- Truy cập từ xa bổ sung quy tắc CIDR, Token TTL, xoay vòng nguyên tử và khởi động lại nhận biết trạng thái bận; vỏ desktop được miễn hết hạn TTL riêng và tự khóa khi Token bị đổi từ bên ngoài.

### 5. Hoàn thiện luồng phát trực tiếp, công cụ và trải nghiệm

- Khắc phục `#137` nhờ thống nhất hợp đồng định danh/phiên bản `(message_id, part_id, part_rev)`, xử lý triệt để mất ký tự/dấu câu/xuống dòng lặp lại và lỗi kết xuất canvas do backend.
- Cải thiện `code_explore`, `edit`, độ ổn định PTY, quy tắc nhất quán trong `System Rules.md` và API tương thích; rút gọn chú thích khay hệ thống thành `JeikCode`.

Hãy chuyển sang kênh **Beta** trong Cài đặt → Cập nhật phần mềm để trải nghiệm `v7.8.0-beta.0`. Vui lòng không ép thoát khi đang nâng cấp lịch sử phiên cũ (có thể thu nhỏ vào khay hệ thống). Cảm ơn bạn đã đồng hành!
