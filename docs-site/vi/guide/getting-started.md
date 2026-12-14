# Bắt đầu nhanh

Hướng dẫn này sẽ đưa bạn đi qua quy trình làm việc cốt lõi của JeikCode từ đầu.

---

## 1. Cài đặt JeikCode

Trước khi bắt đầu, vui lòng tham khảo [Hướng dẫn cài đặt](/vi/guide/installation) để cài đặt JeikCode.

---

## 2. Bốn cách khởi chạy JeikCode

JeikCode hỗ trợ bốn chế độ khởi chạy phù hợp với thói quen phát triển và môi trường mạng của bạn:

### Cách 1: Ứng dụng Desktop (Khuyên dùng)

Nếu bạn thích ứng dụng giao diện đồ họa gốc, hãy mở JeikCode trực tiếp từ màn hình nền hoặc trình khởi chạy ứng dụng:

- **Giao diện sẵn sàng sử dụng**: Khởi động ngay với cửa sổ desktop gốc, không cần gõ lệnh thủ công;
- **Lắng nghe toàn mạng kèm token tự động**: Máy chủ nền của bản desktop mặc định gắn vào `0.0.0.0` và tự động tạo một token truy cập ngẫu nhiên bảo mật mật mã học;
- **Cộng tác mượt mà đa thiết bị**: Ngoài việc dùng ngay tại máy, hãy mở URL hiển thị kèm token trên điện thoại, máy tính bảng hoặc một laptop khác trong cùng mạng để cộng tác liền mạch.

---

### Cách 2: CLI tương tác trong Terminal (TUI)

Nếu bạn thích dòng lệnh, hãy mở terminal trong thư mục dự án, gõ `jeikcode` và nhấn Enter:

```bash
jeikcode
```

Trong lần chạy đầu tiên, JeikCode sẽ hướng dẫn bạn cấu hình mô hình cơ bản. Bạn cũng có thể truyền trực tiếp đường dẫn dự án hoặc một tác vụ đơn lẻ:

```bash
# Khởi chạy TUI tương tác trong một thư mục cụ thể
jeikcode /path/to/my-project

# Thực thi không tương tác (headless) cho một tác vụ đơn lẻ
jeikcode run "Analyze dependencies in this project and generate a security report"
```

---

### Cách 3: Khởi chạy WebUI từ Terminal

Khi đang ở trong terminal tương tác, nếu muốn chuyển sang giao diện Web trên trình duyệt, chỉ cần nhập lệnh gạch chéo vào ô nhập liệu:

```text
/webui
```

JeikCode sẽ khởi chạy một dịch vụ HTTP cục bộ và tự động mở trình duyệt của bạn. Giao diện trình duyệt và terminal luôn duy trì **đồng bộ hai chiều theo thời gian thực (Live Sync)**. Để dừng dịch vụ, nhập `/webui stop`.

---

### Cách 4: Dịch vụ nền liên tục & Quản lý từ xa

Nếu bạn muốn chạy JeikCode như một dịch vụ nền luôn bật hoặc triển khai trên máy chủ/gateway từ xa, hãy chạy một lệnh duy nhất trong terminal:

```bash
# Khởi chạy dịch vụ nền và làm theo trình hướng dẫn để bật tự khởi động
jeikcode --host 0.0.0.0 --port 13457 --token sk-your-secret-token
```

CLI tự động nhận diện hệ điều hành của bạn (Linux, macOS, Windows, OpenWrt) để cấu hình dịch vụ nền tự khởi động phù hợp và in ra URL quản lý WebUI từ xa.

> 💡 **Chi tiết tự khởi động & đồng bộ đa thiết bị**: Để biết sâu hơn về cơ chế tự khởi động của CLI và trình lắng nghe tích hợp trên desktop, xem hướng dẫn chuyên sâu [Tự khởi động & Truy cập từ xa](/vi/guide/autostart-and-remote).

---

## 3. CodeExplore & Truy xuất ngữ nghĩa

> 💡 **Chương chuyên sâu**: Để xem chi tiết về từ điển đồng nghĩa song ngữ, cấu trúc liên kết AST và các ngôn ngữ được hỗ trợ, tham khảo trang chuyên đề [CodeExplore](/vi/usage/codegraph).

CodeExplore cung cấp khả năng phân tích kiến trúc và luồng mã chuyên sâu, giúp Agent có cái nhìn tổng quan toàn bộ cấu trúc repository.

