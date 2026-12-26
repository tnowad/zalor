# Attachments: photos, files, contact cards, bank cards, screenshots

Date: 2026-12-06. Scope: what zalor sends for "send photos", "attach file", "share name
card", "screenshot" and "send bank account", and the evidence for each shape.

**Nothing on this page was captured on the wire.** No upload or send was made live. Every
request shape is read from the official client, and checked against zca-js where that helps.
The user tests live. Implementation: `crates/zalo-client/src/api/upload.rs` (calls, upload
driver), `crates/zalor-backend/src/real/attach/mod.rs` and `attach/photo.rs` (backend), `crates/zalor-ui/src/attach/`
(UI), `crates/zalor-model/src/media/attach.rs` (commands, events).

## Sources and marks

| Tag | Source |
|---|---|
| **PC** | Zalo PC 26.11.20 renderer bundle `~/Projects/zalo-for-linux/app/pc-dist/compact-app-pc.6ed8ac72dac5ca3df561.js`, cited `PC@<byte offset>` |
| **MS** | `pc-dist/lazy/main-startup.37664a5491452dc8e034.js` |
| **MAIN** | `app/main-dist/main.js` (Electron main process) |
| **ZCA** | zca-js (MIT), `src/apis/{uploadAttachment,sendMessage,sendCard,sendBankCard,getListBank,getListBankAccount,createBankAccount}.ts` |
| **TBL** | `crates/zalo-client/src/endpoints_table.rs` (command ids, domains) |

Marks: **[PC]** read in the PC code (key names, order, types); **[PC+ZCA]** both agree;
**[inferred]** not read directly, reasoned from nearby code or from ZCA only; **[zalor]**
a zalor choice where PC does something zalor does not copy.

Shared transport (see `api-verification.md`): every call below is the session codec
(`params=<AES of JSON.stringify(obj)>`), query `zpw_ver, zpw_type`.

## 1. Multipart transport

`Transport`/`HttpRequest` and `ApiRequest` carry an optional `Multipart` body
(`crates/zalo-client/src/http/multipart.rs`). When it is set (POST), the codec's fields go in
the **query** and the body is `multipart/form-data` with a `----WebKitFormBoundary…` boundary,
which is how the PC uploads post (`FormData` with the chunk, `params` in the URL) **[PC]**.
A file part is `Content-Disposition: form-data; name="chunkContent"; filename="<name>"` and
`Content-Type: application/octet-stream` (a `File` with no type) **[inferred]**: browsers send
the blob's type, and PC builds `new File([chunk], fileName)` without one.

## 2. Chunked upload (photos and files)

| What | Value | Mark |
|---|---|---|
| Photo upload, 1-1 / group | `POST {file}/api/message/photo_original/upload` 11772 / `/api/group/photo_original/upload` 11820 (PC@4914361) | [PC] TBL |
| File upload, 1-1 / group | `POST {file}/api/message/asyncfile/upload` 11776 / `/api/group/asyncfile/upload` 13000 | [PC] TBL |
| Query | `zpw_ver, zpw_type, params=<AES>, type=<2 user \| 11 group>` | [PC] |
| Body | one part, `chunkContent` = the slice | [PC] |
| `params` order | `totalChunk, fileName, clientId, totalSize, imei, chunkId, toid\|grid` (PC@4083487; `checksum` is set and then deleted, so not sent) | [PC] |
| Chunk size | 256000 bytes (`getDefaultChunkSize()`, PC@4066080) unless the server sets `sharefile.chunk_size_file` ≥ 64000. zalor asks `getServerInfo` for it at the first upload of a run; until 2026-12-26 it always sent 256000 | [PC] |
| `chunkId` | 1-based, global across 20 MB parts; `totalChunk = ceil(size/chunk)` | [PC] |
| Concurrency | PC: up to 12 chunks of one 20 MB part in parallel (PC@11065905), parts in sequence. zalor sends one chunk at a time. | [PC] / [zalor] |
| Chunk timeout | 60 s (`upload_file_timeout_start_time`) | [PC] |
| Final answer | `error_code 0` and photo: `(finished \|\| isFinish) && photoId`; file: `finished && fileId` (`handleSendChunkResp`, PC@~4080100). No `finished` after the last chunk → `ECLIENT_NO_FINISH_FLAG`. | [PC] |
| Non-final answer | `error_code 0`, no `finished`. zalor ignores `photoId/fileId` `-1`/`0`. | [PC] (body [inferred] from ZCA) |
| Duplicate | inner `error_code 1`: PC reuses a cached id or fails "already sent". zalor reports the error. | [PC] |

