# Official Accounts, templates, My Cloud and system lines

Sources: the Zalo PC bundle (`app/pc-dist/compact-app-pc.6ed8ac72dac5ca3df561.js`; `@N` is a
byte offset in it), its CSS, and `lazy/lang-{vi,en}.*.js`. All were read only, and no code was
copied. Counts come from the local Sync V2 store (`~/.local/share/zalor/history/<uid>/`) and are
counts and keys only. **[V]** = verified in the bundle or the store, **[I]** = inferred.

## 1. Message types (the official enum, `@~1697214`) [V]

| msgType | Internal name | zalor |
|---|---|---|
| `chat.list.action` | MSG_OA (21) | `Template` (OaList) |
| `chat.recommended` + `recommened.link` | MSG_CONTACT (6) link | `Link` card |
| `chat.recommended` + `recommened.user`/`.vip` | contact card | `Contact` |
| `chat.recommended` + `recommened.misscall/calltime/...` | call log | `Call` |
| `chat.ecard` | MSG_ECARD (25), standalone | `Template` (Ecard) |
| `chat.webcontent` / `.v2` | ZINSTANT (52 / 53) | `Template` (Widget), or `Notice` when text only |
| `webchat` + `action: "msginfo.actionlist"` | MSG_INFO_CHAT (-1909) | `Notice` |
| anything else | MSG_UNKNOWN (-3) | generic `Template` if it has a title, text, picture, link or button; else `Unsupported` |

Phone (Sync V2) numeric types: **15** → `chat.list.action` (the parts are `meta.attachs`), **24**
→ `chat.webcontent`, **53** → `chat.webcontent.v2`. Before this change, 15 showed as `sync.15`
and 24 / 53 as `chat.link`.

## 2. Shapes and layouts

### `chat.list.action`: an OA list (module `9hee`, `@3770000`) [V]

```
[{"type":"l.a.header.only|l.a.header.full|l.a.child.full","title","description","thumb","href",
  "action":"action.open.inapp|action.open.popup|action.open.logindevices|…","params":"{\"data\":…}"}]
```

- The card (`card--oa`) is 360 px wide and has no bubble.
- **Header** (`l.a.header.*`): a banner of `thumb` (at most 360 x 232, cover, 8 px radius), then
  `title` (weight 500), then `description` (newlines kept).
- **Child** (`l.a.child.full`): a row with a divider above it, a 50 x 50 cover thumbnail on the
  left, and `title` vertically centred.
- **Clicks:** `""` or `action.open.inapp` opens `href`. `action.open.popup` opens a server popup
  (`params.data`). Other actions, such as `action.open.logindevices`, do nothing on PC.
- **Chat-list preview:** the header's title.

Local store: 7 messages, all from the "Zalo" system OA. Each has a header and a child part, with
action `action.open.logindevices`.

### `chat.ecard` [V] (`genLayout1` / `genLayout2`)

- **Fields:**
  - `href` is the background picture;
  - `thumb` is the avatar (67 px round);
  - `title` and `description` are the text;
  - `params.actions[].name` are the buttons;
  - `params.previewTxt` is the preview, else "[Ecard]";
  - `type` 0 to 6 says what the card is for: birthday, friend accepted, group joined, and so on.

### `chat.webcontent` (zinstant) [V]

- The official client downloads the template from `params.item.data_url`. If that fails, it
  shows "Loading content failed" and a Retry link.
- zalor shows the template's fallback text instead: `params.customMsg.msg[lang]` with each
  `%N$s` replaced by `highLightsV2[N-1].dpn`. The buttons come from `customMsg.actions[]`
  (`actionLabelv2[lang]`), opened when `actionData` is a web link.
- If there is no `customMsg`, the text comes from `item.bundle_data.description_*`.
- The preview is that text, else "[Media]".

### `msginfo.actionlist` and admin deletes [V]