Trong điều kiện thông thường khi phát triển trong một repository dự án chuẩn, bạn thường không cần tạo chỉ mục mã thủ công. Agent được tự động hướng dẫn xây dựng chỉ mục đúng thời điểm và cập nhật theo thời gian thực. **Tuy nhiên, nếu bạn đang làm việc tại thư mục gốc chứa nhiều repository không thuộc cùng một dự án, bạn nên tạo chỉ mục thủ công (ưu tiên vào từng repository con để xây dựng chỉ mục riêng, tránh nhiễu chéo dự án và nhầm lẫn ký hiệu; trừ khi thiết lập multi-repo của bạn là frontend + backend gắn kết chặt chẽ của cùng một dự án, khi đó việc lập chỉ mục chung sẽ hợp lý hơn)**.

Các lệnh tạo chỉ mục thủ công như sau:

### Tạo chỉ mục thủ công

Chạy lệnh `init` tại thư mục gốc của repository đích để phân tích codebase và tạo bộ nhớ đệm chỉ trong vài giây:

```bash
# Tạo chỉ mục lần đầu hoặc cập nhật tăng dần
jeikcode init

# Ép quét lại toàn bộ và lập chỉ mục sạch cho repository
jeikcode init --force
```

---

### Tính năng cốt lõi

1. **Hỗ trợ đa ngôn ngữ rộng rãi**:
   - Sử dụng bộ phân tích cú pháp Tree-Sitter, hỗ trợ **Rust, TypeScript, JavaScript, Python, Go, Java, C, C++, C#, Vue, PHP, Ruby** và nhiều ngôn ngữ khác;
2. **Chi phí tài nguyên cực thấp & cập nhật tăng dần không cần can thiệp**:
   - Mức chiếm dụng bộ nhớ cực thấp, không tiêu tốn CPU khi rảnh;
   - Theo dõi thay đổi tệp theo thời gian thực với thời gian vá tăng dần cho từng tệp chỉ 1~3ms — **hoàn toàn rảnh tay sau đó, tự động giám sát thay đổi tệp mà không cần bảo trì**;
3. **Vượt xa công cụ truyền thống: Truy xuất bằng ngôn ngữ tự nhiên & thuật ngữ nghiệp vụ**:
   - Các công cụ tìm kiếm mã truyền thống chỉ dựa vào khớp chính xác tên ký hiệu và AST;
   - JeikCode CodeExplore kết hợp từ điển đồng nghĩa chuyên ngành song ngữ (`thesaurus`) với cấu trúc liên kết lời gọi hàm. **Quan trọng nhất là công cụ hỗ trợ đặt câu hỏi thuần túy bằng ngôn ngữ tự nhiên hoặc thuật ngữ nghiệp vụ** (ví dụ: "hủy đơn hàng khi quá thời gian hoạt động như thế nào?", "bộ chặn xác thực phát huy tác dụng ở đâu?"), và Agent sẽ định vị chính xác các đoạn triển khai liên quan cùng chuỗi gọi đầu nguồn/cuối nguồn.

---

## 4. Terminal tương tác (TUI)

Khi bước vào môi trường terminal, bạn sẽ thấy giao diện terminal văn bản đa dạng của JeikCode:

```text
┌────────────────────────────────────────────────────────┐
│ JeikCode v7.1.x                [Model: claude-3-7-sonnet]│
├────────────────────────────────────────────────────────┤
│ > Hello! I'm JeikCode. Ready to help with your code.   │
│                                                        │
├────────────────────────────────────────────────────────┤
│ Type your prompt and press Enter. Type / for commands. │
└────────────────────────────────────────────────────────┘
```

- **Ô nhập liệu phía dưới**: Nhập tác vụ bằng ngôn ngữ tự nhiên (ví dụ: "Refactor authentication from JWT to Session cookies").
- **Lệnh gạch chéo**: Gõ `/` để mở nhanh menu lệnh (`/help`, `/webui`, `/model`, `/clear`, v.v.).
- **Thẻ công cụ trực tiếp**: Quá trình thực thi công cụ (đọc/ghi tệp, lệnh shell, tìm kiếm) hiển thị các thẻ mở rộng được theo thời gian thực kèm trạng thái thực thi.

---

## 5. Bước tiếp theo

- Cập nhật, khôi phục phiên bản cũ hoặc gỡ cài đặt: [Cập nhật & Gỡ cài đặt](/vi/guide/updates)
- Khám phá CodeGraph và truy xuất ngữ nghĩa: [CodeExplore](/vi/usage/codegraph)
- Tìm hiểu cấu hình cốt lõi và thiết lập tự động: [Cấu hình nhanh bằng AI](/vi/guide/configuration)
- Tìm hiểu cách cấu hình mô hình và tài khoản nhà cung cấp: [Cấu hình mô hình](/vi/guide/login)
- Khám phá các lệnh và phím tắt: [Lệnh gạch chéo & Phím tắt](/vi/usage/slash-commands)
- Khám phá WebUI và cộng tác từ xa: [WebUI & Truy cập từ xa](/vi/usage/webui)