### 2.1 Waiting for the upload control

After the last chunk, PC's `RawFile` path waits for a websocket control (cmd 601,
`{controls:[{controlId, content:{act_type, act, fileId, data}}]}`, `data` JSON-parsed)
(`__waitAsyncFileInfo`, PC@~9037800):

| Control | Shape | Mark |
|---|---|---|
| `act_type:"photo_success"`, `act:"photo"` | `content.fileId` = `photoId`; `data = {thumb, org, hd, thumbSize, fileSize, hdSize}`; missing URLs are filled from each other (PC@15014849) | [PC] |
| `act_type:"file_done"` | `content.fileId`, `data.url` (PC@15014067). Already decoded by zalo-realtime as a `ControlEvent` (fake-server test). | [PC] |

Timing: after 30 s without it, the last chunk is sent again (`upload_file_timeout_replay_last_chunk`
`[30,35,…]` s, index by size); the hard limit is 120 s (`upload_file_timeout_wait_ctrl_event`)
**[PC]**. zalor: one replay at 30 s, fail at 120 s. ZCA does not wait: it reads `normalUrl`,
`hdUrl`, `thumbUrl` from the last photo chunk. zalor waits 10 s for `photo_success` when the last
chunk carried URLs and then falls back to them **[zalor]**.

The control may arrive before the chunk's HTTP answer; `DoneHub` keeps early controls.
No new zalo-realtime event type was needed: the controls already pass through as
`RealtimeEvent::Control`; `UploadDone::from_control` reads them.

## 3. Photos

### 3.1 Preparation (`crates/zalor-backend/src/real/attach/photo.rs`)

`DEFAULT_SEND_PHOTO_CONFIG` (PC@13850642, server `features.file_photo_limit`) **[PC]**:

| Setting | Value |
|---|---|
| Box | 2560 × 2560 (aspect kept, never upscaled) |
| Max output | 5 MB (5242880) |
| Output format | always `image/jpeg` (`_preprocessBlobPhoto`, PC@13991499): PNG and WebP become JPEG |
| Quality | start 0.9; while over 5 MB, `quality *= 0.9`, at most 100 times (`maxLoopResize`) |
| Metadata | stripped (zalor: re-encoding drops it; EXIF orientation is applied first) |
| Input limits | 100 MB, 30000 × 30000 (`maxInputSize`, `maxInputWidth/Height`); above → offered as a file |
| GIF | sent unchanged, ≤ 3 MB (`maxGifSize`), never in an album |
| ORIGINAL | only with `enable_upload_original` **and** a paid cloud account (`is_original:1` in `jcp`, `/zcloud-upload/photo` 12671/12672). zalor never does this. |
| HD | the user's HD / Standard choice (Zalo Android): box 4096 × 4096, at most 10 MB, same start quality 0.9; Android's server tunes `photoHDSize` 1024..=4096 (default 2048) and `maxHDSize` 5..=10 MB. Acceptance of the larger size on the PC upload endpoint is unverified **[zalor]** |

Transparent pixels are flattened onto white **[zalor]** (what PC's worker does with alpha was
not checked). Uploaded file name: the picked name with `.jpg`; a pasted image is
`clipboard.png` (PC@5398774) and a screenshot `screenshot.png` (PC@5318773) before conversion.

### 3.2 `photo_original/send`

`POST {file}/api/message/photo_original/send` 11773 / `/api/group/photo_original/send` 11826
(`sendMsgPhotoAsync`, PC@15584891; `getFileAsyncItem`, PC@4916364; `buildParams`, PC@15532998):

```
photoId, clientId, desc, width, height,
[groupLayoutId, totalItemInGroup, isGroupLayout, idInGroup],      // album only
toid | grid,
rawUrl, thumbUrl, normalUrl (1-1) | oriUrl (group), hdUrl, thumbSize, fileSize, hdSize,
language, zsource, jcp, ttl, imei
```

