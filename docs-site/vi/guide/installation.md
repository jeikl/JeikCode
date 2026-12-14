# Cài đặt nhanh (Script một dòng, Desktop, File đơn)

JeikCode cung cấp hai dòng sản phẩm từ cùng một lõi Rust:

- **Headless / TUI** — một tệp nhị phân `jeikcode` độc lập tích hợp sẵn WebUI, HTTP API, đăng ký dịch vụ hệ thống và tự động cập nhật. Phù hợp cho máy chủ, NAS, router OpenWrt, thiết bị nhúng và CI.
- **Desktop** — vỏ ứng dụng Tauri dành cho máy có giao diện đồ họa, mở cùng một WebUI và tự động thêm `jeikcode` vào `PATH`.

## Cài đặt một dòng (Khuyên dùng: Tự động cài Desktop + TUI)

Trình cài đặt một dòng tự động nhận diện hệ điều hành và kiến trúc CPU, xác minh SHA256 và kích thước tệp, rồi hướng dẫn bạn cài đặt Desktop hoặc TUI. Chọn một trong ba kênh dưới đây:

### 1. Trang chính thức JeikCode (Hỗ trợ Trung Quốc đại lục + Quốc tế, Khuyên dùng)

**Linux / macOS / OpenWrt (Terminal / Shell)**

```bash
curl -fsSL https://jeikcode.top/install.sh | sh
```

**Windows (PowerShell)**

```powershell
irm https://jeikcode.top/install.ps1 | iex
```

### 2. Script gốc từ GitHub

**Linux / macOS / OpenWrt (Terminal / Shell)**

```bash
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

**Windows (PowerShell)**

```powershell
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

### 3. Tùy chỉnh Mirror hoặc GitHub Proxy

Chỉ cần đặt `JEIKCODE_MIRROR` (tự động hỗ trợ tiền tố proxy GitHub, mẫu `{url}` hoặc mirror Releases):

**Linux / macOS / OpenWrt (Terminal / Shell)**

```bash
# Dùng tiền tố proxy GitHub (ví dụ ghfast.top)
curl -fsSL https://ghfast.top/https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | JEIKCODE_MIRROR=https://ghfast.top sh

# Hoặc dùng mirror Releases riêng
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | JEIKCODE_MIRROR=https://your-mirror.example.com/releases sh
```

**Windows (PowerShell)**

```powershell
# Dùng tiền tố proxy GitHub (ví dụ ghfast.top)
$env:JEIKCODE_MIRROR="https://ghfast.top"; irm https://ghfast.top/https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex

# Hoặc dùng mirror Releases riêng
$env:JEIKCODE_MIRROR="https://your-mirror.example.com/releases"; irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

### 4. Cài đặt không tương tác (Phù hợp Agent / CI)

```bash
# Linux / macOS / OpenWrt: -y chọn mặc định theo nền tảng, -n chỉ cài TUI
curl -fsSL https://jeikcode.top/install.sh | sh -s -- -y
curl -fsSL https://jeikcode.top/install.sh | sh -s -- -n
```

```powershell
# Windows (PowerShell): -y cài Desktop, -n chỉ cài TUI
& ([scriptblock]::Create((irm https://jeikcode.top/install.ps1))) -y
& ([scriptblock]::Create((irm https://jeikcode.top/install.ps1))) -n
```

## Cài đặt thủ công bản Desktop

Nếu muốn tự tải và cài đặt gói đồ họa cho **Windows, macOS hoặc Linux**, hãy tải bộ cài tại trang GitHub Releases:

[Tải thủ công bộ cài JeikCode Desktop](https://github.com/jeikl/JeikCode/releases/latest)

> Mẹo cho macOS khi tải qua trình duyệt: nếu macOS báo *"JeikCode Desktop.app is damaged and cannot be opened"*, hãy kéo ứng dụng vào `/Applications` rồi chạy `xattr -cr "/Applications/JeikCode Desktop.app"`. Dùng lệnh cài đặt một dòng ở trên sẽ tự động xử lý bước này.

## Tệp nhị phân độc lập & Biên dịch từ mã nguồn

Tài sản phát hành là **một tệp thực thi cho mỗi mục tiêu** (`.exe` trên Windows, không nén). Tải về từ [GitHub Releases](https://github.com/jeikl/JeikCode/releases), cấp quyền thực thi và đặt vào `PATH`.

Biên dịch từ mã nguồn (Rust 1.93+, cố định bởi `rust-toolchain.toml`):

```bash
git clone https://github.com/jeikl/JeikCode.git
cd JeikCode
cd webui && npm run build && cd ..
cargo install --path crates/jeikcode-cli --bin jeikcode --locked
```
