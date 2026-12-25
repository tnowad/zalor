# Exporting chats

"Export chat" (chat details, or Settings > Data & storage) and `zalor export` write the same
files. Code: `crates/zalor-export` (the files), `crates/zalor-ui/src/export_ui` (the dialog),
`apps/zalor-cli/src/export.rs`.

## What is exported

Only what this device holds: the loaded messages (app) or the chat cache (CLI), joined with the
history synced from the phone. Files are copied only when they are on the device: downloads and
cached pictures. "Download the rest first" fetches the others one a second, up to the automatic
download size limit; the CLI fetches voice messages and files only, because it cannot tell in
which chats sharing is blocked.

Left out: disappearing messages, messages that were not sent, collections and group notes (a
group's board is not part of its messages), and, in a chat with sharing blocked, photos and
videos. The app asks Zalo where sharing is blocked before it exports; while that cannot be read
it says so and leaves pictures and videos out of every chat. The files of an encrypted chat are
copied only from their download, which is decrypted: a picture that is only in the picture
cache counts as not on this device ("Download the rest first" fetches it), and the dialog says
how many of the missing ones are such pictures. Only Zalo knows in which chats sharing is blocked, so without
`--online` the CLI leaves photos, stickers and videos out of every chat and says so.

A recalled message keeps its line without its content, and one deleted for this account is
gone: both are taken out of the synced history when the app hears of them.

## Privacy

- A hidden chat needs its PIN. The CLI can check a PIN only with `--online`, and exports,
  lists and searches nothing while it is not known which chats are hidden.
- The files are not encrypted unless a zip password is set. The app asks for a tick before an
  end-to-end encrypted chat is exported without one. The CLI does not know which chats are
  encrypted and says so.
- A zip password uses WinZip's AES-256 format (AE-2), which 7-Zip and WinZip open. The file
  names inside the zip are not hidden, so chats and attached files are only numbered there
  (also with initials).
- The app lock guards the app's window. It does not guard the CLI, which reads the same files
  as any program of this user can.
- Everything from a message is escaped. The pages carry a Content-Security-Policy that allows no
  script and nothing from the network. A sender's web or script file gets `.txt` added to its
  name, and a program `.bin`.

## Layout

```
index.html, page-2.html, ...   2000 messages a page
chat.txt
chat.json
media/00001.jpg, 00002-report.pdf, ...
```

Several chats: `index.html` lists them, and each has these files in `chats/001-<name>/`.
With a zip password or initials these are `chats/001/` and `media/00002.pdf`.

A folder export is written only into a new or empty folder; a cancelled or failed export is
removed (only the files it wrote). Until everything is written each file's name ends in
`.part`, and a zip is `name.zip.zalor-part`, so that what a crash leaves does not pass for an
export.

## `chat.json`: `zalor-chat-export`, version 1

`zalor history --json` prints the same document. A change that breaks readers raises the
version; new fields may appear without it.

```
{"format":"zalor-chat-export","version":1,"exported":"RFC 3339",
 "chat":{"id":"u:123"|"g:456"|null,"name":"...","group":false},
 "messages":[{
   "id":"server id"|null, "time":"RFC 3339", "time_ms":0, "sender":"name", "mine":false,
   "system":false, "kind":"text", "text":"...",
   "reply_to":{"sender":"...","text":"..."},
   "reactions":[{"icon":"...","count":1,"by":["name"]}],
   "attachment":{"name":"...","size":0,"duration_ms":0,"path":"media/..."|null,
                 "missing":false}
 }]}
```

`kind` is one of `text`, `image`, `gif`, `video`, `voice`, `file`, `sticker`, `call`, `link`,
`contact`, `location`, `poll`, `todo`, `notice`, `recalled`, `card`, `unsupported`.
`reply_to`, `reactions` and `attachment` are absent when there is none. `system` marks lines of
the app or the server. With initials, ids are `null`. No media address is included.

## Other CLI documents

`zalor chats --json` (`format` `zalor-chats`, version 1) has `source` (`device` or `zalo`) and
`chats`: `id`, `kind` (`user`, `group`, `self`, `stranger`, `strangers`), `name`, `unread`,
`marked_unread`, `pinned`, `other_tab`, `hidden`, `last_time_ms`, `last_time`, `last_message`.

`zalor search --json` (`zalor-search`, version 1) has `hits`, newest first: `chat_id`, `group`,
`chat`, `id`, `time_ms`, `time`, `sender_id`, `sender`, `mine`, `text`.

## Not done

- A message deleted "only for me" or recalled while no version of the app that records it was
  signed in (or before this one) can still be in the synced history.
- Initials replace names of senders, mentions, reactions, quoted cards and system lines, not
  names that a person typed into a message or a file name in the text. A name that only the
  server's own sentence spells, of someone this device does not know, stays.
- A poll is exported as its question and events, without the options and votes.
- The message history ([history.md](history.md)) is read too, over the synced copy; what was
  removed or disappears is left out.
