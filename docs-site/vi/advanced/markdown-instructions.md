# Chỉ dẫn dự án & Mẫu Prompt

JeikCode quản lý system prompt, quy tắc dự án, tùy chọn người dùng và bộ nhớ dài hạn ở các tầng tách biệt. Cấu hình toàn cục nằm tại `~/.jeikcode/`; cấu hình dự án nằm tại thư mục gốc workspace hoặc `.jeikcode/`. Mọi thay đổi được tự động nạp nóng.

## 1. Khối Prompt & Phạm vi

System prompt là các mô-đun Markdown thuần túy được nạp từ hai phạm vi:

- **Toàn cục**: `~/.jeikcode/prompts/*.md`
- **Workspace**: `<workspace>/.jeikcode/prompts/*.md`
- **Thứ tự và bật/tắt**: `order.json` trong mỗi thư mục lưu thứ tự mô-đun, trạng thái bật, vai trò và hành vi ở câu truy vấn đầu tiên của người dùng.

Các mô-đun mặc định gồm `System Rules.md`, `Command Execution.md` và `Explore Strategy.md`, cùng tài nguyên vùng người dùng tích hợp sẵn `Toolcall Batch.md` được chèn trước tin nhắn người dùng thực đầu tiên. `Environment` là thông tin runtime chỉ đọc tích hợp sẵn và không có tệp trên đĩa.

Trong **Cài đặt hệ thống → Prompts**, bạn có thể chuyển đổi giữa Toàn cục và Workspace, chỉnh sửa mô-đun, kéo để sắp xếp lại, bật hoặc tắt từng khối và xem trước `user-wrap` cùng đầu vào người dùng đầu tiên.

## 2. Chỉ dẫn dự án & Tùy chọn toàn cục

### Chỉ dẫn dự án

JeikCode chọn tệp khác rỗng đầu tiên từ thư mục gốc workspace theo thứ tự sau, khớp không phân biệt chữ hoa/thường:

1. `AGENTS.md`
2. `.jeikcode.md`
3. `JEIKCODE.md`
4. `CLAUDE.md`

Chỉ dẫn dự án được chèn dưới dạng `<project_instructions>` để quy định phong cách viết mã, quy tắc nhánh, ràng buộc kiến trúc và yêu cầu kiểm thử. Quy tắc dự án được ưu tiên cao hơn tùy chọn cá nhân toàn cục và quy tắc hệ thống mặc định.

### Tùy chọn cá nhân toàn cục

Các tùy chọn cá nhân dùng xuyên dự án nằm tại:

- `~/.jeikcode/preferences/AGENTS.md`
- `~/.jeikcode/preferences/JEIKCODE.md`

Các tệp cũ ở thư mục gốc sẽ tự động di chuyển vào `preferences/`. Tùy chọn toàn cục được chèn dưới dạng `<user_preferences>` và chỉ áp dụng khi không xung đột với quy tắc dự án.

### Ổn định Cache

Chỉ dẫn dự án, tùy chọn toàn cục và gói tri thức luôn ổn định xuyên suốt phiên làm việc. Quá trình nén ngữ cảnh không loại bỏ chúng, giúp bảo toàn tiền tố Prompt Caching.

## 3. Bộ bọc Prompt người dùng (`user-wrap.md`)

`user-wrap.md` tự động bọc mọi đầu vào người dùng gửi lên. Thứ tự phân giải là:

1. `<workspace>/.jeikcode/preferences/user-wrap.md`
2. `<workspace>/user-wrap.md`
3. `~/.jeikcode/preferences/user-wrap.md`

Mẫu bắt buộc phải chứa phần giữ chỗ <span v-pre><code>{{input}}</code></span>:

::: v-pre
```markdown
Propose an implementation for the following request:

{{input}}

Requirements:
1. Preserve backward compatibility;
2. Run relevant tests after changes;
3. Explain the result in English.
```
:::

Các thay đổi đã lưu được áp dụng cho đầu vào người dùng tiếp theo mà không cần khởi động lại.

## 4. Bộ nhớ dài hạn (`memory.md`)

Bộ nhớ lưu trữ các sự kiện kỹ thuật, registry riêng tư và sở thích cá nhân xuyên suốt các phiên:

- **Toàn cục**: `~/.jeikcode/preferences/memory.md`
- **Dự án**: `<workspace>/.jeikcode/preferences/memory.md`

Ghi nhanh từ terminal:

```text
/remember All API responses in this service must wrap in ApiResponse<T>
/remember -g Use Conventional Commits for every commit
```

Bộ nhớ được chèn như một tin nhắn `synthetic User` dưới sự bảo vệ của `sacred_floor` và vẫn khả dụng sau nhiều lượt hội thoại cũng như sau `/compact`.

## 5. Quản lý trực quan trong WebUI

**Cài đặt hệ thống → Prompts** cung cấp:

- Chuyển đổi phạm vi Toàn cục / Workspace;
- Chỉnh sửa, sắp xếp thứ tự và bật/tắt mô-đun Markdown;
- Xem trước `user-wrap` và đầu vào người dùng đầu tiên;
- Cảnh báo thay đổi chưa lưu và lưu bằng `Ctrl+S` / `Cmd+S`;
- Công tắc bật/tắt quy cách đồng tác giả GitHub.

Bạn vẫn có thể dùng `/init` trong terminal để tạo `AGENTS.md` cho dự án, hoặc chỉnh sửa trực tiếp các tệp Markdown.
