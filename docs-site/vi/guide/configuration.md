# Cấu hình nhanh bằng AI

JeikCode hỗ trợ bộ tùy chỉnh cấu hình phong phú, bao gồm endpoint mô hình, dịch vụ MCP, thư viện Agent Skills, thời gian chờ công cụ và chính sách bảo mật. Hệ thống cung cấp hai cách cấu hình linh hoạt:

- **Cách 1: Tự động cấu hình bằng AI (Rất khuyến khích)**: Sau khi thiết lập ban đầu, bạn không cần nhớ cú pháp TOML phức tạp. Chỉ cần yêu cầu JeikCode bằng ngôn ngữ tự nhiên điều bạn muốn cấu hình (ví dụ: "Cấu hình API key DeepSeek của tôi là sk-xxx và đặt làm mô hình mặc định" hoặc "Gắn máy chủ Chrome DevTools MCP"). AI tích hợp sẵn sẽ tự động cập nhật tệp cấu hình và kích hoạt nạp nóng tức thì, áp dụng thay đổi mà không cần khởi động lại!
- **Cách 2: Cấu hình thủ công**: Nếu bạn thích kiểm soát chi tiết thủ công, các tệp cấu hình cốt lõi và dữ liệu lưu trữ của JeikCode mặc định nằm tại `~/.jeikcode`.

---

## 1. Đường dẫn cấu hình & lưu trữ cốt lõi (`~/.jeikcode`)

Các tệp cấu hình và tài nguyên lưu trữ của JeikCode nằm trong thư mục người dùng của bạn:
- **Linux / macOS**: `~/.jeikcode/config.toml` (hoặc `$JEIKCODE_HOME/config.toml`)
- **Windows**: `C:\Users\<username>\.jeikcode\config.toml`

Các thành phần chính bên trong `~/.jeikcode`:
- `config.toml`: Tệp cấu hình cốt lõi (thông tin xác thực mô hình, tham số toàn cục, thời gian chờ)
- `mcp.json`: Sổ đăng ký máy chủ MCP (Model Context Protocol) toàn cục
- `skills/`: Thư mục danh mục Agent Skills tùy chỉnh
- `teaches/`: Kho tri thức hệ thống dạng mô-đun tích hợp sẵn (phục vụ AI tham chiếu và tự khắc phục)

---

## 2. Cấu hình mặc định toàn cục

```toml
# =============================================================================
# Giá trị mặc định cấp cao nhất toàn cục (Phải nằm ở đầu tệp)
# =============================================================================
default_model = "deepseek/flash"                 # Mô hình mặc định nạp khi khởi động
language = "zh-CN"                             # Ngôn ngữ giao diện & tương tác
auto_update = false                            # Tự động cập nhật (mặc định tắt)
keep_interrupted_context = true                # Giữ lại ngữ cảnh dang dở khi bấm Ctrl-C / ngắt giữa chừng
```

---

## 3. Thời gian chờ lệnh và công cụ (`[tools.bash]` & `[tools.timeouts]`)

Kiểm soát giới hạn vòng đời tiến trình con và ngân sách thời gian chờ của từng công cụ:

```toml
[tools.bash]
default_timeout_secs = 120                     # Thời gian chờ mặc định cho lệnh tương tác !cmd (giây)
max_timeout_secs = 3600                        # Giới hạn thời gian sống tối đa của tiến trình con (giây)

[tools.timeouts]
search_secs = 20                               # Thời gian chờ tìm kiếm grep / glob (giây)
web_request_secs = 72                          # Thời gian chờ yêu cầu HTTP web_fetch / web_search (giây)
mcp_secs = 180                                 # Thời gian chờ cho mỗi lượt gọi công cụ MCP (giây)
```

---

## 4. Chính sách bảo mật mạng (`[security.network]`)

Để người dùng và quản trị viên kiểm soát lưu lượng SSRF ra ngoài và truy cập mạng nội bộ, hãy cấu hình `[security.network]` trong `config.toml` hoặc qua **Cài đặt hệ thống**:

```toml
[security.network.web_fetch]
mode = "strict"           # "strict" (mặc định) | "local" | "custom"
allow_loopback = false
allow_private = false
allow_link_local = false
allow_cgnat = false

[security.network.upstream_models]
mode = "local"            # "local" (mặc định, hỗ trợ Ollama/vLLM) | "strict" | "custom"
allow_loopback = true
allow_private = true
allow_link_local = false
allow_cgnat = true
```

| Chế độ | Loopback | Riêng tư (RFC1918 / ULA) | Link-Local | CGNAT phi metadata | Cloud Metadata |
| --- | --- | --- | --- | --- | --- |
| `strict` | Chặn | Chặn | Chặn | Chặn | Luôn chặn |
| `local` | Cho phép | Cho phép | Chặn | Cho phép | Luôn chặn |
| `custom` | Theo cờ | Theo cờ | Theo cờ | Theo cờ | Luôn chặn |

> Các endpoint cloud metadata (`169.254.169.254`, `169.254.170.2`, `100.100.100.200`, `fd00:ec2::254`, `metadata.google.internal`, `metadata.goog`, `instance-data`), cơ chế cô lập thông tin xác thực, ghim DNS và kiểm soát chuyển hướng luôn được thực thi bất kể chế độ nào.

---

## 5. Hướng dẫn cấu hình chuyên sâu

JeikCode chia nhỏ từng nhóm tính năng thành các trang tài liệu riêng:

- **[Cấu hình mô hình](/vi/guide/login)**: Thiết lập tài khoản nhà cung cấp (`provider_accounts`), hồ sơ mô hình (`models`), ngân sách suy luận và bộ tiền xử lý thị giác;
- **[MCP (Model Context Protocol)](/vi/advanced/mcp)**: Kết nối cơ sở dữ liệu ngoài, tự động hóa trình duyệt và máy chủ công cụ cục bộ;
- **[Hệ sinh thái Skills](/vi/advanced/skills)**: Viết và quản lý quy trình nghiệp vụ tùy chỉnh cùng các mẫu prompt.
