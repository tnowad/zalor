# Zalo PC's image viewer and chat download progress, and what zalor does

Read from the official PC bundle 26.12.10 (`~/zalo-bundle/pc-dist/compact-app-pc.6e40982504e66f1664fe.js`,
called **CA** here; minified, so citations are the search string plus the byte offset in this
build) and its language files (`pc-dist/lazy/lang-en.*.js`, `lang-vi.*.js`). Static reading only:
no network call and no websocket. No Zalo code is copied; zalor's code is written fresh.

## 1. The viewer (`media-viewer`)

Search `"STR_ROTATE_LEFT"` (CA@15211451) lands in the footer component `media-viewer__footer__child
image-action`. Its parts, left to right:

| Group | Buttons (title key) | Event sent on the module bus |
|---|---|---|
| share | Forward (`STR_FORWARD_MSG`, icon Share), Download (`STR_SAVE_PHOTO_AS`, icon Download) | `FORWARD_MESSAGE`, `manualDownload` |
| rotate | Rotate left (`STR_ROTATE_LEFT`, icon Rotation), then OCR (`STR_OCR`, "Extract text") | `ROTATE_LEFT`, `OCR_TOGGLE` |
| zoom | Zoom in (`STR_ZOOM_IN`), Zoom out (`STR_ZOOM_OUT`); the one at its limit is disabled (`DISABLE_ZOOM`) | `ZOOM` with a scale factor |

The event table is at CA@9127332 (`FORWARD_MESSAGE, DOWNLOAD_MESSAGE, ROTATE_LEFT, ROTATE_RIGHT, ZOOM,
MORE_MEDIA_ACTION, CLOSE_VIEWER, DISPLAY_MEDIA, ..., OCR_TOGGLE`). `ROTATE_RIGHT` exists as an event, but
the footer only wires the left button; each press turns the picture a quarter and resets the
caption (`toggleCaption(false)`). The next block (`media-viewer__footer__child sender`, just before CA@15215152) shows the
sender's avatar, name and the time (`contextDate(..., time-first, DD/MM/YYYY)`). The last block
(`media-viewer__footer__child other`, CA@15215152) holds the message's reactions, the photo list
toggle and "More" (`STR_MEDIA_ACTIONS`).

- **Photo list.** The toggle's title is `STR_HIDE_PV_SLIDER` ("Hide photo list" / "Ẩn danh sách ảnh")
  while the strip shows and `STR_SHOW_PV_SLIDER` ("Show photo list") while it is hidden; it calls
  `toggleSlider(conversationId)` (analytics ids 1830805 / 1830806). Prev/next (`SELECT_PREVIOUS_ITEM`,
  `SELECT_NEXT_ITEM`) are titled `STR_NAVIGATE_PHOTO_PREV` / `_NEXT`: "Older photo" / "Newer photo"
  ("Ảnh cũ hơn" / "Ảnh mới hơn"), so the list runs oldest to newest.
- **More menu** (`MORE_MEDIA_ACTION`, built at CA@13876330): Send to My Cloud, **Jump to message**
  (`STR_JUMP_TO_MESSAGE`, "Xem tin nhắn gốc"), Download (`STR_SAVE_PHOTO_AS`), **View in folder**
  (`STR_VIEW_IN_FOLDER`), then the delete entries. Copy photo is in the photo's context menu
  (`STR_COPY_PHOTO`, `copyImageToClipboard` at CA@13869026) and confirms with the toast
  `STR_COPIED_AT_MEDIA_VIEWER` ("Copied"); downloading from the viewer toasts `STR_SAVED_AT_MEDIA_VIEWER`
  ("Saved"). `STR_RESET_ZOOM_TIP` ("View original size") is in the lang files.
- **OCR** (`STR_OCR`, `STR_OCR_COPY_SELECTED_CONTENT`, `STR_OCR_ONBOARDING_TITLE`) runs a text-recognition
  model and lets the user select and copy recognised text.

### What zalor does (`crates/zalor-ui/src/media/image_viewer.rs`)

