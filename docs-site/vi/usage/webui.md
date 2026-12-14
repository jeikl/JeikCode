# WebUI & Truy cập từ xa

Bên cạnh môi trường terminal tương tác (TUI), JeikCode còn tích hợp giao diện người dùng đồ họa trên nền web. Giao diện này không chỉ cung cấp không gian trực quan cho các cuộc hội thoại nhiều lượt và quản lý workspace trong trình duyệt, mà còn chia sẻ chính xác cùng ngữ cảnh phiên trực tiếp với terminal theo thời gian thực, hỗ trợ truy cập từ xa linh hoạt qua mạng nội bộ và internet công cộng.

---

## Các cách khởi chạy WebUI

### Cách 1: Ứng dụng Desktop (Khuyên dùng)

Cài đặt ứng dụng desktop chính thức (Windows / macOS / Linux) và khởi chạy trực tiếp:

- **Giao diện gốc tức thì**: Nhấp đúp vào biểu tượng để mở cửa sổ gốc với đầy đủ tính năng trò chuyện và workspace;
- **Tự động gắn toàn mạng & tạo Token**: Máy chủ nền của bản desktop mặc định gắn vào `0.0.0.0` và tạo một token truy cập ngẫu nhiên bảo mật mật mã học;
- **Cộng tác cục bộ & đa thiết bị liền mạch**: Cửa sổ cục bộ tự động mở với token đã được điền sẵn. Các thiết bị khác trong cùng mạng nội bộ (điện thoại, máy tính bảng, laptop) có thể truy cập trực tiếp `http://<your-ip>:13457/?token=<random-token>` trên trình duyệt để cộng tác mượt mà.

---

### Cách 2: Khởi chạy một chạm từ Terminal tương tác

Trong bất kỳ phiên terminal JeikCode đang hoạt động nào, chỉ cần gõ lệnh gạch chéo:

```text
/webui
```

Lệnh này sẽ tự động:
1. Khởi chạy một máy chủ HTTP / WebSocket gọn nhẹ trên máy cục bộ của bạn (mặc định: `127.0.0.1:13457`);
2. Mở trình duyệt mặc định tới `http://127.0.0.1:13457/?token=<security-token>`;
3. Đồng bộ hóa phiên terminal đang hoạt động với giao diện trình duyệt theo thời gian thực.

Để dừng dịch vụ WebUI, gõ vào terminal:

```text
/webui stop
```

---

### Cách 3: Khởi chạy trực tiếp qua lệnh CLI

Trong môi trường máy chủ headless, hoặc khi bạn muốn bỏ qua terminal TUI, hãy truyền trực tiếp tham số từ dòng lệnh:

```bash
# Lắng nghe trên mọi giao diện mạng kèm token xác thực (Bảo mật: BẮT BUỘC có token khi mở ra công cộng)
jeikcode --host 0.0.0.0 --port 13457 --token your-secret-token

# Hoặc dùng lệnh con serve / daemon tương đương
jeikcode serve --host 0.0.0.0 --port 13457 --token your-secret-token

# Chế độ không token (Chỉ cho phép trong mạng riêng tư hoàn toàn tin cậy và cô lập)
jeikcode --host 0.0.0.0 --port 13457 --no-token
```

> 🔒 **Yêu cầu bảo mật**: Khi gắn vào bất kỳ địa chỉ nào không phải loopback (khác `127.0.0.1` hoặc `localhost`), **máy chủ bắt buộc phải có token truy cập thông qua `--token` hoặc biến môi trường `JEIKCODE_SERVER_TOKEN`**. Khởi chạy không có token trên giao diện mạng ngoài sẽ tự động từ chối chạy để ngăn thực thi lệnh trái phép hoặc chỉnh sửa hệ thống tệp.

---

## Hướng dẫn truy cập từ xa & di động an toàn

::: danger Bảo mật là ưu tiên hàng đầu: Bắt buộc xác thực khi mở ra công cộng
JeikCode có quyền thực thi các lệnh shell tùy ý và chỉnh sửa tệp mã nguồn cục bộ. **Việc mở ra công cộng bắt buộc phải có token truy cập, và các cổng công cộng không xác thực sẽ bị từ chối nghiêm ngặt.**
:::

### Lựa chọn 1: Mạng phủ riêng tư (EasyTier / Tailscale / WireGuard / P2P VPN)
1. Cài đặt EasyTier, Tailscale hoặc WireGuard trên máy phát triển và điện thoại/laptop của bạn;
2. Gắn máy chủ vào địa chỉ VPN của bạn:
   ```bash
   jeikcode --host <VPN-IP> --port 13457 --token your-token
   ```
3. Kết nối từ trình duyệt di động bằng địa chỉ IP VPN được mã hóa mà không có rủi ro phơi bày công cộng.

### Lựa chọn 2: Đường hầm chuyển tiếp cổng SSH (SSH Tunnel)
Khi phát triển trên máy chủ đám mây từ xa:

```bash
# Chạy chuyển tiếp cổng trên máy trạm cục bộ của bạn
ssh -N -L 13457:127.0.0.1:13457 user@your-remote-server
```

Mở `http://127.0.0.1:13457/?token=...` trong trình duyệt cục bộ để truy cập phiên từ xa một cách an toàn.

### Lựa chọn 3: Reverse Proxy Nginx + HTTPS + HTTP Basic Auth
Khi cung cấp quyền truy cập dùng chung qua tên miền riêng, hãy bắt buộc mã hóa SSL và xác thực mật khẩu:

```nginx
location / {
    # Bắt buộc xác thực HTTP cơ bản
    auth_basic "JeikCode Workspace";
    auth_basic_user_file /etc/nginx/.htpasswd;

    # Proxy tới daemon cục bộ
    proxy_pass http://127.0.0.1:13457;
    proxy_http_version 1.1;

    # Header WebSocket bắt buộc cho Live Sync
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection "upgrade";
    proxy_set_header Host $host;
    proxy_set_header X-Real-IP $remote_addr;
}
```

### Lựa chọn 4: IPv6 công cộng + DDNS + Truy cập qua Token (Siêu nhanh & Khuyên dùng)
Khi khởi chạy với `--host 0.0.0.0` tiêu chuẩn, JeikCode mặc định tự động thử lắng nghe hai ngăn xếp cho cả IPv4 và IPv6 (`[::]`) mà không cần cấu hình phức tạp. Hầu hết mạng băng thông rộng gia đình và mạng di động hiện nay đều có địa chỉ IPv6 công cộng gốc:
1. **Khởi động máy chủ (Mặc định Dual-Stack)**:
   ```bash
   # --host 0.0.0.0 tự động thử lắng nghe dual-stack (IPv4 + IPv6) với token bảo mật
   jeikcode --host 0.0.0.0 --port 13457 --token your-secret-token
   ```
2. **Kết hợp với Dynamic DNS (DDNS)**: Nếu bạn sở hữu tên miền, hãy dùng công cụ DDNS (như DDNS-Go, Cloudflare DDNS hoặc DNS của nhà cung cấp đám mây) để tự động ánh xạ IPv6 động của máy chủ vào một tên miền phụ (ví dụ `jeik.yourdomain.com`);
3. **Truy cập trực tiếp siêu nhanh**: Truy cập thẳng từ điện thoại hoặc laptop từ xa qua `http://jeik.yourdomain.com:13457/?token=your-secret-token` (hoặc `http://[your-ipv6-address]:13457/?token=...`) mà không tốn chi phí trung gian qua VPN bên thứ ba, vẫn được bảo vệ bằng token bí mật của bạn.