- `params.msg[lang]` plus `highLightsV2`. The `%N$s` substitution works as for zinstant.
- The official client drops `" ."` and trims the result.
- zalor applies the same substitution to `params.msg`, `customMsg.msg` and
  `custom_message.msg`.

### Unknown types [V]

- The official client does not draw them in the chat at all: the renderer's `default` returns
  null.
- The chat-list preview and quotes show:
  - vi: "[Tin nhắn chưa hỗ trợ ở phiên bản hiện tại]"
  - en: "[Unsupported message]"
- zalor shows a generic card when the content has any card fields (title, description,
  thumb/thumbUrl/image, href/url/link, and `params.actions`/`buttons`). Otherwise it shows its
  muted "Unsupported message" line. It never shows raw JSON or tags.

## 3. My Cloud / My Documents (send2me) [V]

- **Identity:** a pseudo account, `send2me_id` of the login info. This is not the account's own
  uid. It is stored in `Session::send2me_id`.
- **Name:** the server's `send2me_name {VI, EN}`. The UI strings call it "Cloud của tôi" /
  "My cloud". zalor keeps "My Documents", the legacy name.
- **Icon:** `MyDocs_24_*` / `Cloud_24_*`. zalor draws a blue tile with a cloud icon.
- **Header subtitle**, in place of last-seen:
  - vi: "Lưu và đồng bộ dữ liệu giữa các thiết bị"
  - en: "Save and sync data across devices"
- The official client also has a "My Cloud" file manager (filters All / Photos / Files / Video /
  Voice). Apart from that, the conversation is laid out as a normal chat.

## 4. Official Account header [V]

- **Is it an OA?** Profile `type >= 1` and the id is not a group (`isOATypeAsync`).
- **Is it verified?** Take `type.toString(2)`: it is verified when the string has 3 or more
  characters and the one at index 2 is `'1'` (`isOAVerifiedByInfo` `@11142935`). zalor
  implements this as `compose::oa_verified`.
- **Header and list row:**
  - a `Verified_24_Filled` badge on the avatar;
  - no online dot;
  - no last-seen line.
- "Official account" is STR_OA.
- I found no OA bottom-menu or follow API in the PC bundle.

## 5. zalor implementation

- **Parsing:** `crates/zalo-client/src/content/template.rs` (`oa_list`, `ecard`, `widget`,
  `generic`, `substitute`). The sync mapping is in `crates/zalo-client/src/sync2/convert.rs`.
- **Model:** `zalor_model::Template`, as `MessageBody::Template(Box<Template>)`.
  `SpecialChat::{MyCloud, Official {verified}}` lives on `Conversation`.
- **UI:**
  - `crates/zalor-ui/src/messages/template_card/mod.rs` draws the banner, text, rows, e-card avatar and
    buttons. Only parts with a web link are clickable.
  - `crates/zalor-ui/src/conversation/special_chat.rs` draws the cloud tile, the verified badge and the
    subtitles.

## 6. Card actions and quick replies

Sources: the PC's zinstant command handler (chunk `54.*.js`, `case SHOW` and after) and Android
26.12.01 (`defpackage/h04.java`, `jwk.java`, `kku.java`, `gfv.java`). Read only, not captured.

- `action.query.show`: the data string is sent as an ordinary text into the conversation.
  `.v2` data is `{querySrc, query, content:[{type:"webchat", data:{msg}}]}`; the PC also reports
  the click (`sendActionShowHide`), which zalor does not.
- `action.query.hide[.v2]`: a message the sender does not see. Not implemented.
- `action.open.profile` / `follow.oa` / `open.chat`: an id, or `{id}`. `open.phone` / `open.sms`:
  `{phoneNumber, content}`. `copy.clipboard`: `{content}`.
- `quickReply`: a top-level `[{title, actionType, actionData}]` on a message; Android offers at
  most five, using the same actions.
- Follow and unfollow are Android socket commands 504 and 505; no HTTP call is known.