| Key | Value | Mark |
|---|---|---|
| `photoId` | from the upload | [PC] |
| `clientId` | the upload's `clientId` (number; zalor: the model's local id, a ms timestamp) | [PC] type [inferred] |
| `desc` | caption or `""` | [PC] |
| `width`, `height` | numbers, of the prepared image | [PC] |
| URLs | `rawUrl = org`, `thumbUrl = thumb`, `normalUrl`/`oriUrl = org`, `hdUrl = hd`, sizes from `photo_success` | [PC] |
| `language` | UI language (`vi`) | [PC] |
| `zsource` | the tracked source, else `-1`; zalor sends `-1` | [PC] value [inferred] |
| `jcp` | JSON string `{"sendSource":N}`: 301 picked, 302/303 drag and drop, 304 paste, 309 screenshot, 300 default | [PC] |
| `ttl` | 0 (auto-delete off) | [PC] |
| `imei` | sent for 1-1 **and** group | [PC] |
| not sent | `previewThumb`, orientation keys, `mentionInfo`, `skeletonLayout`, `extMsgProp` (album, only when `should_attach_extraMsgProp`); their shapes were not read | [zalor] |

No `visibility` (that is only in group text send) **[PC]**.

### 3.3 Albums

Two or more non-GIF photos picked together (`_uploadImg`, PC@5354631; same for paste and
drop) **[PC]**:

- `photoBundle = {groupLayoutId: String(newClientId), totalItemInGroup: <non-GIF count>, isGroupLayout: 1}`,
  and each photo adds `idInGroup` (0-based, non-GIF photos only). GIFs get no bundle.
- The four keys are **top level** in `photo_original/send`, after `height` and before
  `toid|grid` (`Object.assign(u, d.photoBundle)`), types string/number/number/number.
- Each photo is uploaded and sent with its own call; they share `groupLayoutId`.
- At most 9 per pick (`maxNumberOfFile`, server `sharefile.max_file`). PC refuses more;
  zalor splits a larger drop into albums of 9 **[zalor]**.

Test: `album_params` in `crates/zalo-client/src/api/upload/tests.rs`.

## 4. Files

`POST {file}/api/message/asyncfile/msg` 11777 / `/api/group/asyncfile/msg` 13001
(`sendMsgFileAsync`, PC@15583221) **[PC]**:

```
fileId, checksum, checksumSha, extension, totalSize, fileName, clientId, fType, fileCount, fdata,
toid | grid, fileUrl, zsource, jcp, ttl, imei (1-1 only)
```

| Key | Value | Mark |
|---|---|---|
| `checksum` | MD5 of the whole file, lowercase hex (SparkMD5 over 2 MB slices, PC@1490548) | [PC], case [inferred] |
| `checksumSha` | `""` | [PC] |
| `extension` | `getExtension(name)`. PC spells it `extension`; ZCA spells it `extention`. | [PC] |
| `fType` | 1 file (2 folder) | [PC] |
| `fileCount` | 0 | [PC] |
| `fdata` | `"{}"` | [PC] |
| `fileUrl` | `file_done`'s `data.url` | [PC] |
| `jcp` | `{"sendSource":300}` | [inferred]: PC marks it optional for files |
| `imei` | 1-1 only; the group send has none | [PC] |
| not sent | `thumbUrl/thumbW/thumbH` (PC makes thumbnails for pdf/doc/ppt/images), `isBroadcast` | [zalor] |

Limits (PC defaults, servers may override) **[PC]**: max 300 MB (`maxFileSize`,
`sharefile.max_size_share_file_v3`; 1 GB when that is 1024); 9 files per pick; blocked
extensions `exe, cmd, bat, com, lnk, vbs` (`unsupportFile`, plus server `restricted_ext_file`).
PC normalizes the file name to NFC, and so does zalor. zalor reads the whole file
into memory before uploading.

## 5. Contact card (name card)

**Send:** `POST {file}/api/message/forward` 11199 / `/api/group/forward` 11818 (`forwardMessage`,
PC@~15541900; route table PC@3046620) **[PC]**:

| Chat | Params, in order |
|---|---|
| 1-1 | `toId, imei, ttl, msgType: 6, clientId, msgInfo` |
| group | `grid, visibility (0), ttl, msgType: 6, clientId, msgInfo` |

- `msgInfo` = JSON string `{contactUid, qrCodeUrl[, phone][, isBroadcast][, gContactId]}`
  (PC@15087562).
- `phone` is only sent when "send with phone number" is ticked. zalor does not offer it: it does
  not know friends' phone numbers.
- `gContactId` (global uid) is only sent when `forward_messages.forward_contact.enable_attach_guid_for_non_e2ee`
  is on. zalor leaves it out **[zalor]**.
