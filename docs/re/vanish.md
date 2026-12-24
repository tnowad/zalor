# Disappearing messages (the PC client's "TTL" / "vanish")

Parity item 18. The feature is **live in the PC bundle** (not mobile-only, not dead code): the
`TTL_PICKER` modal, the info panel row, the `update_ttl` control and the countdown mark are all
reachable from the UI. Offsets below are character offsets in
`~/Projects/zalo-for-linux/app/pc-dist/compact-app-pc.6ed8ac72dac5ca3df561.js` (`PC@`), strings
are from `lazy/lang-en.*.js` / `lang-vi.*.js`.

## 1. The setting

| What | Original | Where |
|---|---|---|
| Choices | `ttl.durations = [36e5, 864e5, 7*864e5, 14*864e5, 0]` = 1 hour, 1 day, 7 days, 14 days, Never | config `C` `PC@8471278`; the picker's own default `p` `PC@9231712` (module `QFoy`) |
| Picker | modal `TTL_PICKER`, title `STR_SET_TTL`, width 336, one radio per duration, footer Confirm (`STR_CONFIRM`, disabled while the choice equals the current ttl) and Cancel; the label is `humanize(ms)` or `STR_NEVER` | `C` in module `DT7v` `PC@4961563` |
| Where it lives | info panel ("general" list) row `chat-box-info-ttl`: stopwatch icon, title `STR_VANISH_MSGS`, second line = the humanized ttl (or the reason it is disabled) | `pr`, `cs`, `ds` `PC@11628939` to `PC@11666135` |
| Row shown | `ttl.enable`, not an Official Account, not "My Documents" (`sendToMeId`); groups need `ttl.enable_group` | `cs` `PC@11666118` |
| Who may set it | 1-1: anybody (not "My Documents"); group: **creator only** (`In0l` `i`: `creatorId == uid`, deputies cannot); community: not supported (`STR_VANISH_ONLY_GROUP` on the row). Group size limit `support_group_size = Number.MAX_SAFE_INTEGER`, i.e. none | `BkFw` `g` `PC@4554364`; config `PC@8471278` |
| Denied texts | `STR_VANISH_ONLY_FOR_OWNER` (en "Only available for group owner", vi "Chỉ dành cho trưởng nhóm"), `STR_VANISH_NOT_SUPPORTED_IN_COMMUNITY` | `w` `PC@4963200` (the picker opener, shows the texts as toasts) |
| Humanize | moment `humanize({ss:1, s:60, m:60, h:24, d:31, M:12})` with locale `en-no`/`vi-no` (no "ago"/"in"), `STR_NEVER` for 0 | `qQ5U` `PC@18977791` |
| First use | a one-time intro modal (`STR_VANISH_INTRO_TIT`, `_P1`, `_P2`, `STR_GOT_IT`), remembered under the secure item `introduced-ttl` | `Q1IB` `PC@9174240` |
| Composer | when the conversation has a ttl the input placeholder is `STR_SEND_TTL_TO` ("Disappearing message to"; the name is appended in rich-text mode) | `Qt` `PC@7159632` (`STR_SEND_TTL_TO`) |

## 2. Endpoints

| Id | Call | Params | Notes |
|---|---|---|---|
| 12022 | `GET {conversation}/api/conv/autodelete/getConvers` | `{}` | answer `{convers:[{destId, isGroup, ttl, ...}]}`; at boot and after reconnect (`retry_on_reconnect_after` 36e5), up to `maxtry_renew` 10 tries with the codes `retry_codes` `[112]`. Seen in the 2026-12-06 web capture. **Answer shape unverified** |
| 12023 | `POST {conversation}/api/conv/autodelete/updateConvers` | `{threadId, isGroup (0/1), ttl, clientLang}` | `params` go in the **query string**, body `null` (`updateAutoDeleteConvers` `PC@15607121`; the thunk `M`/`U` that retries it `PC@1661761`). Retry on `error_code` 112 or 272 up to `maxtry_update` 1. Errors: 276 = the peer's app is too old (`STR_VANISH_VER_NOT_SUPPORT`, 1-1 only), 277/278/279 other refusals (statistics only), else `error_message`, else `STR_UPDATE_TTL_FAIL`. **Unverified live** |

## 3. Realtime

`ctrl` frame, `act_type` `conv_settings`, items `{act: "update_ttl", data: {threadId, isGroup, ttl,
fromId, ts, subAct, isMsgInfo}}` (`processConvSettings` `PC@14935364`, `wt`/`Mt`/`Lt`
`PC@14900263`). The handler stores the ttl for the conversation (`updateTTL` reducer) and, unless
`isMsgInfo == 0`, adds a local `MSG_INFO` message with `act: "update_ttl"` whose preview is
`STR_SET_TTL_PREVIEW` / `STR_STOP_TTL_PREVIEW`. `subAct`: 1 community unsupported, 2 zBusiness
plan ended (only for the sender), 3 group owner changed. Nothing in the bundle adds a line for
your own successful `updateConvers`, so the line for your own change comes from the control the
server pushes; zalor also adds it locally when the call succeeds and folds the echo.

## 4. The line, the separator and the mark

