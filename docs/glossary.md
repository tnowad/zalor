# Words zalor uses

For whoever writes a text in `crates/zalor-ui/assets/lang/`. Vietnamese takes Zalo's own word
where users know it. `words_tests.rs` fails on the words marked "never".

## How to write

- Somebody who has never seen zalor understands it at once.
- Short and friendly, the way people write today. No word-for-word translation.
- A button says what happens ("Delete chat", not "OK").
- An error says what went wrong and what to do next.
- No technical words. Counts that can be 1 are written "Files: {n}" in English.
- Vietnamese tone marks are placed as in "xóa", "khóa", "hóa", "hủy".
- Sizes use `time_fmt::human_size` (Vietnamese writes "3,19 MB"); dates are DD/MM/YYYY.

## One word for one thing

| Meaning | English | Vietnamese | Never |
|---|---|---|---|
| a conversation | chat (conversation in longer text) | trò chuyện, cuộc trò chuyện | hội thoại |
| a file | file | file | tệp |
| a web address | link | link | |
| a sticker | sticker | sticker | nhãn dán |
| the microphone | microphone | mic | micrô, micro |
| the camera | camera | camera | máy ảnh |
| entering, leaving an account | sign in, sign out | đăng nhập, đăng xuất | log in, log out |
| the app lock's code | passcode | mã khóa | |
| the password of a backup | backup password | mật khẩu sao lưu | |
| where the system keeps sign-ins | system password store | kho mật khẩu của máy | |
| files that can be made again | temporary files | file tạm | cache, bộ nhớ đệm |
| another running zalor | another copy of zalor | một bản zalor khác | tiến trình |
| notes to oneself | My Documents | Cloud của tôi | |
| a reminder | reminder | nhắc hẹn | lời nhắc |
| the calendar of what is due | agenda | lịch hẹn | |
| putting a chat away until later | snooze | hẹn nhắc lại, đang hẹn nhắc | tạm ẩn |
| a message sent later | planned message | tin hẹn gửi | tin hẹn giờ |
| a ready-written message | quick message | tin nhắn nhanh | |
| all photos and files in one place | Gallery | Thư viện | |
| text recognition | reading text | đọc chữ (trong ảnh) | OCR |
| every day, week, month | daily, weekly, monthly | hằng ngày, hằng tuần, hằng tháng | hàng ngày |
| undo a choice, give up | cancel | hủy | |
| the other side of an encryption | end-to-end encrypted | mã hóa đầu cuối | |

Also never: backend, token, fence, payload.

## Press

- "Bấm" for a mouse button or a button on screen, "nhấn" for a key on the keyboard,
  "nhấn giữ" for a long press on a touch screen.
