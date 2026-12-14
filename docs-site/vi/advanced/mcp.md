# Model Context Protocol

JeikCode hỗ trợ gốc **Model Context Protocol (MCP)**, cho phép kết nối cơ sở dữ liệu ngoài, API bên thứ ba, tự động hóa trình duyệt, hệ thống tệp và các công cụ khác vào agent.

## 1. Vị trí cấu hình & Phạm vi

Cấu hình MCP gồm hai lớp:

- **Toàn cục**: `$JEIKCODE_HOME/mcp.json`, mặc định là `~/.jeikcode/mcp.json`;
- **Workspace**: `<workspace>/.jeikcode/mcp.json` nếu tồn tại, nếu không sẽ dùng `<workspace>/.mcp.json`.

Cấu hình workspace phù hợp để chia sẻ qua Git; cấu hình toàn cục dành cho các công cụ và dịch vụ cá nhân. Định nghĩa ở workspace ghi đè định nghĩa trùng tên ở toàn cục, trong khi trạng thái tắt được gộp qua cả hai lớp.

Hãy dùng **Cài đặt hệ thống → MCP & Skills** và chuyển giữa **Toàn cục / Workspace** để quản lý từng lớp. Chế độ xem toàn cục không trộn lẫn các phần ghi đè của workspace.

## 2. Quản lý & Trạng thái trên WebUI

**Cài đặt hệ thống → MCP & Skills** cung cấp:

- Chuyển đổi phạm vi Toàn cục / Workspace;
- Chỉnh sửa theo biểu mẫu và theo JSON;
- Điều khiển bật, tắt, tin cậy và kết nối lại;
- Kiểm tra trạng thái kết nối và danh mục công cụ;
- Nạp nóng sau khi lưu mà không cần khởi động lại JeikCode.

Bảng **MCP** ở thanh bên rất hữu ích để kiểm tra nhanh trạng thái Running / Failed / Blocked. Cấu hình dự án từ một repository chưa được tin cậy sẽ bị chặn; hãy cấp tin cậy trong Cài đặt hoặc chạy `/mcp trust` trong terminal.

## 3. Thiết lập nhanh qua CLI

```bash
# Thêm vào workspace hiện tại: ưu tiên .jeikcode/mcp.json, nếu chưa có thì dùng .mcp.json
jeikcode mcp add playwright npx @playwright/mcp@latest

# Thêm vào ~/.jeikcode/mcp.json toàn cục
jeikcode mcp add playwright npx -y @playwright/mcp@latest --global

# Chỉ định một workspace cụ thể
jeikcode mcp add playwright npx @playwright/mcp@latest -C /path/to/repo

# MCP từ xa chính thức của GitHub
jeikcode mcp add-github-oauth github --global
jeikcode mcp login github
```

Các lệnh thông dụng:

```bash
jeikcode mcp list
jeikcode mcp reload
jeikcode mcp trust
```

## 4. Các chế độ vòng đời `scope`

`scope` kiểm soát ranh giới kết nối và tiến trình:

```json
{
  "mcpServers": {
    "playwright": {
      "command": "npx",
      "args": ["-y", "@playwright/mcp@latest"],
      "scope": "session"
    },
    "filesystem": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-filesystem", "/workspace"],
      "scope": "project"
    },
    "shared-search": {
      "url": "https://mcp.example.com/mcp",
      "scope": "global"
    }
  }
}
```

- **`project` (mặc định)**: các phiên tiền cảnh, phiên nền và terminal trong cùng một workspace dùng chung kết nối thông qua nhóm kết nối dự án.
- **`session`**: mỗi phiên có một kênh truyền tải và tiến trình độc lập, phù hợp cho trạng thái đăng nhập trình duyệt, công cụ thiết kế và các dịch vụ có trạng thái khác.
- **`global`**: được khai báo trong cấu hình toàn cục và dùng chung giữa các workspace, phù hợp cho các công cụ công khai phi trạng thái.

## 5. Vòng đời tiến trình & Xử lý đồng thời

Sau khi một phiên ở trạng thái rảnh quá `[mcp.session] idle_ttl_secs` (mặc định 600 giây), JeikCode sẽ đóng các tiến trình MCP phạm vi phiên và khởi động lại chúng ở lần gọi kế tiếp. Xóa phiên hoặc thoát JeikCode sẽ dọn dẹp toàn bộ tiến trình MCP.

Mỗi máy chủ có thể giới hạn số lời gọi đồng thời bằng `maxConcurrentCalls`, mặc định là `8` và nhận giá trị `1–64`. Hãy đặt `1` cho dịch vụ có trạng thái và giữ mặc định cho các truy vấn phi trạng thái.
