# CodeExplore

CodeExplore là một đổi mới cốt lõi tạo nên sự khác biệt của JeikCode so với các trợ lý lập trình AI thông thường. JeikCode tích hợp sẵn một công cụ đồ thị mã nguồn có trọng số, nhận biết thay đổi với chi phí cực thấp, hỗ trợ truy xuất ngữ nghĩa ngôn ngữ tự nhiên gốc bằng cả tiếng Trung và tiếng Anh.

Dù là lần theo các lời gọi hàm và định nghĩa kiểu xuyên tệp, hay điều hướng những yêu cầu mơ hồ được mô tả bằng ngôn ngữ tự nhiên pha lẫn thuật ngữ nghiệp vụ, CodeExplore đều dẫn đường chính xác cho Agent tới đúng vị trí triển khai.

---

## Hỗ trợ ngôn ngữ & hệ sinh thái

JeikCode hỗ trợ gốc việc phân tích AST và trích xuất cấu trúc liên kết cho các ngôn ngữ lập trình chủ đạo:

| Ngôn ngữ / Framework | Trình phân tích | Tính năng được hỗ trợ |
| :--- | :--- | :--- |
| **Rust** | Tree-Sitter Rust | Struct, enum, trait impl, ngữ cảnh mở rộng macro, phân cấp module |
| **TypeScript / JavaScript** | Tree-Sitter TS/JS | Class, hàm, arrow function, interface, export và import JSX/TSX |
| **Python** | Tree-Sitter Python | Class, hàm, decorator, module, tham chiếu động |
| **Go** | Tree-Sitter Go | Struct, interface, hàm, phương thức package, receiver |
| **Java** | Tree-Sitter Java | Class, phương thức, annotation, chuỗi kế thừa, triển khai interface |
| **C / C++** | Tree-Sitter C/CPP | Khai báo nguyên mẫu hàm, tham chiếu header, class, namespace |
| **C#** | Tree-Sitter C# | Class, namespace, property, phương thức async, pattern matching |
| **Vue** | Tree-Sitter Vue | `<script setup>` Composition API, ràng buộc template, phụ thuộc component |
| **PHP / Ruby** | Tree-Sitter PHP/Ruby | Cấu trúc OOP, hàm, mạng lưới kế thừa class |

---

## Hướng dẫn xây dựng & cấu hình chỉ mục

### 1. Lập chỉ mục tự động & Theo dõi thay đổi thời gian thực
Trong điều kiện bình thường bên trong một workspace dự án, **không cần lập chỉ mục thủ công**. Agent tự động khởi tạo chỉ mục khi cần; trong quá trình phát triển hàng ngày, engine theo dõi sự kiện lưu tệp và áp dụng các bản vá khác biệt tăng dần theo từng tệp (cập nhật 1~3ms) mà không cần xây dựng lại thủ công.

### 2. Thực hành tốt nhất cho đa repository
Nếu JeikCode được khởi chạy từ thư mục cha chứa nhiều repository độc lập:
- **Rất khuyến khích khởi chạy hoặc xây dựng chỉ mục bên trong từng thư mục dự án riêng lẻ**;
- Điều này giúp tránh xung đột ký hiệu chéo dự án và nhiễu lập chỉ mục không cần thiết;
- *Ngoại lệ*: Monorepo dùng chung một kiến trúc full-stack thống nhất (ví dụ `web/` và `server/` trong cùng một repository).

### 3. Xây dựng thủ công

Gõ `/init` trực tiếp vào khung soạn thảo WebUI để xây dựng đồ thị mã nguồn cho workspace hiện tại mà không cần chuyển sang terminal.

<ProductFigure
  src="/images/product/webui-init-code-graph.png"
  alt="Gõ /init trong WebUI để xây dựng đồ thị mã nguồn"
  title="Xây dựng từ WebUI"
  description="Chọn /init trong khung soạn thảo để tạo đồ thị mã nguồn cho dự án hiện tại."
/>

Bạn cũng có thể chạy lệnh CLI từ thư mục gốc dự án:

