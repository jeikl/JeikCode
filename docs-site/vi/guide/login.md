# Cấu hình mô hình

JeikCode tách biệt **Tài khoản nhà cung cấp (`provider_accounts`)** khỏi **Hồ sơ mô hình (`models`)**, hỗ trợ API chính thức của các nhà cung cấp LLM lớn, cổng proxy và các runtime suy luận cục bộ tương thích OpenAI (như vLLM và LM Studio).

---

## 1. Các giao thức nhà cung cấp được hỗ trợ

JeikCode hỗ trợ gốc các giao thức giao tiếp LLM đầu nguồn sau:

- `chat-completions`: API và cổng proxy tương thích OpenAI Chat Completions
- `responses`: Giao thức streaming gốc OpenAI Responses
- `anthropic`: Giao thức Messages gốc của Anthropic Claude
- `gemini`: Giao thức gốc của Google Gemini

---

## 2. Mẫu cấu hình mô hình TOML cốt lõi

Cấu hình tài khoản nhà cung cấp và mô hình trong `~/.jeikcode/config.toml`:

```toml
# =============================================================================
# 1. Tài khoản nhà cung cấp [provider_accounts.<account_id>]
# =============================================================================
[provider_accounts.deepseek]
provider = "deepseek"                       # Các preset tích hợp sẵn: deepseek, openai, anthropic, zhipu, v.v.
api_key = "sk-xxxxxxxxxxxxxxxxxxxxxxxx"
# base_url = "https://api.deepseek.com/v1" # Các endpoint preset đã có sẵn; ghi đè tại đây nếu cần

[provider_accounts.custom-proxy]
provider = "openai-compatible"              # Giao thức OpenAI Chat Completions
api_key = "sk-xxxxxxxxxxxxxxxxxxxxxxxx"
base_url = "https://api.your-proxy.com/v1"

# =============================================================================
# 2. Hồ sơ mô hình [models."<account_id>/<model_alias>"]
# =============================================================================
[models."deepseek/flash"]
account = "deepseek"
model = "deepseek-flash"                   # ID mô hình thực tế ở đầu nguồn
context_window = 1000000                   # Giới hạn token cửa sổ ngữ cảnh (DeepSeek V4 hỗ trợ 1M)
max_tokens = 384000                        # Số token hoàn thành tối đa
reasoning_model = true                     # Khai báo là mô hình suy luận/tư duy
reasoning_history = "include"              # Chiến lược phát lại suy nghĩ: "include" | "exclude"
reasoning_effort = "max"                   # Mức ngân sách tư duy mặc định: "low" | "high" | "max"
reasoning_levels = ["low", "high", "max"]   # Chuyển nhanh các mức qua Ctrl+T trong terminal
image_input = true                         # Bật đầu vào hình ảnh đa phương thức trực tiếp
```

---

## 3. Quản lý bằng lệnh trong Terminal tương tác

Trong terminal tương tác, bạn không cần chỉnh sửa tệp thủ công mỗi lần; hãy quản lý mô hình và thông tin xác thực qua các lệnh gạch chéo:

### Chuyển mô hình đang hoạt động (`/model`)

```text
/model
```

Mở menu tương tác hiển thị các mô hình đã cấu hình và mô hình chính đang hoạt động. Dùng các phím mũi tên để chuyển nhanh giữa các mô hình.

### Cấu hình nhà cung cấp & API Key (`/provider`)

```text
/provider
```

Thêm hoặc chỉnh sửa tương tác các tài khoản nhà cung cấp (DeepSeek, Anthropic Claude, OpenAI, Google Gemini, SiliconFlow, Zhipu AI, Moonshot, OpenRouter, v.v.) và nhập API key để ghi vào cấu hình.

---

## 4. Biến môi trường

Bạn cũng có thể xuất API key thông qua biến môi trường. JeikCode sẽ đọc chúng khi khởi động:

::: code-group

```bash [Linux / macOS]
# DeepSeek
export DEEPSEEK_API_KEY="sk-..."

# Anthropic Claude
export ANTHROPIC_API_KEY="sk-ant-..."

# OpenAI hoặc cổng tương thích
export OPENAI_API_KEY="sk-..."

# Google Gemini
export GEMINI_API_KEY="AIza..."
```

```powershell [Windows (PowerShell)]
# Phiên terminal hiện tại
$env:DEEPSEEK_API_KEY="sk-..."
$env:ANTHROPIC_API_KEY="sk-ant-..."
$env:OPENAI_API_KEY="sk-..."

# Biến môi trường người dùng vĩnh viễn
[Environment]::SetEnvironmentVariable("DEEPSEEK_API_KEY", "sk-...", "User")
```

:::

---

## 5. Dự phòng tiền xử lý thị giác (`vision_preprocessor_provider`)

Nếu mô hình chính đang dùng là mô hình lập trình chỉ xử lý văn bản nhưng bạn cần đính kèm ảnh chụp màn hình hoặc tài nguyên thiết kế:

```toml
# Hồ sơ mô hình dùng để tiền xử lý và phân tích tệp ảnh đính kèm
vision_preprocessor_provider = "custom/claude-sonnet"
```

Agent sẽ tự động chuyển hình ảnh đính kèm qua mô hình có khả năng thị giác này trước, phiên âm bố cục UI và stack trace thành mô tả có cấu trúc rồi mới gửi tới mô hình chính.
