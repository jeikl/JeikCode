# Tự khởi động & Truy cập từ xa

JeikCode có thể chạy như một dịch vụ nền luôn bật trên máy vật lý, máy chủ đám mây, NAS hoặc bộ định tuyến. Bạn có thể quản lý dịch vụ từ ứng dụng desktop hoặc bảng điều khiển truy cập từ xa trong WebUI.

## Tự khởi động trên Desktop

Mở **Cài đặt hệ thống** trong ứng dụng desktop và bật **Khởi chạy khi đăng nhập**. Windows khởi động JeikCode âm thầm ở khay hệ thống sau khi đăng nhập; macOS sử dụng `launchd` Launch Agent.

## Dịch vụ nền CLI

Khi bạn khởi chạy máy chủ từ một terminal tương tác, JeikCode sẽ hỏi có muốn đăng ký dịch vụ gốc của hệ điều hành hay không:

```bash
jeikcode --host 0.0.0.0 --port 13457 --token your-secure-token
# Tương đương:
jeikcode serve --host 0.0.0.0 --port 13457 --token your-secure-token

# Liệt kê các dịch vụ nền JeikCode đã cài đặt
jeikcode server list

# Dừng và gỡ bỏ một dịch vụ
jeikcode server uninstall <SERVICE_ID>
```

Sau khi xác nhận, JeikCode tự động cấu hình dịch vụ nền tảng:

- **Linux**: một `systemd` unit;
- **OpenWrt / iStoreOS**: một dịch vụ `procd`;
- **macOS**: một `launchd` Agent cấp người dùng;
- **Windows**: một tác vụ đăng nhập (logon task) khởi chạy JeikCode âm thầm.

Các môi trường không tương tác sẽ bỏ qua trình hướng dẫn thiết lập và giữ máy chủ chạy ở tiền cảnh.

## Truy cập từ xa qua WebUI

Cả ứng dụng desktop và WebUI đều có bảng **Truy cập từ xa** cho phép bạn cấu hình:

- Địa chỉ lắng nghe: `127.0.0.1` hoặc `0.0.0.0`;
- Cổng, mặc định là `13457`;
- Token truy cập;
- HTTP hoặc HTTPS;
- Chế độ chứng chỉ HTTPS: tự ký LAN, ACME theo tên miền hoặc PEM tùy chỉnh.

Sau khi bật truy cập từ xa, bảng điều khiển hiển thị các URL mạng LAN hoặc công khai có thể sao chép. Lắng nghe ngoài loopback mặc định yêu cầu phải có token; chỉ cho phép truy cập không cần token khi bạn chủ động tắt xác thực.
