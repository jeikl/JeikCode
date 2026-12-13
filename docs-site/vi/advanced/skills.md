# Hệ sinh thái Agent Skills

JeikCode hỗ trợ Agent Skills dạng mô-đun. Một skill đóng gói các quy tắc chuyên ngành, quy trình làm việc, quy ước API và mẫu prompt thành một đơn vị có thể tái sử dụng mà mô hình có thể nạp khi cần hoặc người dùng có thể chèn trực tiếp.

## 1. Agent Skill là gì?

Skill là một thư mục độc lập chứa **đặc tả kích hoạt, hướng dẫn sử dụng và mẫu quy trình làm việc**. Mô hình tự khớp skill với tác vụ, trong khi người dùng có thể gọi chúng từ khung soạn thảo hoặc menu lệnh gạch chéo.

## 2. Thư mục Skill & Thứ tự ưu tiên

JeikCode quét các thư mục sau theo thứ tự ưu tiên từ thấp đến cao:

### Toàn cục

1. `~/.claude/skills`
2. `~/.agents/skills`
3. `~/.skills`
4. `~/.jeikcode/skills` (hoặc thư mục được cấu hình qua `JEIKCODE_HOME`)

### Workspace

1. `<workspace>/.claude/skills`
2. `<workspace>/.agents/skills`
3. `<workspace>/.skills`
4. `<workspace>/skills`
5. `<workspace>/.jeikcode/skills`

Skill trùng tên xuất hiện sau sẽ ghi đè skill trước đó, vì vậy `.jeikcode/skills` của workspace có mức ưu tiên cao nhất. Tệp đầu vào có thể là `SKILL.md` hoặc `skill.md`, không phân biệt chữ hoa/thường.

Lệnh gạch chéo tùy chỉnh không phải là Skill. Các tệp trong `~/.jeikcode/commands/`, `<workspace>/.jeikcode/commands/`, `.claude/commands/` và `.agents/commands/` chỉ là các mẫu do người dùng gọi trực tiếp.

## 3. Quản lý trực quan trong WebUI

Mở **Cài đặt hệ thống → MCP & Skills → Skills** để:

- Chuyển đổi giữa phạm vi Toàn cục và Workspace;
- Tạo, chỉnh sửa, nhập và xóa các skill cục bộ;
- Kiểm tra nguồn gốc và mô tả của skill;
- Bật hoặc tắt từng skill;
- Nạp nóng thay đổi ngay sau khi lưu.

Bảng **Skills** ở thanh bên hỗ trợ duyệt nhanh và bật/tắt. Menu `+` trong khung soạn thảo chèn `/<skill-name>`. Trong terminal, dùng `/skills` để liệt kê các skill đang kích hoạt hoặc `/reload` để nạp lại chúng.

## 4. Trạng thái tắt

Trạng thái tắt của skill được lưu tại:

- **Toàn cục**: `$JEIKCODE_HOME/skills/disabled.json`
- **Dự án**: `<workspace>/.jeikcode/skills/disabled.json`

Một skill trùng tên sẽ không khả dụng nếu bị tắt ở bất kỳ phạm vi nào. Xóa mục tương ứng để bật lại.

## 5. Định dạng `SKILL.md`

Mỗi skill là một thư mục tự chứa có YAML Frontmatter ở đầu tệp chính:

```markdown
---
name: code-review-expert
description: Deep security and performance audit for null pointers, concurrency races, and resource leaks.
---

# Code Review Expert Guide

Act as a principal engineer and review the provided code:

1. Concurrency: lock granularity, deadlocks, and shared state;
2. Resource lifecycle: files, connections, and streams;
3. Security: SQL injection, deserialization, and plaintext credentials;
4. Performance: repeated cloning and accidental O(N²) loops.

## Output Requirements
- Lead with the highest-severity findings;
- Include line numbers, fixes, and before/after diffs.
```

## 6. Cấu trúc phân tầng & Nạp lại tức thì

Các skill phức tạp nên tách tài liệu tham chiếu và script vào các thư mục con để tránh nạp quá nhiều ngữ cảnh ngay khi khởi động nguội:

```text
.skills/my-feature-expert/
├── SKILL.md
├── references/
│   └── api-spec.md
└── scripts/
    └── verify.sh
```

Nội dung chính của skill được nạp nguyên văn thông qua `use_skill`; `$ARGUMENTS`, `$N`, `${SKILL_DIR}` và `` !`cmd` `` không được bung rộng ở tầng skill. Các mẫu lệnh tùy chỉnh mới bung các phần giữ chỗ này trước khi gửi.

Khi lưu một skill, trang cài đặt WebUI hoặc lệnh `/reload` sẽ nạp lại ngay lập tức. Skill mới sẵn sàng ngay ở lượt tiếp theo mà không cần khởi động lại tiến trình.