* Line (`ni` `PC@262620` (constants `Ja`, `Za`, `$a` = subAct 1, 2, 3 at `PC@261412`)): stopwatch icon, who (`STR_YOU_2` or the display name, bold), then
  `STR_SET_TTL_INFO` (" set the disappearing time for messages to $0$. " / vi " đã đặt thời gian
  tự xóa cho tin nhắn là $0$. ") or `STR_STOP_TTL_INFO`, then a "Change" link (`STR_CHANGE`)
  unless the viewer cannot change it. `subAct` 1, 2, 3 have their own texts
  (`STR_VANISH_NOT_SUPPORTED_IN_COMMUNITY`, `STR_VANISH_INTERRUPTION_BY_DOWNGRADE_ZBIZ_TEXT`,
  `STR_VANISH_INTERRUPTION_BY_GROUP_TRANSFER_OWNER_TEXT` / `STR_VANISH_MEMBER_GROUP_MSGS_NOT_DISAPPEAR`).
* Separator (`Ho` `PC@395326`): before the line, when no date or time separator is there, a
  centred `STR_ON_TTL_SEP` ("Disappearing messages") or `STR_STOP_TTL_SEP` ("Disappearing
  messages stopped"), as the chat item breaks `VanishModeStarted` / `VanishModeEnded`.
* Mark (`e5U2` `PC@15251925`, bubble variant `ttl-timer-message -variant-bubble`): in front of
  the send time a circle of 8 steps, `ceil(8 * remaining / ttl)` with `remaining = clamp(ttl +
  (serverTime || sendDttm) - now, 0, ttl)`, refreshed every second; tooltip `STR_DISAPPEARING_AFTER`
  ("Disappearing after $0$", vi "Tự xóa sau $0$") with the humanized remaining time (never "Never").

## 5. Deleting

`8Nax` (`PC@3464229`): `filterDBMessage` is part of every message-store read. A message with a
`ttl` is alive while `now < ttl + (serverTime || sendDttm)`; an expired one is dropped from the
read **and deleted from the stores** (`pruneByMsgs`, `enable_delete_on_filter` 1, also quotes of
it: `enable_delete_quote_on_filter` 1). The same filter is applied to chat-list previews
(`filterExpiredPreview`) and the search index results. The `ttlmsg` table keeps the ids of
expired messages so a late echo is not shown again. Messages sent after a ttl is set carry
`ttl` in their params (`buildParams` `iiq4.f`: `ttl = opts.ttl ?? 0`), voice (`voicemp3`) and
the old file call (`sharefile_full`) send no `ttl`.

## 6. In zalor

`zalor_model::vanish` (durations, humanize, expiry, event id, state), `state/chat/vanish.rs` (setting,
line, ttl by message, sweep), `zalo_client::api::vanish` (the two calls, `WithTtl`, control
parser), `crates/zalor-backend/src/real/chat/vanish.rs` (calls, control, `ttl` of sends, synced-history prune),
`zalor-ui/src/vanish_ui.rs` (row, picker, intro, line, countdown). Skipped: zBusiness (`Renew`,
locked durations), community detection (the model has no community kind), the intro image, the
"introduced" flag across restarts, `qmsgTTL` of an encrypted reply (0), the
`ttlmsg` table (expired ids are forgotten once removed).

**Check this call first on a live account.** `getConvers` (id 12022) is **unverified**: if Zalo
refuses it, answers in another shape or slowly, every chat falls back to the rules below. An
answer without `convers`, or an entry without `destId` or `ttl`, counts as unreadable and never as
"no timers".

**When a time counts as known.** The list has been read on this connection (the PC reads it again
after a reconnect), or the chat's time was told since, and no change of that chat is on its way or
unanswered. A send waits 5 s at most for that, the wait for a change included; each request is
given the same 5 s. Until then the message still counts as waiting: it can be cancelled, its chat
deleted or blocked, or the app closed, and nothing of it has left. One task reads the list, again after pauses that double from 2 s to 5 min
while it fails, and every waiting message shares that read. A list asked for before a change does
not undo it.

**Without the list**, what is known of the chat decides (`real/chat/vanish/times.rs`): the last
time told in this session or kept in the chat cache, and whether its newest text disappears.

- A sign of a timer: sent with it, and the chat says so once.
- The signs disagree, or a change got no answer: the message is held, with "Send with <time>"
  and "Send without a time limit", and the later ones of the chat wait behind it. It goes by
  itself once the list is read. A chosen time is kept for the chat, also over a restart (`outbox/<uid>.times.json`), until
  the list is read, a time is told or changed, or a newer text says otherwise. "Without a time
  limit" is not written: it ends with the run or after 24 hours, and as soon as anything newer
  in the chat shows a timer. A task's message and a forward use the answer, and fail while
  there is none.
- No sign: sent without a time limit, and the chat says once that it could not be checked. A
  timer set elsewhere, with nothing here to show it, is missed this way.

Offline the message waits for the connection. `zalor send` sends nothing if it cannot read the
list, unless given `--without-timer-check`.

**Still sent without the chat's time:** a plain forward (`ttl` 0 is inferred,
`message-actions.md`) and a bank card (the call has no `ttl` field that is known). Whether the
official client does the same is not known.

E2EE sends carry the same `ttl` in every entry: PC's `buildMsgParams` passes the send's options
to `buildParams`, which writes `ttl = opts.ttl ?? 0` (`compact-app-pc.6e40982504e66f1664fe.js`,
`iiq4.f`). **Unverified live**, including whether the server deletes such a message.