- No `zsource`, no `nretry` **[PC]**.
- `msgType` 6 is `MSGTYPE_FORWARD_CONTACT`.
- ZCA sends the same keys with `ttl` first and a string `clientId`. zalor sends a number, like text
  send **[inferred]**.

**QR URL:** `POST {friend}/api/friend/mget-qr` 12128 `{fids:[uid]}` → `{uid: url}`
(`getQRProfileUser`, PC@15613342) **[PC]**.

**Receiving:** `msgType "chat.recommended"`, content
`{action:"recommened.user" (sic), params:<uid>, thumb, title, description: json<{qrCodeUrl, phone?}>}`
(PC@942126, PC@21512131) **[PC]**. The message-types renderer handles it.

**Picker:** friends list, at most 9 selected (`max_mem=9`, PC@21512131), one message per contact
**[PC]**.

OA contacts use `/api/message/contact` 11774 / `/api/group/contact` 11827 instead. zalor does not
send those.

## 6. Bank card ("send bank account", STK)

**Send:** `POST {zimsg}/api/transfer/card` 15220 (PC@15618617, MS@2090316) **[PC+ZCA]**:

```
binBank (number), numAccBank, nameAccBank, cliMsgId (number), tsMsg (number), destUid, destType (0 user | 1 group)
```

- No `imei`.
- `destUid` is the conversation id without the group `g` prefix.
- `nameAccBank` is the stored holder, upper case (the form upper-cases as you type).
- ZCA upper-cases and sends `"---"` for no name. PC's automatic "bank parser" also sends `"---"`, with string `cliMsgId`/`tsMsg`.
- zalor removes Vietnamese diacritics first (`normalize_holder`), so the holder matches the form's ASCII rule **[zalor]**.
- The server builds the card message. It most likely comes back as `chat.webcontent` with a zinstant payload; PC has no bank-card renderer **[inferred]**.
- No message id in the answer is known **[inferred]**. The pending message is settled by the realtime echo's `cliMsgId`.

**Bank list:** `GET {zimsg}/api/transfer/conf` 15309, no params →
`{banks:[{bin, logo, name, name_eng, short_name, search_key_word}]}` (MS@2097273) **[PC]**.

**Saved accounts:**
- Zalo PC stores them **on the server**:
  - `GET /api/transfer/list` 15298 `{page, limit}` returns `{myBanks:[{id, account_id, bank_logo, bank_name, bank_number, bin, holder_name, is_default, …}], total, hasMore}`.
  - `POST /api/transfer/create` 15306 `{bin, bank_number, holder_name, language}`.
  - `update` 15307 and `delete` 15308 also exist.
  - Realtime `act` create/update/delete events keep the list in sync.
- zalor keeps them **locally**, as requested, in `<data dir>/attachments.json` (0600, directory 0700), so nothing is written to the account **[zalor]**.
  - The server calls are documented here, not implemented.

**Validation:**
- Account number: `/^[A-Za-z0-9]{1,19}$/`.
- Holder: `/^(?=.{5,50}$)[A-Za-z0-9]+(?: [A-Za-z0-9]+)*$/` (MS@~2096250) **[PC]**.

**Feature gate:** `settings.features.send_bankcard_config.isActive === 1` **[PC]**. zalor always
offers it; an account without the feature should get a server error.

**VietQR:** there is no VietQR, NAPAS QR or EMVCo payload anywhere in pc-dist. The client sends
only BIN, account number and holder. Any QR on the card is drawn by the server **[inferred]**.
zalor therefore does not generate one.

## 7. Screenshot

**Zalo PC** (MAIN@1303518, MAIN@1313376, PC@5318475, PC@5478433):
- It runs a native helper, `ZaloCap.exe` / `ZaloHelper.app/…/ZaloCap`, over stdin/stdout. **There is no Linux helper.**
- The helper does the region selection and editing itself, then puts the image on the clipboard. The renderer sends it as `screenshot.png` through the paste path (sendSource 309).
- Capture mode setting: localStorage `z_capzalo`, default `true` = capture *with* Zalo.
- "Without Zalo" hides child windows, leaves full screen, hides the main window and captures 200 ms later.
- Hotkeys: `Alt+CommandOrControl+S` with Zalo, `CommandOrControl+Alt+A` without (global shortcuts).

