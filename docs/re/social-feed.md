# Social feed on Zalo's binary socket: timeline, stories, comments, likes, albums

Sources: static reading of Zalo Android 26.12.01 (jadx output, obfuscated) and of zalor's own code and captures. Nothing was run and
no request was sent. Class names are the jadx short names under `defpackage/`.

Marks: claims without a mark were read directly from code. **[I]** = inferred (from caller names, argument names, analogy).
No layout here has been checked against captured traffic.

Gap-list companion: `docs/android/open-items.md`, Social.

## 0. Short answer

- The feed is not REST. Android sends it as `RequestPacket`s with binary, little-endian bodies on its mobile TCP socket.
- zalor speaks the PC/Web websocket, whose 4-byte header carries the same kind of `cmd` and `sub`, but whose bodies are JSON.
- Whether the PC/Web gateway answers any feed command is **unknown**. Several Android feed ids are already used by the PC/Web socket
  for something else (610, 611, 614), so the two id spaces are at least partly different. This lowers the odds. [I]

## 1. Transport framing

### 1.1 Android

Connection, AUTHEN and ciphers are described in `/home/coder/zalo-android/docs/re/socket-transport.md`: raw TCP without TLS, the
app's own encryption in `libznetwork.so`, login as a mobile client.

Java hands the native library a `RequestPacket`. The fields feed requests set:

| field | type | value | note |
|---|---|---|---|
| `a` | byte | 1 when cmd is 1, else 2 | set at send time (`socket/c.java`); probably the packet version **[I]** |
| `b` | byte | 0 | |
| `c` | byte | 1 | message type **[I]** |
| `d` | int | 0, then a native sequence id | filled in at send time |
| `e` | int | own uid | |
| `f` | byte | 3 | meaning unknown |
| `g` | short | **cmd** | |
| `h` | byte | **sub** | |
| `params` | byte[] | the body in section 3 | |

Some builders (comments, for one) set only `g`, `h` and `params`; a shared layer fills the rest **[I]**.
How these fields are laid out on the wire, and whether the body is compressed or encrypted as a whole on the way out, is inside the
native library and was **not** traced.

### 1.2 PC/Web (what zalor speaks)

`crates/zalo-proto/src/ws.rs`, confirmed by `docs/re/capture-2026-12-06-web-1-ws.md`:

```
u8 version (always 1) | u16 LE cmd | u8 subCmd | payload
```

- Binary websocket message over `wss://`, authenticated by the web session on the handshake. The client sends no auth frame.
- The payload is UTF-8 JSON in both directions. Replies are an envelope `{error_code, error_message, encrypt, data}`; `data` is
  gzip and usually AES-GCM, and decodes to a second `{error_code, error_message, data}`.
- Requests are matched to replies by a `reqId` field inside the JSON (`crates/zalo-realtime/src/client.rs`).
- `binnet.rs` is not framing. It decodes the TLV metadata of rich messages and has no part in the feed.

### 1.3 Comparison

| | Android | PC/Web |
|---|---|---|
| Carrier | TCP, own crypto | TLS websocket |
| Header seen by the client | struct with version, type, sequence, uid, f, cmd, sub | version, cmd, sub |
| Version byte | 2 for non-auth packets **[I]** | 1 |
| uid | in the packet | implied by the session |
| Body | binary for the feed | JSON |
| Reply match | native sequence id **[I]** | `reqId` inside JSON |
| Reply body | gzip, then JSON (`ano.W`, `ino.k`) | envelope, gzip, AES-GCM |

A binary body has nowhere to carry `reqId`, so on the websocket a reply to an Android-shaped request could only be recognised by
its `cmd` and `sub`. [I]

## 2. Common encoding

Integers are little-endian (`vl20`): `u8`, `u16` = 2 bytes, `i32` = 4, `i64` = 8, `f64` = IEEE 754 bits, 8 bytes.

