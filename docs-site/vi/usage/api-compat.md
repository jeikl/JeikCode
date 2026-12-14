# Endpoint tương thích API (OpenAI, Anthropic)

Khi khởi chạy với `jeikcode --host` hoặc `jeikcode serve`, JeikCode mở các endpoint HTTP chuẩn tương thích LLM trên cùng cổng với WebUI. Các client bên thứ ba, plugin IDE, công cụ dịch thuật và agent tự động hóa có thể kết nối bằng SDK sẵn có của họ.

Các endpoint này **không phải là proxy phi trạng thái**. JeikCode là một backend agent có trạng thái: prompt, lịch sử hội thoại, công cụ, danh sách kiểm tra, nén ngữ cảnh và dàn ý đều nằm trên máy chủ. Một yêu cầu được xử lý giống như người dùng nhập vào khung soạn thảo của WebUI và nhấn Gửi. Chỉ tin nhắn người dùng mới nhất được tiếp nhận; backend quản lý toàn bộ phần còn lại.

---

## 1. Các endpoint được hỗ trợ

| Phương thức | Đường dẫn | Giao thức & Mô tả |
| :--- | :--- | :--- |
| `POST` | `/v1/chat/completions` | Giao thức tương thích **OpenAI Chat Completions** (SSE streaming, khối tư duy, gọi công cụ) |
| `POST` | `/v1/responses` | Giao thức tương thích **OpenAI Responses** |
| `POST` | `/v1/messages` | Giao thức **Anthropic Claude Messages** |
| `GET` | `/v1/models` | Liệt kê tất cả mô hình đã gắn (ID có định dạng `account/model`) |
| `GET` | `/v1/anthropic/models` | Danh sách mô hình theo dạng Anthropic (cùng ID `account/model`) |
| `GET` | `/v1/models/{id}` | Truy xuất một mô hình (an toàn với dấu gạch chéo) |
| `GET` | `/v1/sessions` | Liệt kê các phiên JeikCode; lọc bằng `?user=<session-key>` |
| `GET` | `/v1/sessions/{id}` | Đọc một phiên theo UUID, tiền tố hoặc khóa `user` chính xác |

Ba endpoint trò chuyện chấp nhận định dạng truyền tải gốc của chúng và trả về cấu trúc phản hồi/SSE gốc tương ứng. Siêu dữ liệu riêng của JeikCode mang tính bổ sung và nằm dưới đối tượng `jeikcode`, nên các trình phân tích SDK chuẩn có thể bỏ qua an toàn.

---

## 2. Xác thực

Truyền bearer token đã cấu hình khi khởi động:

```http
Authorization: Bearer <your-token>
```

Chỉ bỏ qua header này khi daemon được khởi chạy với `--no-token`.

---

## 3. Ngữ nghĩa hội thoại

### 3.1 Chỉ tin nhắn người dùng mới nhất được tiếp nhận

Backend nắm giữ lịch sử hội thoại. Đối với mỗi yêu cầu:

- Chỉ **tin nhắn `role=user` cuối cùng** được dùng làm lượt mới.
- Các tin nhắn `user` / `assistant` / `tool` trước đó, bao gồm cả phần tiền điền trợ lý ở cuối, đều bị bỏ qua.
- Hãy gửi tin nhắn người dùng mới ở vị trí cuối cùng khi có thể; dòng assistant/tool ở cuối sẽ bị bỏ qua thay vì phát lại.
- Tin nhắn `system` / `developer` từ client và trường `instructions` của OpenAI Responses đều bị bỏ qua. Prompt hệ thống của backend, quy tắc dự án (`AGENTS.md`), bộ nhớ, skills, công cụ MCP và bảng thuật ngữ là các nguồn chỉ dẫn duy nhất.
- Chỉ gửi tin nhắn người dùng mới ở cuối yêu cầu. Không phát lại toàn bộ cuộc hội thoại.

Đây là thiết kế có chủ đích: nó tuân theo cùng hợp đồng với một giao diện mỏng gửi một tin nhắn tới WebUI. Điều này cũng có nghĩa là lịch sử phía client không thể bù cho một phiên bị thiếu phía máy chủ — nếu bạn bỏ trống `user`, mỗi yêu cầu sẽ là một phiên mới.

### 3.2 `user` là khóa phiên

`user` là khóa phiên bền vững, không chỉ là định danh theo dõi lạm dụng:

```json
{
  "model": "account/model",
  "user": "alice_chat_1",
  "messages": [{ "role": "user", "content": "Analyze this repository" }]
}
```

- Cùng giá trị `user`: tiếp tục cùng phiên JeikCode.
- Giá trị `user` khác: tạo một phiên khác.
- Bỏ trống hoặc không có `user`: một khóa tạm thời `api-<uuid>` được tạo riêng cho yêu cầu đó. Các yêu cầu ẩn danh không bao giờ dùng chung một phiên toàn cục.

