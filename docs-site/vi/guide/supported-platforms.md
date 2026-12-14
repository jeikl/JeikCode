# Nền tảng được hỗ trợ

JeikCode phát hành hai dòng sản phẩm từ cùng một lõi Rust:

- **Headless** — một tệp nhị phân `jeikcode` độc lập duy nhất. Tệp này nhúng sẵn WebUI, HTTP API, trình cài đặt dịch vụ máy chủ (`systemd` / `procd` / `launchd` / tác vụ đăng nhập Windows) và trình tự cập nhật. Không cần Node.js, WebView hay runtime desktop.
- **Desktop** — một lớp vỏ Tauri gọn nhẹ mở cùng WebUI nhúng đó và sao chép chính CLI đó vào `PATH` của bạn.

Trang này là nguồn chuẩn duy nhất mô tả những gì quy trình phát hành thực sự xuất bản. Các bảng bên dưới được tạo từ [`scripts/platforms.json`](https://github.com/jeikl/JeikCode/blob/main/scripts/platforms.json) và được kiểm tra trong CI.

---

## Chính sách hỗ trợ

- **Chỉ hỗ trợ userland 64-bit.** Các tệp nhị phân phát hành nhắm tới `x86_64` và `aarch64`. Môi trường userland 32-bit trên phần cứng 64-bit (`armv8l`) không được hỗ trợ bởi các bản phát hành hiện tại.
- **Dung lượng đĩa:** tối thiểu **256 MB trống** cho tệp nhị phân, bộ nhớ đệm seed nhúng sẵn, chỉ mục mã SQLite và các tệp phiên làm việc.
- **Bộ nhớ RAM:** bản thân tệp nhị phân rất nhỏ; 512 MB RAM đủ cho TUI/daemon trên các dự án nhỏ. CodeGraph lưu đồ thị ký hiệu của workspace trong bộ nhớ, nên các repository cỡ trung bình hưởng lợi từ mức 1 GB+, còn các lệnh build/test do agent chạy sẽ cần thêm dung lượng RAM riêng.
- **Xác minh thực tế, không chỉ biên dịch.** Mọi bản build phát hành đều được kiểm tra đúng loại kiến trúc máy; các bản Linux phải là nhị phân tĩnh và tương thích page-size; các bản Linux được kiểm thử chạy thử (`--version` + `--host` + `GET /health`) trực tiếp hoặc qua QEMU trước khi phát hành.

---

## CLI Headless

<!-- >>> platforms:cli -->
| Binary headless | Hệ điều hành | Kiến trúc | Ghi chú |
| --- | --- | --- | --- |
| `darwin-arm64` | macOS | ARM64 | Binary Mach-O |
| `darwin-x64` | macOS | x64 | Binary Mach-O |
| `linux-arm64` | Linux | ARM64 | Binary musl tĩnh |
| `linux-x64` | Linux | x64 | Binary musl tĩnh |
| `windows-arm64` | Windows | ARM64 | Binary `.exe` |
| `windows-x64` | Windows | x64 | Binary `.exe` |
<!-- <<< platforms:cli -->

Cài đặt bằng lệnh một dòng chính thức:

```bash
# Linux / macOS / OpenWrt
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

```powershell
# Windows (PowerShell)
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

Khởi chạy máy chủ headless (không cần lớp vỏ desktop):

```bash
jeikcode --host 0.0.0.0 --port 4096 --token sk-your-secret-token
# hoặc tương đương:
jeikcode serve --host 0.0.0.0 --port 4096 --token sk-your-secret-token
```

Sau đó mở `http://<host>:4096/?token=sk-your-secret-token`.

---

## Desktop

<!-- >>> platforms:desktop -->
| Gói Desktop | Hệ điều hành | Kiến trúc | Định dạng |
| --- | --- | --- | --- |
| `windows-x64` | Windows | x64 | NSIS `.exe` |
| `macos-arm64` | macOS | ARM64 | `.dmg` / `.app` |
| `macos-x64` | macOS | x64 | `.dmg` / `.app` |
| `linux-x64` | Linux | x64 | `.deb` / `.AppImage` |
<!-- <<< platforms:desktop -->

Trình cài đặt desktop dành cho máy có giao diện đồ họa. Các thiết bị headless (box, NAS, bộ định tuyến, node CI) nên dùng trực tiếp tệp nhị phân CLI — lớp vỏ Tauri chỉ thêm phụ thuộc vào WebView hệ thống mà không cung cấp thêm khả năng headless nào.

---

## Nền tảng chủ động không phát hành

| Nền tảng | Trạng thái | Lý do |
| --- | --- | --- |
| HarmonyOS / OpenHarmony | Không được hỗ trợ | Đã gỡ hỗ trợ khỏi pipeline phát hành, trình cài đặt, trình cập nhật và gói bọc npm. |
| ARM 32-bit (`armv7l` / `armv8l`) | Chưa phát hành | Được theo dõi như một mục tiêu **hạn chế** trong tương lai: musl tĩnh `armv7` có thể biên dịch được nhưng chưa nằm trong manifest phát hành hiện tại. Trình cài đặt sẽ báo lỗi rõ ràng yêu cầu 64-bit thay vì tải nhầm tệp nhị phân. |
| x86 32-bit (`i386` / `i686`) | Không được hỗ trợ | Không có tập thiết bị phổ thông phù hợp đáng kể cho agent này. |
| MIPS / MIPSEL | Không được hỗ trợ | Nền tảng Rust tier-3 không có `std` biên dịch sẵn; không khả thi trong ngân sách phát hành. |
| Android 32-bit / Termux | Không được hỗ trợ | Không tạo gói phát hành cho Android; hãy dùng máy chủ Linux 64-bit thay thế. |

Cả trình cài đặt và `jeikcode upgrade` đều dừng an toàn trên các nền tảng này với thông báo lỗi dễ đọc — chúng không bao giờ tải thay thế nhị phân của kiến trúc khác.

---

## Những gì CI xác minh cho từng nền tảng

| Bản phát hành | Kiểm tra kiến trúc | Kiểm thử chạy thử (Runtime smoke) |
| --- | --- | --- |
| `linux-x64` | ELF `x86_64`, không có `PT_INTERP`, tĩnh | `--version` + `--host` + `/health` |
| `linux-arm64` | ELF `aarch64`, tĩnh, căn chỉnh `PT_LOAD` ≥ 16 KiB | `--version` + `--host` + `/health` dưới `qemu-aarch64` |
| `windows-x64` / `windows-arm64` | Mã máy PE `0x8664` / `0xAA64` | `--version` trực tiếp trên `windows-latest` (x64) |
| `darwin-x64` / `darwin-arm64` | Loại CPU Mach-O | `--version` trực tiếp trên runner macOS |
| Headless arm64 (mã nguồn) | Biên dịch gốc trên `ubuntu-24.04-arm` | `cargo test --workspace --lib` + `--version` + `--host` + `GET /health` |
| Trình cài đặt (arm64) | Dữ liệu mẫu manifest gốc `linux-arm64` | `scripts/test_installers.py` trên arm64 gốc |

> Kiểm thử chạy thử headless là tiêu chí nghiệm thu: một bản build chỉ biên dịch thành công không được xem là nền tảng được hỗ trợ.