| name used below | layout | source |
|---|---|---|
| `PRE` | `u16 0, u8 1, i32 clientVersion, u16 0` | `nl20.b`, `rl20.i`, `ll20.b`, `ol20.d/e` |
| `clientVersion` | the Android app's build version code | `MainApplication`, `CoreUtility.l` |
| `dev` | device type: 2 on a phone-sized screen, 1 otherwise (the reverse reading of the test is possible **[I]**) | `x8s.X()` |
| `langId` | language code: 1 = en, 2 = my, others not read here | `j820.c()` |
| `str16` / `str32` | length as `u16` / `i32`, then UTF-8 bytes | |
| `gz32` | `i32` length, then the gzip of a UTF-8 string | `ino.h`, `ol20.f` |
| `TS16` | tracking source `u16 id, u16 len, len bytes` | `jl20.b`, `ql20.g`, `ol20.y` |
| `TS32` | tracking source `u16 id, i32 len, len bytes` | `nl20.d`, `ll20.e`, `ml20.d`, `rl20.j`, `ol20.x` |
| no tracking source | id 0 and length 0, same widths | |
| `uids32` | `i32 count, count x i32 uid` | `ql20.f`, `ol20.u` |
| `loc32` / `loc16` | `f64, f64, str32` / `str16` name; absent = -1.0, -1.0, empty | `ol20.l` / `ol20.m` |
| `priv32` | `i32 mode, i32 count, count x i32 uid`; absent = -1, 0 | `ol20.r` |
| `priv16` | `u16 mode, u16 count, count x i32 uid` | `ol20.s` |
| `priv32x16` | `i32 mode, u16 count, uids`; absent = -1, u16 0 | `ol20.q` |

Widths differ between commands that look alike (`TS16` and `TS32` in particular). Do not share one writer without checking.
Post, comment and album ids are `i64`; user ids are mostly `i32`.

This corrects the appendix of the Social part of `docs/android/open-items.md`: the `int X` after the client version is the device type, not a language;
the single byte in 1248 is the language code.

## 3. Commands

`cmd/sub`. "Name" is from caller or log names, so treat it as **[I]** unless the builder itself says it. Field order is as written.

### 3.1 Read: timeline, posts, albums

| cmd/sub | name | body | builder |
|---|---|---|---|
| 1230/6 | timeline page | `u8 1, i32 clientVersion, i32 dev, u8 tab, i32 page, i32 20, i64 lastFeedIdServer, i64 lastFeedIdLocal, i64 maxFeedId, i64 feedVersion, u16 trigger` | `de9.d` |
| 1231/9 | one user's posts | `PRE, i64 X, i32 20, i32 Y, i32 uid, i32 dev, TS32`. X is a last-post cursor and Y a page or offset **[I]** | `h2a.i` |
| 1232/7 | post detail | `i64 feedId, i32 2, i32 dev, TS16, i64 Z, i64 ownerUid`. Z unknown | `h2a.e` |
| 1236/0 or 1 | post detail, short form | `i64 feedId, i32 n, i32 dev`, then `u16 id, u16 len, bytes` only if there is a tracking source. sub = 1 if there is one | `h2a.f` |
| 1248/4 | detail or comment page | `i64 feedId, i64 lastId (0 for first), i32 dev, i32 n, TS16, i64 ts, u8 langId, u16 0, u8 1, i32 clientVersion, u16 0, i64 ownerUid` | `h2a.h` |
| 1244/7 | posts shared with one friend **[I]** | `i32 uid, i32 page, i32 20, i32 dev` | `gfv.Y` |
| 2030/0 | per-user profile data, purpose not confirmed **[I]** | `PRE, i32 uid, i32 dev, u8 langId` | `h2a.j` |
| 2031/1 | list of a profile's albums | `PRE, i32 uid, i32 dev, u8 flag, u8 type, i64 cursor, i32 n, i32 40`. flag = 1 for English or Burmese | `tei.u` |
| 2032/1 | one album's items **[I]** | `PRE, i32 dev, i32 uid, i64 A, i64 B, i32 C, i32 D, i32 48, u8 flag, TS32, u16 0, i32 0`. A and B are album and cursor ids | `bf9.C` |
| 1792/1 | a user's photos page | `PRE, str32 (empty), i32 uid, i32 dev, i32 n, i32 48, i64, i64, u8, TS32` | `gfv.Z` |
| 1811 | own profile info update **[I]** | `PRE, i32 ownUid`, then `str32` only if non-empty | `gfv.j3` |
| 1813/0 | a user's extended profile info | `PRE, i32 uid, str32, u16 n` | `gfv.F0` |
| 1814/4 | per-owner data by type | `u8 1, i32 clientVersion, str32 JSON {owner_id, data_types[], src_type}` | `h2a.s` |
| 2033/0 | one item by id, unnamed | `PRE, i64 id, u8 1, TS32` | `gfv.u2` |

