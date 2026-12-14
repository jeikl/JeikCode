<div align="center">
  <img src="./assets/jeikcode-logo.svg" alt="JeikCode Logo" width="120" />
  <h1>JeikCode: Đồ thị mã nguồn gốc · Bộ nhớ đệm KV tối đa · Tác nhân tất cả trong một đa nền tảng (TUI / WebUI / Desktop)</h1>
  <p><strong>Đồ thị mã nguồn gốc · Bảo vệ bộ nhớ đệm KV 98–99% · Tác nhân đa nền tảng (TUI, WebUI, Desktop) · Tự phục hồi siêu tốc</strong></p>
  <p>
    <em>Tác nhân lập trình AI tự hành thế hệ mới được thiết kế riêng cho phát triển phần mềm phức tạp trong môi trường sản xuất — loại bỏ phình ngữ cảnh, vòng lặp công cụ lỗi và mất bộ nhớ đệm.</em>
  </p>
  <p>
    <a href="./README.md"><strong>English (Default)</strong></a> · <a href="./README.zh-CN.md"><strong>简体中文</strong></a> · <a href="./README.zh-TW.md"><strong>繁體中文</strong></a> · <a href="./README.ja.md"><strong>日本語</strong></a> · <a href="./README.ko.md"><strong>한국어</strong></a> · <a href="./README.ru.md"><strong>Русский</strong></a> · <a href="./README.fr.md"><strong>Français</strong></a> · <a href="./README.es.md"><strong>Español</strong></a> · <a href="./README.de.md"><strong>Deutsch</strong></a> · <a href="./README.ar.md"><strong>العربية</strong></a> · <strong>Tiếng Việt</strong>
  </p>
  <p>
    <a href="https://github.com/jeikl/JeikCode/releases" target="_blank">
      <img src="https://img.shields.io/github/v/release/jeikl/JeikCode?color=blue&label=version" alt="version">
    </a>
    <img src="https://img.shields.io/badge/rust-1.93%2B-orange.svg" alt="rust">
    <img src="https://img.shields.io/badge/license-Commercial%20Use%20Requires%20Authorization-blue.svg" alt="license">
    <img src="https://img.shields.io/badge/platform-macOS%20%7C%20Linux%20%7C%20Windows-lightgrey.svg" alt="platform">
    <a href="https://github.com/jeikl/JeikCode" target="_blank">
      <img src="https://img.shields.io/github/stars/jeikl/JeikCode?style=social" alt="GitHub Stars"/>
    </a>
  </p>
  <p>⭐ <a href="https://jeikcode.top"><strong>Trang web chính thức và tài liệu hướng dẫn</strong></a></p>
</div>

---

## ✨ Điểm nổi bật

JeikCode là agent lập trình AI dựa trên Rust dành cho kho mã thực tế. Kết hợp tìm kiếm đồ thị mã bằng ngôn ngữ tự nhiên, cache prompt ổn định và hệ thống công cụ tùy chỉnh trên terminal, desktop và WebUI.

- **CodeExplore**: tìm ký hiệu, chuỗi gọi và phụ thuộc bằng ngôn ngữ tự nhiên.
- **Cache ổn định**: giữ tiền tố prompt ổn định để giảm độ trễ và chi phí token.
- **Công cụ gọn**: giảm việc lặp lại và lỗi công cụ có thể tránh.
- **Điều khiển đa nền tảng**: dùng cùng agent trên TUI, WebUI, desktop và máy chủ headless, với prompt, công cụ, MCP và Skills tùy chỉnh.

<p align="center">
  <img src="./assets/jeikcode-desktop.png" width="900" alt="Không gian làm việc JeikCode Desktop" />
</p>

## 🚀 Cài đặt và bắt đầu nhanh

