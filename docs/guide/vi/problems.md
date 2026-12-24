# Khi gặp trục trặc

## zalor không kết nối được

- **Không có kết nối internet. Vui lòng kiểm tra lại kết nối của máy tính**: kiểm tra mạng rồi
  bấm **Kết nối lại ngay**.
- Mất kết nối vì một phiên Zalo Web/PC khác đã thay thế: đóng Zalo PC hoặc Zalo Web rồi bấm
  **Kết nối lại**. Mỗi lúc chỉ một nơi được kết nối.
- **Phiên đăng nhập đã hết hạn**: bấm **Đăng nhập** và quét mã lại.

## Thiếu tin nhắn

- Tin cũ nằm trên điện thoại: dùng **Đồng bộ tin nhắn từ điện thoại** và giữ Zalo đang mở.
- Trên Android không có tin mới: bật **Tiếp tục nhận tin nhắn khi chạy nền** và cho phép zalor
  chạy nền trong cài đặt pin của điện thoại.
- **Không hiển thị được tin nhắn này.** Hãy đọc trên điện thoại.

## Không có thông báo

Kiểm tra **Báo tin nhắn mới** trong **Cài đặt** > **Thông báo**, **Không làm phiền** đang tắt,
cuộc trò chuyện không bị tắt thông báo, và hệ điều hành cho phép zalor gửi thông báo.

## Cửa sổ không mở hoặc hiển thị hỏng

Mở zalor ở chế độ an toàn: `zalor-desktop --safe-mode`. Sau một lần mở thất bại, zalor cũng tự
làm việc này.

## Báo lỗi

Phiên bản này chưa có nút báo lỗi. Trên Linux, mở zalor từ cửa sổ lệnh và giữ lại những gì nó in
ra:

`zalor-desktop 2> zalor.log`

Sau đó tạo một issue tại <https://github.com/tnowad/zalor/issues>. Ghi rõ bạn đã làm gì, mong
đợi gì, chuyện gì xảy ra, hệ điều hành và phiên bản zalor (**Cài đặt** > **Giới thiệu**). zalor cố
không ghi tin nhắn, tên và mật khẩu vào file log, nhưng hãy đọc lại trước khi gửi. Đừng bao giờ
đăng file đăng nhập hay file sao lưu.
