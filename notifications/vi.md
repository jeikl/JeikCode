## Chào mừng bạn đến với JeikCode mới nhất

Để có trải nghiệm tốt nhất, chúng tôi **đặc biệt khuyến nghị nâng cấp lên v7.7.0 trở lên**.

Những cải tiến nổi bật trong bản cập nhật này:

- **Cải thiện mạnh độ ổn định**: Đã sửa hàng loạt lỗi trên WebUI, TUI và tiền nén ngữ cảnh, giúp hệ thống vận hành ổn định hơn nhiều.
- **Điều khiển đầu vào thiết bị đầu cuối dùng chung**: Bổ sung cơ chế bàn giao hai chiều giữa mô hình và người dùng cho các phiên tương tác, giúp xử lý nhập liệu hoặc xác nhận thủ công mượt mà hơn.
- **Nhất quán toàn vòng đời**: Đồng bộ thống nhất trạng thái phiên, tác vụ và đa giao diện, nâng tầm rõ rệt khả năng tự động hóa, tác vụ dài hơi và xử lý đồng thời.

### Kết quả thử nghiệm tác vụ dài hạn

Qua thử nghiệm thực tế với **DeepSeek-V4.1-flash-1214** trong gần **3 giờ** liên tục, JeikCode đạt chất lượng và trải nghiệm điều phối rất ấn tượng:

- Tận dụng tốt khoảng trống giữa các lần thực thi công cụ để chạy song song những tác vụ độc lập;
- Giữ vững tính liên tục của công việc sau nhiều lần nén ngữ cảnh.

### Cấu hình khuyến nghị

#### 1. Công cụ và thời gian chờ

![Cấu hình công cụ và thời gian chờ khuyến nghị](https://raw.githubusercontent.com/jeikl/JeikCode/beta/assets/notifications/v7-7-0-timeouts.png)

| Mục cài đặt | Giá trị khuyến nghị |
| :--- | :--- |
| Thang đánh thức tiến trình Bash | `60 s → 120 s → 240 s` |
| Chu kỳ kiểm tra thiết bị đầu cuối tương tác | `30 s` |
| Thời gian chờ gói đầu phản hồi | `240 s` |
| Thời gian chờ token đầu tiên | `240 s` |
| Thời gian chờ chuyển giai đoạn tối đa | `360 s` |

#### 2. Ngữ cảnh và nén

![Cấu hình ngữ cảnh và nén khuyến nghị](https://raw.githubusercontent.com/jeikl/JeikCode/beta/assets/notifications/v7-7-0-compaction.jpg)

| Mục cài đặt | Giá trị khuyến nghị | Xem trước cửa sổ 1M (980K đầu vào hiệu dụng) |
| :--- | :--- | :--- |
| Ngưỡng nén tiêu chuẩn | `88%` | `862.4K` |
| Mức kích hoạt trước khi nén | Tự động | `-48K` (bắt đầu từ `814.4K`) |
| Ngưỡng tối đa khi đang tiền nén | `95%` | `931K` |
| Thời gian chờ tối đa sau khi vượt ngưỡng | `10 s` | — |
| Tổng thời gian chờ tóm tắt nén | `600 s` | — |
| Tỷ lệ giữ lại hội thoại mới | `13%` | `≥ 127.4K` |

Cảm ơn bạn đã luôn đồng hành và đóng góp ý kiến cho JeikCode.
