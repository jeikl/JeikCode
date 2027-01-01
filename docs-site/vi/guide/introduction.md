# JeikCode là gì?

Agent này thuộc về bạn.

JeikCode là một AI coding agent tối giản, tối ưu triệt để cho cache và tự do tùy biến, được xây dựng bằng Rust. Mọi prompt đều được tinh chỉnh để giữ ngữ cảnh gọn nhẹ, tận dụng cache mạnh mẽ và thể hiện ý định rõ ràng. Mọi công cụ đều được tác giả trau chuốt lặp đi lặp lại. Mọi tương tác và quyết định thiết kế đều xuất phát từ việc quan sát gần như mọi agent trên thị trường.

JeikCode hoạt động tốt với các mô hình thiên về gọi công cụ từ gọn nhẹ đến tiên phong, bao gồm Claude, Grok, DeepSeek và Step, cũng như các mô hình thiên về terminal như GPT và Mimo.

## Đa nền tảng & tối ưu bộ nhớ

JeikCode hỗ trợ Windows, Linux, macOS, OpenWrt, iStoreOS và hầu hết mọi nền tảng phổ biến. Khi chưa gắn máy chủ MCP nào, tiến trình backend khởi động lạnh chỉ tốn tối thiểu 20MB RAM. Ứng dụng chạy trên máy tính để bàn, TUI và web, thậm chí có thể chạy trên một bộ định tuyến 256MB thông thường, các đầu thu Amlogic, Raspberry Pi, thiết bị NAS và máy chủ cấu hình thấp. Truy cập từ xa hỗ trợ HTTP và HTTPS.

<ProductFigure
  src="/images/product/desktop-workspace.png?v=2"
  alt="Không gian làm việc desktop của JeikCode với các phiên làm việc, đồ thị mã nguồn và điều khiển Git"
  title="Không gian làm việc desktop"
  description="Các phiên làm việc, đồ thị mã nguồn, thao tác Git và trình chỉnh sửa cùng nằm trong một không gian làm việc."
/>

SSH gốc và chế độ Bot Team mạnh mẽ đang nằm trong lộ trình phát triển.

## Tối giản

Một AI agent không tự nhiên tốt hơn chỉ vì nó nhỏ hơn.

Nếu bạn từng xây dựng agent một cách nghiêm túc, bạn sẽ biết công việc thực sự nằm ở việc giảm bớt việc phát minh lại bánh xe, các chuỗi suy luận vô ích, lỗi công cụ, lỗi định dạng và các vấn đề tương thích cú pháp mà mã nguồn hoàn toàn có thể giải quyết. Mô hình nên tập trung vào chính bài toán, bởi đó mới là phần đắt giá nhất.

## Hiệu suất cache cao

Mọi yêu cầu của JeikCode đều tuân thủ hành vi của bốn giao thức AI lớn. Tỷ lệ trúng cache có thể đạt từ 99% trở lên, giúp giữ tốc độ phản hồi token đầu tiên và kiểm soát chi phí.

<ProductFigure
  src="/images/product/cache-hit-rate.png?v=2"
  alt="Bảng thống kê token và mức sử dụng cache của JeikCode"
  title="Tỷ lệ trúng cache và mức dùng token"
  description="Kiểm tra trực tiếp lượng sử dụng ngữ cảnh, đầu vào, cache và đầu ra ngay sau mỗi yêu cầu."
/>

## Tốc độ

Chúng tôi lấy cảm hứng từ CodeGraph, MCP đồ thị mã nguồn mã nguồn mở từng rất phổ biến. Tuy nhiên trong môi trường thực tế, nó không hiệu quả với chúng tôi: nó thiên về ký hiệu mã hơn là ngôn ngữ tự nhiên.

Vì vậy tác giả đã tạo ra CodeExplore, một công cụ đồ thị mã nguồn vector hóa cục bộ xoay quanh ý tưởng đó. Công cụ này giúp bạn tìm trực tiếp mã nghiệp vụ cốt lõi thông qua ngôn ngữ tự nhiên, với thiết kế ngữ cảnh công cụ cực kỳ tiết chế.

## Toàn quyền kiểm soát

Chúng tôi có sự tự do như Pi, nhưng tiết chế hơn sự tối giản của Pi.

Bạn có thể tùy chỉnh mọi prompt, công cụ, máy chủ MCP, Skill, quy tắc toàn cục và phạm vi dự án của JeikCode. Pi là một sản phẩm agent tốt, nhưng trải nghiệm suy luận của nó đôi khi gây khó khăn cho chính agent: thiết kế công cụ và ngữ cảnh quá tối giản biến một lệnh một bước thành năm bước loay hoay viết lại từ đầu, còn các lỗi trích dẫn không đáng có lại làm mất thêm thời gian.

<ProductFigureGrid
  :items="[
    {
      src: '/images/product/prompt-customization.png?v=2',
      alt: 'Cài đặt prompt và quy tắc của JeikCode',
      title: 'Prompt và quy tắc',
      description: 'Cấu hình quy tắc hệ thống, chiến lược thực thi và bọc prompt ở mức toàn cục hoặc theo từng workspace.',
    },
    {
      src: '/images/product/mcp-configuration.png?v=2',
      alt: 'Quản lý máy chủ MCP của JeikCode',
      title: 'Máy chủ MCP',
      description: 'Quản lý công cụ bên ngoài, tình trạng kết nối và phạm vi hoạt động tại một nơi.',
    },
    {
      src: '/images/product/context-compact.png?v=2',
      alt: 'Quản lý Skills của JeikCode',
      title: 'Skills',
      description: 'Biến tri thức chuyên ngành thành các quy trình tái sử dụng, kích hoạt khi cần.',
    },
  ]"
/>

## Tương tác

Mọi phím tắt và chi tiết thiết kế đều xuất phát từ chính những điểm gây khó chịu mà tác giả từng gặp.

Bạn có thể trả lời câu hỏi của agent bằng phím số, quay lại bằng Esc, gửi bằng Enter và dùng lịch sử lệnh lên/xuống như terminal. Trình chỉnh sửa cũng hỗ trợ xem trước kiểu VS Code với Ctrl+Shift+V.

Một khi đã quen dùng JeikCode, bạn sẽ dễ thấy khó chịu với thiết kế phím tắt của mọi agent khác.

<ProductFigure
  src="/images/product/tui-session.png?v=2"
  alt="Phiên terminal TUI của JeikCode"
  title="Terminal TUI"
  description="Lệnh, quá trình thực thi công cụ và lịch sử hội thoại cùng nằm trong một luồng thao tác ưu tiên bàn phím."
/>

## Mô hình và giao thức

JeikCode hỗ trợ gốc các giao thức OpenAI Chat Completions, OpenAI Responses, Anthropic Messages và Google Gemini, kết nối tới các mô hình như Claude, GPT, DeepSeek, Grok, Step và Mimo thông qua các giao thức đó.

## Lộ trình

- Hỗ trợ SSH gốc
- Chế độ Bot Team mạnh mẽ

## Bước tiếp theo

- [Cài đặt JeikCode](./installation)
- [Bắt đầu nhanh](./getting-started)
- [Cấu hình mô hình](./configuration)