Footer groups as above, plus Rotate right and "original size"; the sender line and time sit at the
top left (the PC puts them in the footer). The photo list is a strip of thumbnails above the
footer, centred on the shown photo; a click selects, the footer toggle hides it, and the choice
lasts for the session. The strip is built from `State::viewer_pictures` (`crates/zalor-model/src/media/viewer.rs`):
the photos and GIFs of the conversation's loaded history, oldest first, each with its message
(row id and server id), sender and time. Forward closes the viewer and opens the forward dialog on
that message; Jump closes it and scrolls the chat to the message once it is loaded
(`pending_jump`); Copy photo and View in folder go through `files::FileJobs` (download to the
downloads folder first, then clipboard or file manager). Extra keys of ours: `L` / `R` rotate,
`1` original size, `Ctrl+C` copy, `Ctrl+S` download (besides the existing arrows, `+`, `-`, `0`, `Esc`).

Left out: **OCR**. Recognition needs a text model (several MB, per-language) and a runtime for
it; no pure-Rust crate does Vietnamese well without bundled models, so the button is absent and
the parity line stays 🟡. Reactions in the footer and Delete in the menu are not in the viewer
(the chat has them). Rotation is not saved: it resets when the viewer closes (only the displayed picture turns; the PC's
bundle shows no code that writes a rotated copy, but this was not traced to the end).

## 2. Download progress and cancel for chat media

- **State per file card.** The file message component keeps `downloadProgress` (a percent),
  `progressInBytes`, `isDownloading` and `downloadError` (CA@1049420, search `progressInBytes`),
  fed by the chat-box events `DOWNLOAD_PROGRESS` / `DOWNLOAD_MULTI_FILE_PROGRESS` (CA@1078028)
  and reset by `FILEPATH_UPDATED` when the file lands or fails. The chat list row of the
  conversation shows the latest progress as a bar with `STR_DOWNLOADING` (CA@13362915, search
  `"STR_DOWNLOADING"`).
- **Cancel.** The download service reports `DOWNLOAD_SERVICE_SINGLE_CANCEL`,
  `GENERAL_MAIN_CONTROLLER_OBJ_DOWNLOAD_ABORT` and friends, which the error handler maps to
  `_handleCancelDownload` (an empty handler: a cancel is not an error and shows no dialog;
  CA@1516300). `cancelDownload: true` is also what the save dialog answers when the user
  dismisses it (CA@1199730). A cancelled message gets `cancelled: true` in `FILEPATH_UPDATED`
  and keeps no path (CA@11514814), so the card goes back to its idle look. `STR_CANCELLED`
  ("Cancelled") is in the lang file; where the PC shows it was not found [I], zalor shows it on the card.
- **Pause and resume** exist only in the zCloud group-download manager (`pause()`, `resume()`,
  `handleResumeDownload` at CA@1154457 and CA@1609000, texts `STR_ZCLOUD_GP_*`). There is no
  pause for a file, photo, voice or video message, so zalor builds none.
- **Texts used:** `STR_DOWNLOADING` / `STR_MEDIA_DOWNLOADING` ("Downloading", "Đang tải"),
  `STR_CANCELLED`, `STR_FILE_CANCEL`, `STR_DOWNLOAD_DONE`, and for errors `STR_ERR_DOWNLOAD_FILE_*`
  (expired, network, path) which zalor's existing failure banner covers in its own words.

### What zalor does

- Model: `ClientEvent::FileProgress` / `MediaProgress` / `FileCancelled`, `Command::CancelDownload`
  (`crates/zalor-model/src/event.rs`, `event/command.rs`), `State::transfer(url)` for every kind (file, photo or
  voice by `request_media`, video by `request_video`), `State::cancel_download`, `State::download_cancelled`
  (`state/media/transfer.rs`, `media/transfer.rs`).
- Backend (`crates/zalor-backend/src/real/files/mod.rs`, `files/media.rs`): `Transport::get_bytes_progress` streams the
  body with a byte cap and reports as it arrives (the existing `Transport::download` still serves
  videos); the progress callback sends at most one event per 150 ms; pictures under 32 KiB report
  nothing. File and video downloads run as tracked tasks; `CancelDownload` aborts the task and a
  `Partial` guard removes a half-written video file.
- UI: a progress ring over the file tile, the voice button, the video's play disc and a photo
  placeholder (`messages/transfer_ui.rs`); the file card's second line reads "Downloading 45% · 1.20 MB /
  2.66 MB"; the card's download button becomes a cancel while it runs; the video player has a
  Cancel button and closing it stops the download; the viewer shows a ring and the percent
  while the full-size photo comes.
- Not cancellable: a photo or voice message being fetched (the PC has no control for them).