`tab` in 1230 is the "interested / other" tab number **[I]**. When any cursor is unusable the app sends page 0 with all cursors and
the feed version zero, which is the first-load shape.

### 3.2 Comments and likes

| cmd/sub | name | body | builder |
|---|---|---|---|
| 188/5 | add comment | `PRE, i64 A, i32 160 (avatar size), str32 text (read from an unnamed field) **[I]**, i32, i32, i32, i32, i64 last, i64 clientTs, TS32, i64 B, i64 ownerUid`. A is the post or photo id **[I]**; the four ints are a type or sticker field, another attribute and two paging values **[I]** | `ji5.c` |
| 156/6 | add comment, second kind | as 188 without the 160 | `ji5.d` |
| 159/7, 191/4 | comment list | `PRE, u8 dev, i64 lastId, i64 targetId, i32 n, i32 160, TS32, i64 ownerUid` | `lh5` |
| 610/1 | comment-related list | `PRE, i64 last, i64 target, TS32, i64 ownerUid` | `cg5.O1` |
| 611/1 | comment-related list, second kind | `i64 last, i64 target, PRE, TS32, i64 ownerUid` (prefix comes third) | `cg5.P1` |
| 1900/1 | comment variant (similar or threaded comments **[I]**) | `i64, u8 (1 or 2), i64, [i64 only if non-empty], i64` | `es1` |
| 189/5 | react | `PRE, i64 id, TS32, u16 0, i32 reactType, i64 ownerUid` | `m330.c` |
| 157/5 | react, second kind | same | `m330.d` |
| 190/3 | remove react | `PRE, i64 id, TS32, u16 0, i64 ownerUid` | `m330.e` |
| 158/4 | remove react, second kind | same | `m330.f` |
| 614/5, 615/4 | who reacted | `u16 0, u8 1, i32 clientVersion, u16 X, i64 id, i32 100, i32 dev, str16 cursor, TS32, i64 ownerUid` | `jae` |
| 1901/1 | who reacted, by list of ids | `i64, i64, u8, i32 dev, i32, i32, u16 count, count x i64, i64` | `y9e` |

The pairs 188/156, 189/157, 190/158, 191/159, 614/615 are the same operation on two kinds of target, probably post versus photo **[I]**.

### 3.3 Writes: posts, edits, deletes, audience

| cmd/sub | name | body | builder |
|---|---|---|---|
| 1233/4 | post (classic) | `PRE, i32, i32 dev, i64, str32 text, u8-counted tag uids, loc16, priv16, u8, i32, typography (i32, i32, f64, i32, i32; absent = -1s), u8, TS32, i32` | `tpj.Q1` |
| 1245/11 | post (media) | `i32 count + i64 ids, i32 dev, str32 text, uids32, i64, loc32, priv32, (i32,i32) pairs, u8, i32, PRE, TS32, i64, song (u16 len, bytes, u8), i32 x6, u16, u16 kind [+ str32]` | `tpj.O1` |
| 1796/1 | post, variant | `PRE, i64, i64, str32, uids32, i32 dev, loc32, priv32, (i32,i32) pairs, u8, i32 0, i32, TS32, i64, song, u16 kind [+ str32]` | `tpj.P1` |
| 1606/3 | post, variant | `u8 1, i32 clientVersion, i32 1, str32, str32, uids32, i64, loc32, priv32, (i32,i32), u8, i32 0, gz32, i32, TS32, i64` | `tpj.R1` |
| 2035/0 | post, variant | `PRE, i64, str32, uids32, i32 dev, loc32, priv32, u8, i32, i32, i32 len + bytes, i32, TS16` | `tpj.S1` |
| 1913/0 | post, variant with a link or card | `PRE, i32 dev, i64, i64, str32, str32 JSON {url, zinstantdata_id}, u8-counted uids, loc32, priv16, i32, f64, TS32, i32` | `mc8` |
| 1234/8 | edit post | not traced | `mc8` |
| 2034/4 | edit post (media) | `PRE, i64, i32 count + i64 ids, i32 dev, str32, u16 count + uids, i64, loc16, (i32,i32) pairs, u8, i32, TS16, priv32x16, song, i32 x6, u16, u16 kind [+ str32, i32 0]` | `db8.O1` |
| 2036/0, 2041, 2042/0 | edit post, other variants | follow the same pieces; 2042 = `u8 1, i32 clientVersion, i32 dev, i64 id, i32, str32, u16 uids, loc16, u8, priv32x16, i32, TS16` | `mc8`, `db8` |
| 296/0 | delete one post | `i64 feedId` | `jk5` |
| 1235/0 | delete several posts | `i32 count, count x i64` | `de9.c` |
| 197/0 | remove tags from a post | `i64 feedId, u8 count, count x i32 uid` | `de9.g` |
| 1238/1 | share a post into chat **[I]** | `i32 uid, u16 dev, i64 now ms, str16, u8 0, i64 -1, i64 -1, u16 0, u16 -1, u16 0` | `gfv.M2` |
| 1239/0 | who may see one post | `i64 feedId, u16 mode (0 to 3), u16 count, count x i32` | `g130` |
| 1240/0 | unnamed, takes a post id | `i64 id, i32 0, i32 100, u16` | `gfv.T` |
| 1241/0, 1242/0 | unnamed pair, take one id | `i64 id, u16 1` | `gfv.f0`, `h0` |