[👉 **Người dùng tại Trung Quốc đại lục: Nhấn vào đây để tải xuống (Trang chủ & Mirror)**](https://jeikcode.top)

### 1. Cài đặt một dòng & Nhờ AI cài đặt (khuyến nghị)

**Nhờ AI cài đặt (sao chép prompt này gửi cho trợ lý AI)**

```text
Hãy giúp người dùng cài đặt JeikCode. Nếu chưa rõ, hãy kiểm tra hệ điều hành/kiến trúc, hỏi người dùng muốn cài Desktop + TUI hay chỉ TUI và đưa ra gợi ý phù hợp: https://jeikcode.top/vi/guide/installation.html
```

**Cài đặt một dòng (Tự động cài Desktop + TUI)**

```bash
# Linux / macOS / OpenWrt
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

```powershell
# Windows (PowerShell)
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

> Thiết bị không giao diện (box, NAS, router phần mềm) chỉ cần binary CLI. Xem thêm [Hướng dẫn cài đặt](https://jeikcode.top/vi/guide/installation).

### 2. Cài đặt thủ công ứng dụng desktop

Ứng dụng desktop đa nền tảng dùng ngay, tích hợp WebUI và tự động thêm CLI `jeikcode` vào PATH:

| Hệ điều hành / kiến trúc | Bộ cài | Mô tả |
| :--- | :--- | :--- |
| **Windows** (64-bit) | [📥 **Tải bộ cài Windows (.exe)**](https://github.com/jeikl/JeikCode/releases/latest) | Trình cài đặt đồ họa |
| **macOS** (Apple Silicon / Intel) | [🍏 **Tải bộ cài macOS (.dmg)**](https://github.com/jeikl/JeikCode/releases/latest) | Hỗ trợ Apple Mac |
| **Linux** (x64: Debian / Ubuntu / phổ thông) | [🐧 **Tải gói Linux (.deb / .AppImage)**](https://github.com/jeikl/JeikCode/releases/latest) | Gói chạy độc lập |

> 🍎 **macOS: sửa lỗi «ứng dụng bị hỏng và không thể mở»**:
> Kéo ứng dụng vào `/Applications`, sau đó chạy trong Terminal:
> `xattr -cr "/Applications/JeikCode Desktop.app"`

---

## 🖼️ Xem trước sản phẩm

### CodeExplore

Xây dựng đồ thị mã ngay trong WebUI bằng `/init`.

<p align="center">
  <img src="./assets/jeikcode-codegraph.png" width="900" alt="Xây dựng đồ thị mã từ WebUI" />
</p>

### Hiệu quả cache

Kiểm tra lượng token và cache sau mỗi yêu cầu.

<p align="center">
  <img src="./assets/jeikcode-cache.png" width="900" alt="Thống kê cache hit của JeikCode" />
</p>

---

## 💡 Bắt đầu nhanh

Di chuyển vào bất kỳ kho mã nào và chạy:

```bash
cd /path/to/your/project
jeikcode
```

Tùy chọn CLI thường dùng:
```bash
# Khởi động trong thư mục chỉ định
jeikcode -C /path/to/project

# Mở WebUI trong trình duyệt
jeikcode webui

# Tiếp tục phiên trước
jeikcode -c

# Chạy tác vụ không giao diện (CI/CD và script)
jeikcode -p "Investigate and fix OAuth callback 404 issue"

# Nâng cấp lên bản mới nhất một chạm
jeikcode update
```

---

## 📝 Nhật ký thay đổi (Changelog)

> Lịch sử đầy đủ tại [CHANGELOG.md](./CHANGELOG.md) và [GitHub Releases](https://github.com/jeikl/JeikCode/releases).

---

## ☕ Hỗ trợ và tài trợ

Nếu JeikCode hữu ích cho quy trình của bạn, hãy ủng hộ quá trình phát triển và duy trì mã nguồn mở!

<div align="center">
  <img src="./assets/jeikpaypal.jpg" width="220" alt="PayPal Sponsor QR Code" style="border-radius: 8px; box-shadow: 0 4px 12px rgba(0,0,0,0.15);" />
</div>

---


## 📄 Giấy phép

Dự án sử dụng **Giấy phép Cho phép Thương mại JeikCode**. Việc sử dụng, sửa đổi và phân phối phi thương mại được tự do. Mọi hình thức sử dụng thương mại đều cần được tác giả cho phép bằng văn bản trước. Xem [LICENSE](./LICENSE).