```bash
# Tạo chỉ mục ban đầu hoặc cập nhật tăng dần
jeikcode init

# Ép quét lại toàn bộ và dựng lại từ đầu (xóa bộ nhớ đệm trước đó)
jeikcode init --force
```

### 4. Tích hợp với công cụ `code_explore`
Trong quá trình thực thi tác vụ, mô hình truy vấn đồ thị mã nguồn bằng công cụ tích hợp `code_explore`:

```text
User: "Explain how user login JWT authentication and middleware interceptors work."
↓
Agent invokes: code_explore(path="src", query="user login JWT auth middleware")
↓
Code Graph:
1. Expands query via thesaurus to TokenValidator, verify_token, AuthMiddleware
2. Resolves call topology and extracts context code chunks
3. Aggregates upstream interceptor pipelines and downstream route handlers
↓
Agent returns exact execution timeline and file line references
```

Bạn có thể đặt các câu hỏi nghiệp vụ hoặc kiến trúc ở mức tổng quát mà không cần biết trước tên tệp hay chữ ký ký hiệu chính xác.

---

## Hệ thống bỏ qua của đồ thị mã: .gitignore và .codegraphignore

Để đảm bảo chỉ mục đồ thị mã duy trì tỷ lệ tín hiệu trên nhiễu tối đa và tốc độ truy xuất dưới một mili-giây, engine lập chỉ mục hoạt động với cơ chế lọc và bỏ qua nghiêm ngặt, hỗ trợ **căn chỉnh tự động theo .gitignore**, **tách biệt tùy chỉnh độc lập** và **quy tắc mặc định cứng**.

### 1. Ràng buộc mặc định theo `.gitignore`
Trong các repository Git chuẩn, trình thu thập của đồ thị mã (vận hành trên pipeline `git ls-files` thông lượng cao) **tuân thủ nghiêm ngặt các quy tắc `.gitignore` của repository theo mặc định**. Các thư viện phụ thuộc ngoài (`node_modules/`, `target/`), sản phẩm build, bộ nhớ đệm tạm và tệp cấu hình cục bộ được tự động bỏ qua và không bao giờ làm ô nhiễm đồ thị.

### 2. Tách biệt sâu: `.codegraphignore` chuyên biệt
Trong codebase doanh nghiệp và quy trình nhóm, lập trình viên thường gặp tình huống **một số tệp bắt buộc phải được commit và theo dõi trong Git, nhưng tuyệt đối không nên được phân tích hay lập chỉ mục bởi đồ thị mã**:
- Tập dữ liệu kiểm thử khổng lồ (Mock JSON, fixture cơ sở dữ liệu, script nạp SQL hàng loạt);
- Thư viện vendor nhúng sẵn trong cây mã và gói UMD đã thu gọn (ví dụ các thư viện UI đóng gói);
- Mã sinh tự động theo giao thức (đầu ra Protobuf, ánh xạ thực thể ORM đồ sộ);
- Tài nguyên nhị phân tĩnh hoặc tệp mẫu đóng gói sẵn.

Đưa chúng vào `.gitignore` sẽ khiến Git ngừng theo dõi mã cần thiết. **JeikCode tách biệt hoàn toàn việc lập chỉ mục đồ thị mã khỏi quy tắc bỏ qua của Git thông qua `.codegraphignore`**:
- **Cơ chế cốt lõi**: **Bất kỳ tệp hoặc mẫu nào được khai báo trong `.codegraphignore` đều bị trình lập chỉ mục đồ thị mã bỏ qua, ngay cả khi đang được Git theo dõi và commit!**
- **Chuẩn cú pháp**: Tương thích hoàn toàn với cú pháp Glob và GitIgnore chuẩn (hỗ trợ ký tự đại diện `*`, neo thư mục `/` và mẫu phủ định `!`).