Máy chủ lưu khóa này dưới dạng `protocol_key` bất biến đi kèm phiên, nên việc đổi tên phiên trong WebUI không làm hỏng khả năng tiếp tục qua API. Phản hồi luôn bao gồm danh tính đã phân giải:

```json
{
  "jeikcode": {
    "session_id": "6fe6640f-d69d-49cc-b581-d3e559d03753",
    "user": "alice_chat_1"
  }
}
```

Các client không thể đặt `user` có thể đọc `jeikcode.session_id` để chẩn đoán, nhưng hợp đồng tiếp tục phiên được hỗ trợ chính thức là khóa `user`. Không cần header tùy chỉnh hay trường bổ sung nào.

### 3.3 Chế độ Tự động, không có hộp thoại phê duyệt

Mọi lượt `/v1/*` đều bị ép sang chế độ phê duyệt **Auto**:

- Không có `permission_request` và không có hộp thoại phê duyệt tương tác.
- Không có hộp thoại `user_input_request`.
- Công tắc chế độ toàn cục của WebUI (Plan / Build / Accept Edits) không ảnh hưởng tới lượt gọi API.
- Khi mô hình gọi `request_user_input`, câu hỏi được trả về dưới dạng văn bản cuối cùng của trợ lý và lời gọi công cụ bị từ chối để mô hình chờ tin nhắn người dùng tiếp theo. Client API trả lời bằng cách gửi tin nhắn người dùng tiếp theo.

Đây là chế độ "mô hình hỏi bằng văn bản thuần". Một yêu cầu không bao giờ bị treo chờ tương tác trình duyệt.

### 3.4 Yêu cầu thứ hai khi một lượt đang chạy sẽ ngắt chiếm quyền

Các endpoint này dùng ngữ nghĩa yêu cầu mới nhất thắng:

- Yêu cầu thứ hai có cùng `user` trong khi lượt đầu đang chạy sẽ dừng lượt đầu.
- Máy chủ chờ lượt đầu ghi xong snapshot/hiển thị, rồi bắt đầu lượt mới.
- Cơ chế này tương đương với luồng **Stop + Send** trong WebUI (nhánh `promote` của nút "Send now" trên thẻ điều hướng đang xếp hàng), không phải `/chat/steer`.
- Thời gian chờ tối đa là 60 giây. Nếu lượt cũ không thể giải phóng kịp thời, yêu cầu sẽ trả về HTTP 409 `session_busy`.

Điều hướng giữa lượt thực sự là tính năng tương tác có trạng thái và không thể biểu diễn trong một lời gọi một-yêu-cầu/một-phản-hồi kiểu OpenAI/Anthropic. Các client muốn gửi hai tin nhắn trong cùng một lượt nên dùng WebUI hoặc một kênh điều hướng chuyên biệt trong tương lai.

### 3.5 Mô hình và công cụ

- `model` được phân giải lại trên mỗi yêu cầu. Các ID `account/model` từ `/v1/models` được chấp nhận, cũng như tên mô hình wire trần và khóa danh mục cũ. Phản hồi luôn trả về ID `account/model` chuẩn.
- Công cụ backend của JeikCode chạy trên máy chủ; các lời gọi công cụ được stream về theo đúng định dạng gốc của giao thức.
- Định nghĩa công cụ do client gửi lên và lịch sử `role=tool` không được sử dụng. Nếu agent của bạn kỳ vọng vòng lặp công cụ phía client, endpoint này không phải nhà cung cấp mô hình phi trạng thái — hãy dùng WebUI hoặc tích hợp agent chuyên dụng.
- Hình ảnh trong tin nhắn người dùng mới nhất được chuyển tới mô hình đã chọn (hoặc bộ tiền xử lý thị giác đã cấu hình khi mô hình chỉ hỗ trợ văn bản).

### 3.6 Streaming và non-streaming

- `stream: true` trả về các đoạn SSE gốc (`/v1/chat/completions`, `/v1/responses`) hoặc các sự kiện SSE của Anthropic.
- `stream: false` trả về một phản hồi JSON duy nhất. Bộ thu thập non-stream trả về câu trả lời cuối cùng hướng tới người dùng, kèm cơ chế dự phòng Todo-guard: nếu lượt kết thúc bằng công cụ todo sau một câu trả lời đầy đủ, câu trả lời trước công cụ sẽ được chọn thay cho lời kết ngắn.
- Đóng kết nối HTTP sẽ hủy lượt đang sở hữu kết nối đó, nên việc client quá thời gian chờ sẽ không tiếp tục đốt token.

---

## 4. Ví dụ

### 4.1 OpenAI Chat Completions

