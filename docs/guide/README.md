# zalor user guide / Hướng dẫn sử dụng zalor

zalor is an unofficial Zalo client. Read the warning in the [README](../../README.md) before you
sign in. / zalor là ứng dụng Zalo không chính thức. Hãy đọc cảnh báo trong
[README](../../README.md) trước khi đăng nhập.

The guide describes the current source code. A downloaded release can be older and not have
everything yet. / Hướng dẫn mô tả mã nguồn hiện tại. Bản phát hành đã tải về có thể cũ hơn và
chưa có đủ các tính năng.

Most of zalor has only run against made-up data, not against real Zalo; each page says so where
it matters. / Phần lớn zalor mới chỉ chạy với dữ liệu giả, chưa chạy với Zalo thật; mỗi trang
ghi rõ ở chỗ cần thiết.

| English | Tiếng Việt |
|---|---|
| [Accounts and signing in](en/accounts.md) | [Tài khoản và đăng nhập](vi/accounts.md) |
| [Chats](en/chats.md) | [Trò chuyện](vi/chats.md) |
| [Search](en/search.md) | [Tìm kiếm](vi/search.md) |
| [Photos, files and voice](en/media.md) | [Ảnh, file và giọng nói](vi/media.md) |
| [Groups](en/groups.md) | [Nhóm](vi/groups.md) |
| [Calls](en/calls.md) | [Cuộc gọi](vi/calls.md) |
| [Encrypted chats](en/encrypted-chats.md) | [Trò chuyện mã hóa](vi/encrypted-chats.md) |
| [Privacy and app lock](en/privacy.md) | [Quyền riêng tư và khóa ứng dụng](vi/privacy.md) |
| [Backup and export](en/backup.md) | [Sao lưu và xuất dữ liệu](vi/backup.md) |
| [Keyboard shortcuts](en/shortcuts.md) | [Phím tắt](vi/shortcuts.md) |
| [On a computer](en/desktop.md) | [Trên máy tính](vi/desktop.md) |
| [Contacts, to-dos and extras](en/tools.md) | [Danh bạ, công việc và tiện ích](vi/tools.md) |
| [Finding your way](en/help.md) | [Làm quen với zalor](vi/help.md) |
| [Problems](en/problems.md) | [Khi gặp trục trặc](vi/problems.md) |

## For whoever edits these pages

Bold text is used for one thing only: a word that is on screen, copied exactly from the language
file of that page (`crates/zalor-ui/assets/lang/`). A test (`guide_tests.rs`) fails when a bold
word is not in the language file, or when the English and Vietnamese page of one topic name
different things.