The write layouts are summaries. Before implementing any of them, re-read the builder field by field.

### 3.4 Stories and emoji status

| cmd/sub | name | body | builder |
|---|---|---|---|
| 1341/1 | one user's stories (the app calls it per friend **[I]**) | `i32 uid, i32 page, i32 50, i32 dev, i64 lastStoryId` | `o3c.u` |
| 1343/2 | unnamed story-side command | `u8 1, i32 clientVersion, u16 1, i64 id, i32` | `o3c` |
| 1799/1 | post a status story | `PRE, str32 content, uids32 tags, i32, i64 clientFeedId, location (f64, f64, str32), privacy (i32 mode, i32 count, i32 uids), i32 typoId, typography (i32, i32, f64, i32, i32; absent = -1s), TS16` | `elp`, `ql20` |
| 10290/0 | emoji status of a set of users **[I]** | `u16 count, count x i32 uid` | `bua` |
| 10291/0 | same shape, second operation on a set of users **[I]** | `u16 count, count x i32 uid` | `bua` |

Photo and video stories upload a file first; that path was not traced.

## 4. Replies

Every reply body is gunzipped when it is gzip, then read as JSON with a `data` member; the error code arrives in the packet's
integer field `i`, not in the JSON (`ano.W`, `ino.k`).

Keys below are the ones the app's parsers read (under `data` unless said). `s` string, `i` int, `L` long, `b` bool. Types are what
the parser asks for, not what the server is known to send.

### 4.1 Feed item (`l6a.Z`, `l6a.a0`)

- Wrapper: `holder_type` i, `title, icon, color, color_line, color_title`, then `item{}` (type 0) or `items[]` (types 1, 2); also
  `pos, user_follow{}, album_id L, album_info{}, album_items[], song{}, tab i, groupInfo{}, tracking_source s`.
- `item`: `fid s, ftype i, cts L, cliid L, islike, hid, iscmtable, max_line, edited, feed_sub_type, feed_title, feed_desc,
  privacy i, privacy_share_list[]{uid,dpn}, tags[]`.
- `item.header`: `uid, uidto, avt, dpn, activity, subtitle, utype i, group_msg, app{appid, param, app_referrer, apptitle,
  packagename, pkgname, clktype}`.
- `item.footer`: `numcmt, numlike, hide_bottom_bar i, recently_liked{list[]}, reaction_info{current_reaction_id,
  top_reactions[]{id,count}}`. Also `footerv2{data{footerList[]}, tip{}}` and `comment{avt,dpn,uid,comment,comment_id,cts}`.
- `item.content`: `caption, location{}, typofeed i, typofeed_info{}, photo{photoid,thumb,origin}, photo_dimension{width,height},
  video{videoid,thumb,origin,hls,media_id}, photos[]{photoid,thumb,origin}, layout{photo_coordinates{}, original_size[]{photoId,
  width,height}}, more_photo, album{id L, thumb, theme{}}, items[]{type, content{}, layout{}}`, link fields
  (`link_title, link_image, link_href, link_source, link_desc, logo, link_media{}`), `stickerId, cateId`. There are also memory,
  zinstant, banner and ad fields.