```bash
curl -X POST http://127.0.0.1:13457/v1/chat/completions \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer your-token" \
  -d '{
    "model": "deepseek/flash",
    "user": "alice_chat_1",
    "messages": [
      {"role": "user", "content": "Analyze the architecture of this codebase"}
    ],
    "stream": true
  }'
```

Tiếp tục cùng cuộc hội thoại bằng cách gửi tin nhắn kế tiếp với cùng `user` và chỉ kèm tin nhắn người dùng mới:

```bash
curl -X POST http://127.0.0.1:13457/v1/chat/completions \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer your-token" \
  -d '{
    "model": "deepseek/flash",
    "user": "alice_chat_1",
    "messages": [
      {"role": "user", "content": "Now focus on the daemon session admission path"}
    ],
    "stream": true
  }'
```

### 4.2 OpenAI Responses

```bash
curl -X POST http://127.0.0.1:13457/v1/responses \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer your-token" \
  -d '{
    "model": "deepseek/flash",
    "user": "alice_responses_1",
    "input": "Summarize the likely failure modes of this change",
    "stream": true
  }'
```

`input` có thể là một chuỗi hoặc mảng các mục `message` / `input_text`; `input_image` được chấp nhận cho lượt người dùng mới nhất. `instructions` được chấp nhận ở mức giao thức truyền nhưng bị bỏ qua vì prompt phía backend có quyền quyết định cao nhất.

### 4.3 Anthropic Messages

```bash
curl -X POST http://127.0.0.1:13457/v1/messages \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer your-token" \
  -d '{
    "model": "deepseek/flash",
    "user": "alice_anthropic_1",
    "max_tokens": 4096,
    "messages": [
      {"role": "user", "content": "Explain the session outline pipeline"}
    ],
    "stream": true
  }'
```

Trường `system` của Anthropic cũng được chấp nhận nhưng bị bỏ qua vì cùng lý do.

### 4.4 Liệt kê mô hình và phiên làm việc

```bash
curl http://127.0.0.1:13457/v1/models \
  -H "Authorization: Bearer your-token"

curl "http://127.0.0.1:13457/v1/sessions?user=alice_chat_1" \
  -H "Authorization: Bearer your-token"
```

---

## 5. Ghi chú tương thích

| Hành vi | Quy ước hợp đồng |
| :--- | :--- |
| Định dạng truyền tải | Định dạng gốc OpenAI Chat Completions, OpenAI Responses và Anthropic Messages |
| Lịch sử hội thoại | Do máy chủ sở hữu; bỏ qua lịch sử phía client |
| Prompt hệ thống của client | Bị bỏ qua |
| Công cụ / kết quả công cụ của client | Không sử dụng; chạy công cụ backend của JeikCode thay thế |
| Danh tính phiên | Khóa `user`; cùng khóa sẽ tiếp tục phiên, khác khóa sẽ tạo phiên mới |
| Thiếu `user` | Khóa tạm thời `api-<uuid>`; không dùng chung phiên toàn cục |
| Chế độ phê duyệt | Ép Auto; không có hộp thoại cấp quyền hay nhập liệu người dùng |
| Yêu cầu thứ hai khi đang chạy | Ngắt chiếm quyền (dừng + lượt mới), không điều hướng giữa chừng |
| Câu trả lời cuối non-stream | Câu trả lời thực chất cuối cùng, kèm dự phòng Todo-guard |
| Mất kết nối | Hủy lượt đang chạy tương ứng |

Nếu một client có vẻ như "quên" cuộc hội thoại, hãy kiểm tra xem nó có gửi cùng một khóa `user` ở mỗi yêu cầu hay không và đảm bảo nó không kỳ vọng lịch sử `messages` của chính mình sẽ được phát lại. Khi bỏ trống `user`, mỗi yêu cầu cố ý là một phiên mới hoàn toàn.

---

## 6. Xử lý sự cố

- **Câu trả lời bỏ qua system prompt của client.** Hành vi đúng: prompt của backend là nguồn thẩm quyền duy nhất.
- **Mô hình không thấy các tin nhắn trước đó của client.** Hành vi đúng: chỉ tin nhắn người dùng mới nhất được tiếp nhận. Hãy tiếp tục phiên bằng cách dùng lại `user`.
- **WebUI hiển thị phiên khác với kỳ vọng.** Kiểm tra `jeikcode.session_id` và `user` trong phản hồi; phiên có thể đã được tạo dưới khóa `api-<uuid>` do thiếu `user`.
- **Yêu cầu trả về 409 `session_busy`.** Lượt trước chưa giải phóng kịp trong 60 giây. Hãy dừng nó từ WebUI hoặc thử lại sau khi lượt hiện tại kết thúc.
- **Vòng lặp công cụ phía client bị treo.** Endpoint không nhận kết quả công cụ từ client. Hãy dùng công cụ phía máy chủ hoặc một client agent chuyên dụng.
