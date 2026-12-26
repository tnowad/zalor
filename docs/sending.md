# What one press or gesture sends

The rule:

- Files, photos, folders, name cards and documents chosen in a picker or in the system's file
  dialog wait in the message box or behind a question, and leave with **Send**.
- A sticker, a GIF, the like and a quick reaction may go with one press, as in Zalo. Never through
  a dialog or viewer, never twice for a double click, and not from a press that only stopped a
  gliding list, a drag or a long press (`front::one_press`; drags and long presses are no click
  to egui).
- Sending to several chats always asks.

`ui_guard_tests::every_call_that_sends_is_on_the_list` counts the calls that send, per file. A new
one fails it until it is put there with its reason, and here if it is a new place.

"Undo" means Recall (a message), Unvote, or taking a reaction back. A recalled message may already
have been seen.

## Chosen content

| Place | What is sent | Visible step before | Undo |
|---|---|---|---|
| Message box: Send, Enter | text, pictures in the box | the text and chips are in the box | recall |
| Attach > photos, folder, files (system dialog) | the chosen files | question with names, sizes and chat | recall |
| Paste or drop of files | the files | question | recall |
| Paste of a picture | the picture | chip in the box | recall |
| Picture editor, photo doodle | the edited photos | editor with Send | recall |
| Video editor | the video, trimmed | editor with Send | recall |
| Video or folder with places recorded in it | the files | question: remove the places or not | recall |
| Screenshot | the cut picture | crop dialog with Send | recall |
| Document scanner | pages or a PDF | scanner with Send | recall |
| Name card picker | name cards | select, then Send | recall |
| My Documents picker | the chosen messages | select, then Send | recall |
| Bank card | the card | dialog with Send | recall |
| Call: take a picture of the other side | a snapshot | chip in the box of the call's chat | recall |
| "Send to..." (shared into zalor) | files and text to each chosen chat | dialog with chats and Send | recall, chat by chat |
| Forward | messages to the chosen chats | dialog with chats and Send | recall, chat by chat |
| Group link: send to chats | the link and a note | dialog with chats and Send | recall |
| Voice message | the recording | recording bar with Send | recall |

## One press

| Place | What is sent | Visible step before | Undo |
|---|---|---|---|
| Sticker panel, sticker search, own stickers | a sticker (own ones as a photo) | the panel is open | recall |
| Sticker suggestion over the box (press, Tab then Enter) | a sticker | the suggestion row | recall |
| GIF tab, `/gif` and `/sticker` commands | a GIF or sticker | the list is open | recall |
| Like button (empty box) | a thumbs-up | none, as in Zalo | recall |
| Reaction button on a message, reaction palette and picker | a reaction | hover or menu | take it back |
| Poll in the details dialog or info panel: an option | a vote | the poll is open | unvote |
| Poll: "Send again" | the poll, posted again | the button | recall |
| Reminder: join, decline | the answer | the card | answer again |
| Task: "Remind" | a reminder to those assigned | the button | no |
| Button of an official account's card | the card's text | the button, in that account's chat only | recall |
| Button of a person's card | the card's text | question with the text | recall |
| "Save to My Documents" | a copy to your own My Documents | the menu entry | delete |
| Failed message: retry; queue: send, send held | what was already composed | the message is on screen | recall |
| Reply in a notification | the typed reply | the field and its button | recall |
| "Like" on an Android message notification | a thumbs-up on the newest message | the button, after unlocking a locked phone (Android 12) | take it back |
| Friend request: send, accept; group invitation: accept | the request or answer | dialog or card | cancel, unfriend, leave |
| Call, video call, call back, ring again | a ring | the button | hang up |
| Android call shortcut on the home screen | a ring | question with the person's name | hang up |
| Call button on a chat bubble | a ring | the app opens and asks "Call?" | hang up |
| Share screen | the picture of the screen | choice of screen | stop sharing |