### 4.2 Per command

| cmd | keys | parser |
|---|---|---|
| 1230 | `ver L, type i, lmore b, last_feed_id s, list[] (feed items), update_sug i`; on page 0 also `sug_video_channel[], promote_friend{}, sug_friend{}, sug_friend_video{}` | `ce9` |
| 1231 | `list[] (feed items), banner_year{.., feeds[]}, lmore b, lfid s, sug_friend{enable}`; `data` is first read as a string | `res` |
| 1232, 1236 | `feed{}` (a feed item) | `pi9` |
| 1248 | `item{}` required, `tags, content.photo{photoid,thumb,origin}, extra_info{albumId L, desc}` | `ItemAlbumMobile.I1` |
| 2030 | probably `quick_access[], limit_visible_feed_value i`; link to the parser not fully traced **[I]** | `ym1` |
| 191, 159 | `enable_recent_like i, last_cid s, rmv i, tot i, list[]` | `eo4`, `bh5.j` |
| comment item | `fid, cid, oid, avt, fun, fdn, tvb, tim, sck s, prt i, status i, uid, replyId, tdn, con s, type i, attach{}, recently_liked{}, is_like i, mapEffect[], mode i, picid s, stickerId i, photo{}` | `bh5.j` |
| 188, 156 | one comment object with the item keys above | `xoj.a` |
| 610, 611 | used for delete **[I]**; the reply body is not parsed (611's handler not found) | `ee9` |
| 614, 615, 1901 | `total_like i, list[]{uid, dpn, avt, reaction_info{id}}, lmore b, last_uid s` | `w9e.a`, `da5` |
| 189, 157, 190, 158 | body ignored; any success counts | `bv` |
| 1233 | `list` = one feed item | `ee9` |
| 1606 | `data` = one feed item | `c7a` |
| 1796, 1245 | not confirmed | |
| 2031 | `header{hasMore, page, lastAlbumId, totalSize, remain, limitVisibleValue}, albumList[], userAlbumList[]` | `jbk.a` |
| 1792 | `lastPhotoId, lastAlbumId, hasMore, page, content[]`; each entry `header{createdTime, albumId, ownerId, displayName, albumDescription, total, mediaTotal, allItems{}}, content[]{type, photoId, albumId, srcUrl, thumbUrl, duration, ownerId, createdTime}, footer{}` | `cxg`, `em9` |
| 1813 | extended profile info (keys not expanded) | `o36` |
| 1811 | profile info update; one caller ignores the body, another reads root `listUpdated[]` | `mg`, `efm` |
| 1341 | `avt, dpName, lmore b, lastStoryId s, total i, story[]` | `ilp` |
| story object | `ownerId, type i, id s, width, height, thumb, url, urlHls, serverFileId L, delayTime, viewCount, createTime L, seen b, urlShare, scaleType, privacy, status, reaction{}, location{}, viewerInfo{listViewer[]{uid,avt,dpn}, totalMoreViewers}, quickAction{}, typo_info{}, song{}, ZInstant*, cta{}` | `ev20.f` |
| 1799 | one story object | `ysg.z`, `ev20.f` |
| 10290, 10291 | a map from user id to status string | `ee9` |

Command names corrected by these parsers: 1792 is a user's photos page, 1813 extended profile info, 1811 a profile info update
(neither of the last two is about albums).

## 5. What would have to be tested to learn whether the PC/Web socket answers them

### 5.1 What is already known

- zalor can put any bytes on the websocket with no library change: `Frame::new(cmd, sub, bytes)` and `RealtimeHandle::send`.
  `request()` cannot be used: it builds JSON and waits for a `reqId`.
- An unrecognised reply would surface as `RealtimeEvent::Unknown { cmd, sub_cmd, json }`, or as `FrameError` if it is not the usual
  JSON envelope.
- The header shapes match in `cmd` and `sub` only. Android's version byte is probably 2 and its packet carries a uid and type
  fields that the web header has no room for.
- Id collisions: PC/Web 610/611 pull reactions and 614 reads "last seen reaction"; on Android the same numbers are comment lists
  and likers. PC/Web 504 clears unreads; Android uses 504 for nearby people. Never send 610, 611, 614 or 504 as a probe: the web
  server will take them as its own commands.
- Some ids do carry over (1 AUTHEN, 602 typing), so a shared backend is possible **[I]**.

### 5.2 Before any live traffic

1. Look for evidence offline: search the Zalo Web and PC bundles zalor already has for command ids 1230, 1231, 1248, 1341, 2031 and
   for feed URLs. If an official web or PC client never sends them, expect nothing.
2. Offline unit test: encode the 1230 body and check it byte for byte against section 3.1.
3. Get the account owner's explicit go-ahead. This sends traffic no official web client sends.

### 5.3 Minimal probe

- Account: a throwaway, not linked to the owner's main number or friends. No other web or PC session open (a second one triggers
  cmd 3000 and the probe loses the connection).
