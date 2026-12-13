# Cài đặt nhanh (Terminal, Desktop, Độc lập)

JeikCode phát hành hai dòng sản phẩm từ cùng một lõi Rust:

- **Headless** — một tệp nhị phân `jeikcode` độc lập duy nhất tích hợp sẵn WebUI, HTTP API, trình đăng ký dịch vụ máy chủ và trình tự cập nhật. Đây là lựa chọn phù hợp cho box, NAS, máy chủ và CI.
- **Desktop** — lớp vỏ Tauri cho máy có giao diện đồ họa. Ứng dụng mở cùng WebUI đó và thêm CLI vào `PATH`.

## Tải bản Desktop

Ứng dụng desktop hỗ trợ **Windows, macOS và Linux**.

[Tải trình cài đặt JeikCode desktop](https://github.com/jeikl/JeikCode/releases/latest)

> Khắc phục lỗi “app is damaged” trên macOS: kéo ứng dụng vào `/Applications`, sau đó chạy `xattr -cr "/Applications/JeikCode Desktop.app"`.

## Dòng lệnh Terminal (Terminal / TUI)

Nhân lõi được viết bằng Rust và hỗ trợ Linux, macOS, Windows và OpenWrt trên kiến trúc x64 / ARM64:

```bash [Linux / macOS / OpenWrt]
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

```powershell [Windows (PowerShell)]
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

Trình cài đặt tự động nhận diện hệ điều hành và kiến trúc CPU, đọc manifest phát hành, xác minh mã SHA256 cùng kích thước tệp, rồi cài đặt một tệp nhị phân duy nhất.

## Tệp nhị phân độc lập & Biên dịch từ mã nguồn

Tài sản phát hành là **một tệp thực thi cho mỗi nền tảng đích** (`.exe` trên Windows, không đóng gói nén). Hãy tải từ [GitHub Releases](https://github.com/jeikl/JeikCode/releases), cấp quyền thực thi và đặt vào `PATH`.

Để biên dịch từ mã nguồn (Rust 1.93+, được ghim bởi `rust-toolchain.toml`):

```bash
git clone https://github.com/jeikl/JeikCode.git
cd JeikCode
cd webui && npm run build && cd ..
cargo install --path crates/jeikcode-cli --bin jeikcode --locked
```