#### Vị trí cấu hình
Bạn có thể đặt `.codegraphignore` tại bất kỳ vị trí nào sau đây (tự động kế thừa tầng từ dự án cục bộ lên phạm vi toàn cục):
1. **Thư mục gốc Workspace (Khuyên dùng)**: `<workspace>/.codegraphignore` (áp dụng cho dự án hiện tại)
2. **Thư mục ẩn của dự án**: `<workspace>/.jeikcode/.codegraphignore`
3. **Cấu hình người dùng toàn cục**: `~/.jeikcode/.codegraphignore` (áp dụng toàn cục cho mọi dự án cục bộ)

#### Mẫu ví dụ
Tạo hoặc chỉnh sửa `.codegraphignore` và chỉ định các mẫu cần loại trừ khỏi quá trình phân tích đồ thị mã:

```sh
# ==============================================================================
# .codegraphignore — Quy tắc bỏ qua cho Đồ thị mã & Chỉ mục ký hiệu
# ==============================================================================
# Bất kể tệp có được theo dõi trong Git hay không, các mục khớp đều bị loại khỏi CodeGraph.

# 1. Tài nguyên sinh tự động & đã thu gọn (minified)
*.generated.*
*.g.cs
*.designer.cs
*.min.js
*.min.css
*.bundle.js
*.map
element-ui/
element-plus/

# 2. Phụ thuộc Frontend & Bộ nhớ đệm build
node_modules/
dist/
.output/
.next/
.nuxt/
.turbo/
.cache/
coverage/
*.tsbuildinfo

# 3. Môi trường ảo Python & Bytecode
__pycache__/
*.py[cod]
.venv/
venv/
.pytest_cache/

# 4. Sản phẩm build Java / JVM
.gradle/
*.class
*.jar
*.war

# 5. Đích build Rust
target/
*.rlib

# 6. Tệp nhị phân C / C++ / Native & dữ liệu ký hiệu
cmake-build-*/
*.o
*.obj
*.so
*.dll
*.exe
*.pdb

# 7. Đầu ra C# / .NET (chỉ thư mục cấu hình MSBuild; thư mục tên bin có thể là mã nguồn)
**/bin/[Dd]ebug/
**/bin/[Rr]elease/
obj/
TestResults/

# 8. Vendor trong cây mã của Go / PHP
vendor/

# 9. IDE & Siêu dữ liệu hệ điều hành
.git/
.idea/
.vscode/
.DS_Store
Thumbs.db
*.log
```

> **Nạp nóng**: Thay đổi đối với `.codegraphignore` có hiệu lực ngay ở lần dựng lại chỉ mục kế tiếp (hoặc bất cứ khi nào thao tác lưu tệp kích hoạt theo dõi tăng dần, hoặc qua `jeikcode init --force`).

### 3. Cơ chế bảo vệ tích hợp sẵn
Ngay cả trong các dự án thiếu `.gitignore` hoặc `.codegraphignore`, engine JeikCode vẫn áp dụng các bộ lọc phòng vệ mặc định:
- **Danh sách bỏ qua thư mục (`SKIP_DIR_NAMES`)**: Tự động loại bỏ `node_modules`, `target`, `obj`, `dist`, `build`, `.venv`, `vendor`, `coverage` và các thư mục build/phụ thuộc khác. Thư mục tên `bin` được giữ lại (`src/bin` của Rust, `bin/` của Ruby và npm là mã nguồn); `bin/Debug` và `bin/Release` vẫn bị loại bỏ;
- **Nhận diện tệp sinh tự động (`is_generated_source`)**: Bỏ qua `*.designer.cs`, `*.g.cs`, `*.AssemblyAttributes.cs`, `*.min.js`, `*.bundle.js`, `*.map` và các tệp sinh tự động hoặc thu gọn tương tự. Tệp viết tay `Properties/AssemblyInfo.cs` vẫn được giữ trong chỉ mục;
- **Bộ chặn gói web thu gọn (`is_minified_web_bundle`)**: Phát hiện các tệp JS/CSS nén dày đặc (>32KB nhưng <4 dòng mới trong 4KB đầu tiên) để ngăn Tree-Sitter làm phình to AST;
- **Giới hạn kích thước mỗi tệp (`max_index_file_bytes`)**: Trần 256KB cho script/style web và 768KB cho mã nguồn thông thường.