- Session: zalor's ordinary web QR login. Nothing else.
- Command: **1230/6**, the first timeline page. It is a read, its builder is read in full, it needs no id of another user, and no
  PC/Web command uses the number. It may mark the feed as seen on the server **[I]**, which does not matter for a throwaway.
- Body: `u8 1, i32 clientVersion, i32 dev, u8 0, i32 0, i32 20, i64 0, i64 0, i64 0, i64 0, u16 0` (48 bytes).
  `clientVersion`, `dev` and `tab` = 0 are guesses; `clientVersion` and `dev` describe an Android app inside a web session, which is
  a reason to ask before sending.
- Frame: `01 | ce 04 | 06 | body`.
- Procedure: connect, wait for AUTHEN and one ping reply, send **once**, listen for 30 seconds while logging every inbound
  `(cmd, sub, length)`, then disconnect. No retry, no resend after a reconnect, no loop over sub values or versions.
- Harness: a throwaway developer example, not part of the app or CLI. Do not commit captured account data.

### 5.4 Reading the result

| observation | meaning | next step |
|---|---|---|
| reply with cmd 1230, `error_code` 0 and feed-like `data` | the web gateway serves the feed | record the shape; repeat once on another day before building on it |
| reply with cmd 1230 and a non-zero `error_code` | the gateway routes 1230 but dislikes the request (body format, client type, permission, unverified account) | read the message; change at most one thing, by decision, not by trial and error |
| close by the server | the frame was rejected as malformed | stop. Do not reconnect and retry |
| silence for 30 s, socket still pings | unknown command dropped, or a body that did not parse: the two cannot be told apart | treat as "not available"; at most one more experiment |
| kickout, forced logout, verification prompt | the account was flagged | stop all probing |

Silence is the likeliest result [I] and does not prove the gateway lacks the feature. One possible second experiment, only after
silence: the same command with a JSON body holding the same field names plus `reqId`, since the web socket speaks JSON elsewhere.
Those field names would be guesses (the app only logs `last_feed_id_server`, `last_feed_id_local`, `feed_version`, `max_feed_id`,
`page`, `tab`).

Order after a positive 1230: 1231 for the throwaway's own uid, then 2031, then comment list 191 on the account's own post. No
write command (react, comment, post, delete) until reads have worked for days.

### 5.5 Risks

- Account flag, lock or forced re-verification for sending unexpected frames. Keep it to a throwaway and a single frame.
- Losing the web session (close, kickout).
- A misread command id could be a write on the web side. This is why the colliding ids are excluded and only one id is sent.
- Vietnamese accounts may be refused timeline access until identity verification (`social_kyc_error_*`), which would look like a
  negative result.

### 5.6 Rule: zalor never imitates a mobile login

zalor must not log in as an Android or iOS client, open the mobile TCP socket, send mobile device identifiers, or reproduce the
app's native keys, whatever the probe shows. That path can sign the owner's phone out, gets accounts flagged, and depends on
secrets inside `libnative_utils.so`. If the web socket does not answer, the feed is not available to zalor on desktop; a future
zalor Android build does not change this. The separate video channel is REST and does not depend on any of the above.

## 6. Open gaps

- Native wire layout of the Android packet, outbound compression and encryption.
- Which command feeds the stories bar as a whole (1341 is per user); story view, reaction, delete, archive and audience commands.
- Edit-post 1234, and field meanings in the write commands.
- Names of 1240, 1241, 1242, 1343, 2030, 2033 and the meaning of several ids in the comment commands.
- Which of each paired command (188/156 and so on) is for which target.