**zalor:**
- Capture uses `xcap` (Apache-2.0). It covers X11 and Windows (GDI/WGC), and macOS. On Wayland it goes through GNOME Shell's screenshot interface, the **xdg-desktop-portal Screenshot API (through `ashpd`)** or wlr-screencopy (libwayshot). So no separate `ashpd` dependency was needed.
- All monitors are captured and stitched at their positions.
- "Hide zalor while capturing" minimises the window, waits 400 ms, captures, then restores and focuses it. It is saved in `attachments.json`, default off, as in PC.
- zalor draws its own region selection: drag a rectangle, then send the selection, send the whole screen, or retake. The result is a `screenshot.png` photo, converted like any photo (§3.1).
- In-window shortcuts: Ctrl+Alt+S (keep the window) and Ctrl+Alt+A (hide it). They are not global.
- Build: xcap needs `libpipewire-0.3`, `libxcb` and `libclang` on Linux. `zalor-ui` has a default `screenshot` feature to leave it out.
- Tests use a fake capture backend; no real screen is captured.

## 8. Paste and drag and drop

- **Paste:** the egui fork turns Ctrl+V with an image-only clipboard into `Event::PasteImage` on every platform (egui-winit uses `arboard`), so zalor reads it there. A pasted image is sent as `clipboard.png` (PC@5398774).
- **Drop:** dropped files go by extension (`jpg, jpeg, png, gif, webp`): photos become albums of up to 9, everything else is sent as files (PC sendSource 302/303). PC also lists `jxl`, which zalor sends as a file because it cannot decode it.

## 9. Live test steps (for the user)

Do these with the throwaway account and a **non-E2EE** friend and test group. Each step is one
send; check the result on the phone. Run with `RUST_LOG=zalor=debug,zalo_client=debug`.

1. **One photo to a group.**
   - Check the upload chip, then the message on the phone.
   - In the log, check that `photo_success` arrived. If the upload waits 30 s and replays, the control is not reaching zalor.
2. **Album of 3 photos to a group.** The phone should show one grid, not three separate photos.
3. **One photo 1-1.**
4. **A small PDF 1-1 and to a group.**
   - The log should show `file_done`.
   - The phone should show the file with its size, and it should download.
5. **A 600 KB file**, which takes 3 chunks: this checks chunking.
6. **Cancel** a large upload from its chip. It should fail with "cancelled", and the phone should get nothing.
7. **Contact card** of a friend, 1-1. The phone should show the name card with the QR code.
8. **Bank card:**
   - Add an account with a real BIN (pick it from the list), send it to yourself or the test group, and check the card on the phone.
   - Note the response `data` from the debug log; it settles whether the answer has a message id.
9. **Screenshot:** capture with "hide" off and on, select a region, send.
10. **Paste** an image copied from a browser, then **drag in** a photo and a .zip.

For each step, note any `error_code` and update the marks above.

## Video messages (parity #3, unverified on the wire)

Source: compact-app-pc `ZUploadService.uploadVideoMessage` / `sendVideoMessage` (`@3655687`), `getInfoUploadVideoFromData` / `getInfoUploadVideoThumbFromData` (`@4913811`, `@4915689`), `getFileAsyncItem` (`@4916751`), `forwardMessage` / `transformForwardMessage` (`@15540384`), `MSGTYPE_FORWARD_VIDEO` = 5 (`@1721289`), `media_files.supported_exts` `["mp4","mov"]` (`@11096921`).

- PC's own picker sends a picked mp4/mov as a **file** with a video preview (`video_file_v2`); its video-message path (`sendVideoMessage`) exists for forwarding. zalor sends a local video as a video message because the item asks for it, and falls back to a file when it cannot.
- Upload: video `POST {file}/api/{message|group}/video/file/upload` (12058 / 12061), chunk params as a file (`fType` 1), done by `file_done`; poster `.../video/thumb/upload` (12059 / 12062), done by `photo_success` (photo-like: `photoId`).
- Send: `POST {file}/api/{message|group}/forward` (11199 / 11818), `msgType` 5, `msgInfo` = `{videoUrl, thumbUrl, duration (ms, default 1), width, height, fileSize, title}`. `properties` and `videoRotation` are not sent.
- Limits: PC has no separate video-message size or duration cap in the bundle; zalor uses the file cap (300 MB) and falls back to a file message above it (where the file cap refuses it). An encrypted chat gets the video encrypted (e2ee.md §5.6). Not a video message: a non-H.264 or unreadable MP4/MOV (`.mkv`, `.avi`, ...), a memory source.
- Live check: send a short mp4 to yourself; the poster, duration and play button must match what the phone shows; note the `forward` answer's `data` (message id).
