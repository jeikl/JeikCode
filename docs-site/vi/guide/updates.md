# Cập nhật và Gỡ cài đặt

Ứng dụng desktop, trình duyệt mở từ máy khác và CLI headless đều hỗ trợ cập nhật và khôi phục nhiều phiên bản. Windows, macOS và Linux sử dụng cùng một bộ lệnh. Lời nhắc tuân theo ngôn ngữ giao diện của JeikCode (Tiếng Trung giản thể, Tiếng Anh và Tiếng Việt).

## Desktop và WebUI

Mở bảng cập nhật ở góc trên bên phải, chọn **Stable** hoặc **Preview**, đọc ghi chú phát hành rồi cài đặt. Ứng dụng desktop cũng cung cấp hai chế độ cập nhật:

- **Cập nhật nóng lõi nhanh**: chỉ thay thế dịch vụ lõi và giao diện UI;
- **Cập nhật Desktop đầy đủ**: tải xuống và cài đặt gói desktop hoàn chỉnh, cập nhật cả lớp vỏ và lõi.

Khi cập nhật hoàn tất, trang sẽ tự tải lại. Điện thoại, máy tính khác hoặc bất kỳ trình duyệt nào kết nối tới cùng dịch vụ đều cập nhật và khôi phục theo cách tương tự.

### Nguồn tải, lưu mirror và dừng cập nhật

- **Chọn nguồn tải và đo độ trễ**: Chuyển đổi giữa **Toàn cầu** và **Trung Quốc đại lục** ngay trong hộp thoại cập nhật để đo tốc độ và chọn từ các mirror tích hợp (`https://v4.gh-proxy.org` ưu tiên, `https://gh-proxy.org`, `https://v6.gh-proxy.org`, `https://g.blfrp.cn`) hoặc thêm URL mirror tùy chỉnh.
- **Tách biệt kiểm tra phiên bản và tải gói**: Kiểm tra phiên bản và ghi chú phát hành vẫn dùng `https://jeikcode.top/api/releases`, trong khi việc tải manifest và bộ cài ưu tiên mirror đã chọn và tự động dự phòng về GitHub khi cần.
- **Dừng cập nhật**: Nếu quá trình tải bị chậm hoặc treo ở 0%, hãy nhấn **Dừng cập nhật** để hủy truyền tải ngay lập tức, dọn tệp tạm chưa hoàn chỉnh và mở lại lựa chọn nguồn tải.
- **Tự động lưu khi cài qua mirror**: Khi cài đặt với `-Mirror`, `--mirror` hoặc `JEIKCODE_MIRROR`, trình cài đặt tự ghi `update_region`, `update_mirror` và `update_custom_mirrors` vào đầu `~/.jeikcode/config.toml` để WebUI, Desktop, TUI (`/update`) và CLI (`up`, `down`, `update`) dùng chung.

## Dòng lệnh

Chạy các lệnh sau trên máy chủ headless. Không cần cửa sổ desktop. Thêm `-y` để áp dụng thay đổi cấu hình mà không cần hỏi xác nhận.

### Liệt kê các phiên bản đã phát hành

```bash
jeikcode list
jeikcode list main
jeikcode list beta
```

`list` và `list main` hiển thị các bản phát hành ổn định. `list beta` hiển thị các bản xem trước. Dòng mới nhất được đánh dấu `latest`. Phiên bản bạn đang chạy được đánh dấu `current`.

### Nâng lên phiên bản mới hơn

```bash
jeikcode up
jeikcode up main
jeikcode up main vX.Y.Z
jeikcode up beta
jeikcode up beta vX.Y.Z-beta.N
jeikcode upgrade --beta -y
```

`up`, `update` và `upgrade` là cùng một lệnh. Nếu không chỉ định kênh, lệnh sẽ cài bản phát hành ổn định mới nhất. `up main` cài bản ổn định mới nhất; thêm phiên bản phía sau để cài đúng bản ổn định đó. `up beta` cài bản xem trước mới nhất; thêm phiên bản phía sau để cài đúng bản xem trước đó. `--main` và `--beta` cũng hoạt động sau `upgrade`.

Nếu phiên bản đích không mới hơn phiên bản đang chạy, lệnh sẽ nhắc bạn dùng `down`.

### Cài đặt phiên bản cụ thể hoặc cũ hơn

```bash
jeikcode down main vX.Y.Z
jeikcode down beta vX.Y.Z-beta.N
```

`down` và `downgrade` là cùng một lệnh. Bắt buộc phải truyền cả kênh và phiên bản.

### Quay lại tệp nhị phân trước đó trên đĩa

```bash
jeikcode rollback
```

Lệnh này hoán đổi chương trình đang chạy với bản sao lưu trước đó được giữ trên đĩa mà không cần tải lại. `jeikcode up rollback` có tác dụng tương đương.

## Gỡ cài đặt

```bash
jeikcode uninstall
jeikcode uninstall simple
jeikcode uninstall all
```

- `jeikcode uninstall` hướng dẫn từng bước quá trình gỡ bỏ và hỏi có giữ lại cấu hình người dùng hay không. Chương trình và mục trong PATH luôn được xóa.
- `jeikcode uninstall simple` chỉ xóa chương trình và mục trong PATH, giữ lại cấu hình người dùng. Lệnh không hỏi gì thêm nên các script và agent có thể chạy tự động.
- `jeikcode uninstall all` xóa chương trình, mục trong PATH và toàn bộ cấu hình người dùng. Lệnh không hỏi gì thêm nên các script và agent có thể chạy tự động.

Cấu hình người dùng nằm trong `.jeikcode` dưới thư mục home (`~/.jeikcode` trên Unix). Khi đặt biến `JEIKCODE_HOME`, thư mục đó sẽ được sử dụng thay thế. `simple` và `all` sẽ dừng các tiến trình JeikCode khác đang chạy trước khi xóa chương trình.
