# Sao lưu và xuất dữ liệu

Đây là hai việc khác nhau:

- Sao lưu để zalor đọc lại: đưa trò chuyện và tin chưa gửi trở về.
- Xuất để người đọc: trang web, văn bản và JSON. Không khôi phục được từ bản xuất.

## Xuất trò chuyện để đọc ở nơi khác

Bấm **Xuất trò chuyện** trong phần thông tin của cuộc trò chuyện, hoặc mở **Cài đặt** >
**Dữ liệu và lưu trữ** rồi bấm **Xuất trò chuyện**. Trên cửa sổ lệnh, dùng `zalor export`.

Bạn chọn được khoảng ngày, nội dung kèm theo, và xuất ra thư mục hoặc file zip. File zip đặt được
mật khẩu. Chỉ xuất những gì thiết bị này đang có; **Tải phần còn thiếu trước, chậm rãi** tải các
file còn thiếu trước khi xuất (chưa được thử với Zalo thật). Tin nhắn tự xóa và tin chưa gửi
không được xuất, ảnh và video của cuộc trò chuyện bị chặn chia sẻ cũng vậy. Nếu không đặt mật
khẩu, ai có các file đều đọc được.

## Tự động sao lưu

Trên máy tính và trên Android, mở **Cài đặt** > **Đồng bộ & sao lưu**, tìm mục
**Sao lưu tự động**.

1. Bấm **Chọn thư mục**.
2. Bấm **Đặt mật khẩu**. Quên thì không mở được các bản sao lưu.
3. Bật **Tự động sao lưu**.

Sau mỗi lần sao lưu, zalor đọc lại bản đó và cho biết bản được kiểm tra gần nhất là lúc nào, có
bao nhiêu tin nhắn. **Xem bản sao lưu này** liệt kê các cuộc trò chuyện kèm ngày và số tin mà không
thay đổi gì; đánh dấu rồi bấm **Khôi phục mục đã chọn** để chỉ lấy lại những cuộc đó. **Khôi phục**
đưa trò chuyện và tin chưa gửi của bản sao lưu tốt mới nhất trở về. Cả hai đều giữ nguyên những gì
mới hơn trên thiết bị. Bản sao lưu chỉ được tạo khi zalor đang chạy. Lịch sử tin nhắn chỉ có trong
đó khi bạn bật **Kèm lịch sử tin nhắn**.

Có thể tỉa bớt bản sao lưu cũ: mỗi ngày một bản trong một tuần, rồi mỗi tuần một bản trong một
tháng, sau đó mỗi tháng một bản. zalor không xóa bản nào khi bạn chưa đồng ý. Khi hết chỗ, không
thấy thư mục hoặc thiếu mật khẩu, trang này cho biết cần làm gì.

## Sao lưu thủ công (máy tính)

Trong **Cài đặt** > **Đồng bộ & sao lưu**, tìm mục **Sao lưu và khôi phục zalor**, đặt mật khẩu
nếu muốn, rồi bấm **Sao lưu…**. Muốn lấy lại, bấm **Khôi phục…**, chọn file, bấm **Khôi phục**,
rồi đóng zalor và mở lại. Hãy đăng nhập đúng tài khoản đó.

Bản sao lưu chứa trò chuyện của tài khoản này trên máy, tin soạn dở, tin đã nhập và cài đặt; lịch
sử tin nhắn nếu bạn chọn kèm. Tin trả lời nhanh của riêng bạn, từ điển cá nhân và tin hẹn gửi
cũng có trong đó; tin hẹn gửi khi khôi phục sẽ ở trạng thái tắt để hai máy không cùng gửi: bạn tự
gửi hoặc chọn giờ mới. Không chứa thông tin đăng nhập, khóa mã hóa hay tin đang chờ gửi.
Nếu không đặt mật khẩu, ai có file đều đọc được tin nhắn.

## Chuyển sang thiết bị khác

Để thiết lập điện thoại hoặc máy tính thứ hai trong vài phút, cho cả hai vào cùng một mạng và
đăng nhập cùng tài khoản.

1. Trên thiết bị đang có trò chuyện, mở **Cài đặt** > **Đồng bộ & sao lưu**, tìm **Chuyển sang
   thiết bị khác**, bấm **Gửi từ thiết bị này**, chọn nội dung rồi bấm **Hiện mã**.
2. Trên thiết bị kia bấm **Nhận vào thiết bị này**, rồi quét hoặc nhập mã.
3. Kiểm tra hai bên hiện cùng một số rồi bấm **Đúng, gửi** trên thiết bị đầu.
4. Khi đã nhận đủ, bấm **Thêm vào thiết bị này**.

Dữ liệu đi thẳng giữa hai thiết bị, được thêm vào những gì có sẵn, và không kèm phiên đăng nhập,
khóa mã hóa, mã khóa ứng dụng, cũng như trò chuyện ẩn (trừ khi bạn nhập mã PIN). Chức năng này
chưa được thử giữa hai thiết bị thật.

Không chung mạng? Trên cùng thẻ đó bấm **Lưu file sao lưu**, mang tệp sang thiết bị kia rồi bấm
**Mở file sao lưu**. Tệp đã tải không nằm trong đó.

Khoá ứng dụng không bao giờ nằm trong bản sao lưu. Nếu bản sao lưu đến từ thiết bị có khoá, zalor
sẽ mời bạn đặt khoá mới.

## Nhập bản sao lưu từ Zalo PC

Ở mục **Nhập bản sao lưu từ Zalo PC**, chọn file, nhập **Khóa sao lưu** mà Zalo PC đã hỏi bạn,
rồi bấm **Nhập tin nhắn**. Chỉ nhập được chữ. Chức năng này chưa được thử với bản sao lưu thật.

## Hoặc lấy tin từ điện thoại

Dùng **Đồng bộ tin nhắn từ điện thoại** ở cùng trang.
