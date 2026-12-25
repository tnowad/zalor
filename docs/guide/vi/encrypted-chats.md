# Trò chuyện mã hóa

Trong cuộc trò chuyện mã hóa đầu cuối, chỉ thiết bị của những người tham gia đọc được tin nhắn.
Phần này của zalor chưa được xác nhận với Zalo. Đừng dùng cho chuyện bí mật.

## Cài đặt máy tính này

Trò chuyện mã hóa chỉ dùng được trên máy tính, không dùng được trên Android, và chỉ sau khi máy
này đã tạo khóa riêng. Việc này thay đổi tài khoản: Zalo PC sẽ không đọc được tin mã hóa cho đến
khi bạn mở lại nó.

1. Thoát Zalo PC.
2. Mở zalor một lần với thiết lập ZALOR_E2EE=register. Trên Linux, gõ trong cửa sổ lệnh:
   `ZALOR_E2EE=register zalor-desktop`
3. Mở Zalo trên điện thoại và giữ có mạng cho đến khi điện thoại chấp nhận máy này.

Tin nhắn có từ trước vẫn ở trên điện thoại. **Đồng bộ tin nhắn từ điện thoại** sẽ chép chúng sang.

Nếu chưa làm bước này, zalor sẽ báo không đọc được; hãy đọc và trả lời trên điện thoại.

## Ý nghĩa các dấu hiệu

- Ổ khóa cạnh tên: cuộc trò chuyện được mã hóa.
- **Không mã hóa** cạnh một tin: tin đó đến mà không được mã hóa, dù cuộc trò chuyện có mã hóa.
  Hãy cẩn thận.
- **Mã hóa đầu cuối của cuộc trò chuyện này đã bị tắt.** Không có gì được gửi cho đến khi bạn bấm
  **Gửi không mã hóa**. Nếu bạn không ngờ tới, hãy hỏi người kia bằng cách khác.
- Thông báo khóa bảo mật đã đổi: thường là do cài lại Zalo hoặc đổi điện thoại. Tin vẫn đến bình
  thường. Đọc xong thì bấm **Bỏ qua**. Zalo không có mã để so sánh nên zalor cũng không có.

## Những gì ra khỏi mã hóa

Zalo lưu một số thứ không mã hóa. zalor báo trước khi chữ trong cuộc trò chuyện mã hóa được đưa
vào công việc, nhắc hẹn, ghim, báo xấu, xem trước link, chuyển tiếp hoặc Cloud của tôi.

## Khóa

Khóa nằm lại trên máy tính này, kể cả sau khi đăng xuất. File sao lưu của zalor không chứa khóa.
