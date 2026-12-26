# Background work

Everything that runs beside a frame or a request: what it writes or says, and what ends it at
sign-out, at quit and at a change of account. The rule: after a sign-out nothing is written, sent
or announced for that account, and an account that signs in again gets nothing of the earlier
sign-in.

A job that must obey it uses one of:

- in the backend's session: `Live::fence` (`run`, `write`, `send`); requests stop by
  themselves;
- elsewhere: `cache::sign_outs` when the job is asked for, then `cache::unless_signed_out`
  around each write (`cache::stop_at_sign_out` to be told at once). These also see
  `zalor logout` of another process.

The number is how many places in the file start a thread or task, or are called by the platform.
`tests/background_jobs.rs` of `zalor-backend` fails when a file gets one more or one less: add
the row, or update it, after thinking through the three columns.


## Backend: requests of one sign-in (detached tokio tasks over `Live`)

| File | Jobs | What | Writes or announces | Sign-out | Quit | Change of account |
|---|---|---|---|---|---|---|
| `crates/zalor-backend/src/cache/sealed.rs` | 1 | The key of a sealed chat cache, asked before the window opens and waited for 5 s at most | The secret store | A late answer registers the key and nothing else; not after a sign-out | The answer is lost with the process | Per uid |
| `crates/zalor-backend/src/real/account/account_security.rs` | 1 | Security checks | Requests to Zalo, events to the model | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/account/auto_reply.rs` | 1 | Auto reply settings | Requests to Zalo, events to the model | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/account/catalog.rs` | 2 | Catalog calls; photo preparation | Requests to Zalo, events to the model | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/account/privacy.rs` | 1 | Privacy settings | Requests to Zalo, events to the model | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/chat/actions.rs` | 5 | Forward, recall, delete, add members | Sends to Zalo; events | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/chat/chat_list.rs` | 8 | Chat list actions, reloads, labels; making the missing search signatures 45 s after sign-in (not after sign-out: `Files::signed_out`) | Requests to Zalo, events to the model | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/chat/row_sync.rs` | 2 | Row changes and nicknames | Requests to Zalo, events to the model | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/chat/social.rs` | 5 | Reactions and pins | Sends to Zalo; events | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/chat/translate.rs` | 1 | Translation | Requests to Zalo, events to the model | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/chat/vanish.rs` | 1 | Disappearing times | Requests to Zalo, events to the model | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/chat/voice_text.rs` | 1 | Voice to text | Requests to Zalo, events to the model | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/composer/gif.rs` | 2 | GIF search and send | Sends to Zalo; events | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/composer/link.rs` | 2 | Link preview and send | Sends to Zalo; events | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/composer/mod.rs` | 11 | Rich text, stickers, quick messages | Sends to Zalo; events | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/composer/stickers.rs` | 7 | Sticker catalogue; its store is written under the fence | Requests to Zalo, events to the model | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/contacts/avatar_renew.rs` | 1 | Friend avatar renewal | Requests to Zalo, events to the model | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/contacts/mod.rs` | 2 | Contacts and requests | Requests to Zalo, events to the model | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/contacts/my_profile.rs` | 3 | Own profile and avatar | Requests to Zalo, events to the model | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/groups/group_admin/mod.rs` | 1 | Group administration | Requests to Zalo, events to the model | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/groups/group_avatars.rs` | 1 | Group avatars | Requests to Zalo, events to the model | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/groups/group_cache.rs` | 2 | Group information refetch | Requests to Zalo, events to the model | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/groups/group_create.rs` | 3 | Group creation | Requests to Zalo, events to the model | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/groups/group_invite.rs` | 1 | Group invitations | Requests to Zalo, events to the model | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/groups/group_tools/events.rs` | 4 | Polls and notes after an event | Requests to Zalo, events to the model | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/groups/group_tools/mod.rs` | 2 | Group tools and their timer | Requests to Zalo, events to the model | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/e2ee/mod.rs` | 4 | Key refreshes and lookups; the key store stays at sign-out by design | Key store, requests, events | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/e2ee/off.rs` | 1 | Turning encryption off | Requests to Zalo, events to the model | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/e2ee/sessions.rs` | 1 | Prekey actions | Requests to Zalo, events to the model | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/e2ee/shared.rs` | 1 | Waits for another zalor process to let the key store go | Wakes the sender of held messages; takes the lock only to free it | What is held goes under the fence | Ends with the process | Per sign-in |
| `crates/zalor-backend/src/real/e2ee/setup.rs` | 1 | Encryption setup | Requests to Zalo, events to the model | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/live.rs` | 3 | Name lookups, list cache write (writer closed at sign-out) | List cache, requests, events | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/chat/name_queue.rs` | 1 | Looks up the names of senders who arrive without one, a batch at a time | Requests to Zalo, profiles to the model | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |

## Backend: tasks with a stop of their own

| File | Jobs | What | Writes or announces | Sign-out | Quit | Change of account |
|---|---|---|---|---|---|---|
| `crates/zalor-backend/src/real/session/phone_sync.rs` | 1 | The chat list loaded again after a phone sync, for the pictures and names of the rows it added | Requests to Zalo, the list cache, events to the model | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/session/commands.rs` | 22 | Load, send, download, group dial, the group list check, reading a cached photo for its words (memory only); recent searches are awaited by the command loop; the save of what is kept for writing is awaited too | Sends, files of the account, events | Downloads fenced or aborted; requests refused; events dropped | Runtime ends | Earlier sign-in muted |
| `crates/zalor-backend/src/real/session/switch.rs` | 7 | Accounts: list and park them, fetch the next one's key, read its cache, stop an ended sign-in's writes | Login store, the accounts' files, events | Awaited by the command that asked; nothing runs on after it | Same | Removal waits for the writes, then deletes |
| `crates/zalor-backend/src/real/session/sign_in.rs` | 24 | Start-up cleanups, store loads, login flows, the key of what is kept encrypted (and, when it comes late, the drafts it opens), the sign-in's long tasks (receipts, key store watch, sync, calls) | Session, account files, events | Login and long tasks aborted or their channel closed (`end_session`); a finished login still queued is dropped | Same | Same |
| `crates/zalor-backend/src/real/session/runner.rs` | 3 | Looks for `zalor logout` every 5 s; removes the files, and the imported messages when asked | Removes | Is the sign-out | A removal cut short is finished at the next start (`signed-out/`) | Per uid |
| `crates/zalor-backend/src/real/session/events.rs` | 1 | Pins after an event | Events | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/session/maintenance.rs` | 1 | Periodic maintenance | Requests, account files under the fence | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/outbox/mod.rs` | 2 | Queue file writes; copy removal | `outbox/` | Writer closed and waited for | What was queued stays for next start | Per uid |
| `crates/zalor-backend/src/real/outbox/others.rs` | 1 | A note for the copy of zalor that sends (thread of its own) | `outbox/<uid>.stop/`, events | Events dropped (`Fence::send`) | Waited for (`taking_back`) | Per uid |
| `crates/zalor-backend/src/real/outbox/pump.rs` | 10 | Sending task, one send per message, attachment copies, removing a copy opened for its send | Sends, `outbox/`, events | Task aborted, sends dropped by `Fence::run`; a copy stops between pieces and is waited for | A half copy is swept at the next start | Per uid; earlier sign-in muted |
| `crates/zalor-backend/src/real/outbox/take_back.rs` | 1 | The write of a take-back (thread of its own) | `outbox/`, events | Writer closed; events dropped (`Fence::send`) | Waited for (`taking_back`) | Per uid |
| `crates/zalor-backend/src/real/attach/mod.rs` | 16 | Attachment preparation and upload | Uploads, sends, events | Requests refused; events dropped | Runtime ends | Earlier sign-in muted |
| `crates/zalor-backend/src/real/attach/video.rs` | 1 | Video poster | Temporary data | Result goes into a refused send | Runtime ends | Same |
| `crates/zalor-backend/src/real/call/mod.rs` | 1 | Call signalling worker | Call requests | `calls` dropped, which hangs up | Runtime ends | New task per sign-in |
| `crates/zalor-backend/src/real/call/audio.rs` | 1 | Call audio thread | Microphone and speaker | Ends with the call | Ends with the process | Same |
| `crates/zalor-backend/src/real/chat/gallery.rs` | 3 | Lists shared items, compares downloaded pictures, forwards and deletes a selection | Requests to Zalo, events to the model | Requests refused (`ApiClient::with_end_check`); events dropped (`Fence::send`) | Runtime ends | Earlier sign-in muted at the new one |
| `crates/zalor-backend/src/real/call/output_watch.rs` | 1 | Looks at the sound output once a second during a call (Linux runs `pactl` or `pw-dump`) | Nothing of an account | Ends with the call | Ends with the process | Same |
| `crates/zalor-backend/src/real/chat/local_history.rs` | 3 | Reads and searches the history | History files (not after sign-out: `Files::signed_out`) | Waits for nothing; writes refused | Runtime ends | Per uid |
| `crates/zalor-backend/src/real/chat/vanish/times.rs` | 2 | Reads and tells disappearing times | Cache read, requests | Requests refused; events dropped | Runtime ends | Per sign-in |
| `crates/zalor-backend/src/real/e2ee/attach.rs` | 1 | Attachment encryption | Temporary data | Upload refused | Runtime ends | Same |
| `crates/zalor-backend/src/real/e2ee/reopen.rs` | 1 | Reopening held messages | Key store | Events dropped | Runtime ends | Earlier sign-in muted |
| `crates/zalor-backend/src/real/files/autodl.rs` | 3 | Automatic and kept downloads | `media/<uid>/`, index | `Fence::run` and `Fence::write` | Aborted; partial files swept at start | Per sign-in |
| `crates/zalor-backend/src/real/files/decrypted.rs` | 1 | Decrypts a download | Temporary file, removed on drop | Its task is fenced | Swept at start | Same |
| `crates/zalor-backend/src/real/files/media.rs` | 3 | Picture cache reads and writes | Shared picture cache | `Fence::write` | Aborted | Shared cache, removed at sign-out |
| `crates/zalor-backend/src/real/files/mod.rs` | 5 | File save and open | User's folder, `media/<uid>/` | `Fence::write`, tracked and fenced | Partial files swept at start | Per sign-in |
| `crates/zalor-backend/src/real/files/tasks.rs` | 2 | The registry of cancellable downloads | - | `fenced` | Aborted | - |
| `crates/zalor-backend/src/real/composer/emoji.rs` | 1 | Emoji sheet, public; tried again with backoff until the full one is there | Shared cache, event | Not of an account | Runtime ends | Not of an account |
| `crates/zalor-backend/src/real/todo/mod.rs` | 6 | To-do board and setting | `todo/`, session, events | `Fence::write`; session not saved after `zalor logout` | Runtime ends | Per sign-in |
| `crates/zalor-backend/src/real/stores/draft_store.rs` | 1 | Draft file writes | `drafts/` | Writer closed and waited for | Last write may be lost | Per uid |
| `crates/zalor-backend/src/real/stores/versions_live.rs` | 2 | List versions writes | `settings-cache/` | Writer closed and waited for | Last write may be lost | Per uid |

## Backend: outside the session

| File | Jobs | What | Writes or announces | Sign-out | Quit | Change of account |
|---|---|---|---|---|---|---|
| `crates/zalor-backend/src/backend.rs` | 1 | The thread the runner lives on | - | - | `Shutdown` | - |
| `crates/zalor-backend/src/service.rs` | 1 | systemd watchdog ping | Nothing of an account | - | Ends with the process | - |
| `crates/zalor-backend/src/cache/history/index.rs` | 1 | Parallel reads of the history for a search | - | Scoped: ends with the search | - | - |
| `crates/zalor-backend/src/cache/store.rs` | 1 | Parallel reads of the cache at start | - | Scoped: ends at once | - | - |
| `crates/zalor-backend/src/video.rs` | 4 | Camera, decoder and frame pump of calls and players | Frames to the screen | Ends with the call or the player | Ends with the process | Dropped with the views |
| `crates/zalor-backend/src/storage.rs` | 3 | Storage page jobs | Deletes account files; report | Report and outcome not published | Cut short; deleting again is harmless | Report only for the sign-in that asked |
| `crates/zalor-backend/src/backup/auto.rs` | 4 | Schedule thread, backup jobs, requests before the first look | Setup, secret store, backup folder, failure notice | Every write is under `unless_signed_out`; a backup named meanwhile is removed | A `.part` file is noted and removed at the next start | Job is bound to one sign-in |

## Desktop app

| File | Jobs | What | Writes or announces | Sign-out | Quit | Change of account |
|---|---|---|---|---|---|---|
| `apps/zalor/src/backup/runner.rs` | 2 | Imported history follower; export, restore and import jobs | History, settings, the user's export file, status | Writes under `unless_signed_out`; no outcome told | `.zalor-part` beside an export is overwritten next time | Bound at the click to the account |
| `apps/zalor/src/desktop.rs` | 1 | Moves the stored login between file and keyring | Secret store, session file | Under the session store's lock | Atomic writes | The stored session only |
| `apps/zalor/src/fake.rs` | 1 | Demo mode | Fake events | - | - | - |
| `apps/zalor/src/launcher_search.rs` | 1 | Desktop search provider | Chat names to the desktop | Answers from the model, which is emptied; off while locked | Ends with the process | Same |
| `apps/zalor/src/main.rs` | 1 | Refreshes the start-at-login entry | Autostart entry | Not of an account | - | - |
| `apps/zalor/src/saver.rs` | 1 | Watches power and data saving | Nothing of an account | - | - | - |
| `apps/zalor/src/startup/autostart.rs` | 1 | Start at login (Flatpak) | Setting | Not of an account | - | - |
| `apps/zalor/src/startup/launch.rs` | 1 | Later launches handed to this one | Requests to the window | Links are applied to the model, which knows no chat | Ends with the process | Same |
| `apps/zalor/src/startup/signals.rs` | 1 | Unix signals | Quit request | - | - | - |
| `apps/zalor/src/startup/single_instance.rs` | 3 | Listens for other launches | - | Not of an account | Socket released | - |
| `apps/zalor/src/system/mod.rs` | 2 | Appearance and do-not-disturb | Nothing of an account | - | - | - |
| `apps/zalor/src/system/network.rs` | 1 | Network changes | `NetworkChanged` | Ignored without a connection | - | - |
| `apps/zalor/src/system/session.rs` | 5 | logind sleep, lock and shutdown; screen saver signals and which of those services run | Commands (lock) and whether a screen lock can be seen | Ignored without a session | - | - |
| `apps/zalor/src/media/inhibit.rs` | 1 | Keeps the screen awake in calls | Nothing of an account | Ends with the call | Released with the process | - |
| `apps/zalor/src/media/mod.rs` | 1 | Pauses other players in calls | Nothing of an account | Ends with the call | - | - |
| `apps/zalor/src/media/mpris.rs` | 1 | Media keys and now playing | Title of what plays | Follows the status, emptied with the model | Name released | Same |
| `apps/zalor/src/global_keys/portal.rs` | 1 | Global shortcuts | Requests to the window | Not of an account | - | - |
| `apps/zalor/src/notify/toaster.rs` | 1 | The gallery's once-a-day note | A fixed sentence, no chat, no picture | Not of an account's content | Ends with the process | - |
| `apps/zalor/src/tray/linux.rs` | 3 | Tray icon and menu | Unread count | Follows the status | Removed | Same |
| `apps/zalor/src/tray/xembed.rs` | 1 | The X11 tray icon and its menu | Unread count, unread chats' names (none while locked) | Follows the status | Removed | Same |
| `apps/zalor/src/bar_status.rs` | 1 | The unread status for status bars, on the session bus | Unread count, and chat names while every preview is on | Signed out: count 0, no names | The name is released with the process | The next status replaces it |
| `apps/zalor/src/notify/dbus.rs` | 6 | Notification clicks, activation tokens, replies, the badge and the watcher that sends it again to a restarted launcher (the sixth is a test's) | Notifications, badge | `Msg::SignedOut` closes them; badge 0 | Ends with the process | Same |
| `apps/zalor/src/notify/mod.rs` | 1 | The notifier thread | Notifications, sounds | `Msg::SignedOut` clears what waits and closes what shows | Ends with the process | Same |
| `apps/zalor/src/notify/sound.rs` | 2 | Sounds and ringtone | Sound | Ringing stopped | Ends with the process | - |
| `apps/zalor/src/update/mod.rs` | 1 | Update checks | Nothing of an account | - | - | - |

## Command line (one command per process)

| File | Jobs | What | Writes or announces | Sign-out | Quit | Change of account |
|---|---|---|---|---|---|---|
| `apps/zalor-cli/src/bar.rs` | 1 | `zalor bar` for i3blocks: left clicks read from stdin | Asks the app to show or hide its window | Nothing of the account | Ends with the process | - |
| `apps/zalor-cli/src/export.rs` | 1 | Ctrl+C for an export | Export | Not seen: `zalor export` reads what is there and ends | Partial files removed | - |
| `apps/zalor-cli/src/login.rs` | 1 | Saves the session | Session | - | - | - |
| `apps/zalor-cli/src/sync.rs` | 2 | Progress and Ctrl+C of a sync | History | Not seen: `zalor logout` in another terminal does not stop it; the app removes the files again at its next start | Ends with the process | - |

## Android callbacks

| File | Jobs | What | Writes or announces | Sign-out | Quit | Change of account |
|---|---|---|---|---|---|---|
| `apps/zalor-android/src/alarms.rs` | 1 | Hands the reminder times to the system's alarms | Times only, never words | Emptied with the model: the alarms are cancelled | The alarms stay, to remind while closed | Same |
| `apps/zalor-android/src/backups.rs` | 1 | Folder picked for backups | Setup, through `AutoBackup::request` | Request dropped: nobody is signed in | - | Bound to the followed sign-in |
| `apps/zalor-android/src/chat_windows.rs` | 3 | A chat window is created, or the last one closes; a bubble or the last chat head goes | With no main window, the process may end | Every window closes, and one left from before is not followed | Ends with the process | Closes the windows first, so that none brings the app back |
| `apps/zalor-android/src/guard.rs` | 2 | App lock changes | Lock state | Not of an account | - | - |
| `apps/zalor-android/src/notify/mod.rs` | 6 | Attach, foreground, a notification tap, network, wake | Requests to the model | A tap on a chat the model no longer has does nothing | Service stopped with the process | Same |
| `apps/zalor-android/src/notify/messages.rs` | 6 | Notification reply, mark as read, like, mute, dismiss, cancel transfers | Requests to the model | Notifications cancelled (`mobile_notify`); a request for a chat the model no longer has does nothing | Ends with the process | Same |
| `apps/zalor-android/src/notify/calls.rs` | 12 | Call notification and call screen buttons, "Call back", picture-in-picture, the system's call handling (hold, mute, route changes) | Call requests to the model | A call the model no longer has does nothing; "Call back" waits a minute at most and only for a chat the model has | Call service and ringing stopped | Same |
| `apps/zalor-android/src/notify/heads.rs` | 3 | Chat heads attach; a head is closed by the user; which one is open | The chat loses its head | Every head goes, and which chats had one is forgotten | Ends with the process | Same |
| `apps/zalor-android/src/notify/home.rs` | 4 | Home screen attach; a link or app shortcut opens the app; the mute tile; giving the home screen again after a refusal | A launch request; the time message notifications are muted until | Requests kept until someone signs in; the mute ends, widgets and shortcuts lose every chat | What the home screen was last given stays, with when it was | Same |
| `apps/zalor-android/src/platform.rs` | 13 | Power watcher; picked, shared, pasted and dropped files; keyboard and clipboard content; where a drag from another app is; which bubble or chat head panel is in front, for its pickers | Copies in the app cache | Held shares dropped (`follow_account`); copies removed | Copies removed at start | Dropped with the account |
| `apps/zalor-android/src/surface/mod.rs` | 19 | The view of a chat bubble or chat head: its surface, touches, keyboard, screen reader, Back, whether it is in front, silencing what plays in it, the system's font size, and whether a chat may be shown at all | Input to that surface, which draws one chat | The surface is told to close (`AccountGone`) | Ends with the process | Stays with the running process while the bubble is open |
| `apps/zalor-android/src/headless.rs` | 5 | `HeadlessStart`, on a service's own thread: after Android ended the process, a reboot with the setting on, or a button pressed with nothing running | Starts the same runtime, once per process; refused after 3 starts in 10 minutes | Never starts: there is no session to read | The process is gone; nothing starts after Quit or "Disconnect" | Stays in the running process |
| `apps/zalor-android/src/runtime.rs` | 7 | The activity closing, "Disconnect", the thread that ends the process and the limit on it, a look after a bubble, head or playback ends, the second look 10 s after nothing was found | Stops the client | Signed out with no activity: the client is stopped and the process ended | Stops the client, then ends the process | Stays in the running process (`notify`, the backend) |
| `apps/zalor-android/src/voice_controls.rs` | 7 | Media controls of a voice message behind another app, the thread that follows it, and fetches the next one | Play, pause and seek in the player; asks the backend for the next voice message | Playback is stopped when the account leaves (`UiApp`), and no longer fetches | Ends with the process | Same |
| `apps/zalor-android/src/video_float.rs` | 2 | Picture-in-picture buttons of a video, another app taking the sound, the window going out of sight | Play, pause and seek in the video player; stops its sound | The player is closed with the account (`UiApp`), and nothing floats signed out | Ends with the process | Same |
| `apps/zalor-android/src/media/audio.rs` | 3 | Call audio frames | To the call | Ends with the call | - | - |
| `apps/zalor-android/src/media/mic.rs` | 1 | Reads the microphone for a voice message | Samples of the recording, in memory | Ends when the recording is dropped; the drop waits for it | Ends with the process | - |
| `apps/zalor-android/src/media/camera.rs` | 2 | Camera frames | To the call or scanner | Ends with the view | - | - |

## Shared UI

| File | Jobs | What | Writes or announces | Sign-out | Quit | Change of account |
|---|---|---|---|---|---|---|
| `crates/zalor-ui/src/app/model.rs` | 2 | The model thread and reminders | Events to the model, reminder notifications | The model forgets the account; reminders are rescheduled from it | Ends with the process | Same |
| `crates/zalor-ui/src/calls/call_devices_ui.rs` | 1 | Lists and tests call devices | Nothing of an account | Ends with the view | - | - |
| `crates/zalor-ui/src/settings/move_ui.rs` | 2 | Looks for the code in a camera picture; the save dialog | Nothing | The result is dropped with the card | Ends with the process | Card closed |
| `crates/zalor-ui/src/shell/mod.rs` | 1 | Quit watchdog | - | - | Is the quit | - |
| `crates/zalor-ui/src/export_ui/dialog.rs` | 3 | Save dialog, preparing and writing an export | The user's export file | Stopped at the sign-out (`LocalData::watch`), refused at its end (`commit`) | `.zalor-part` or `.part` files may stay beside the chosen name | Dialog and job dropped |
| `crates/zalor-ui/src/contacts/tidy.rs` | 1 | vCard save dialog | The user's file | Not written if the account left (`leaving`) | - | Same |
| `crates/zalor-ui/src/diagnostics/page.rs` | 2 | Self checks and report save | The user's file | Report not written if the account left | - | Page reset |
| `crates/zalor-ui/src/account/app_lock_ui.rs` | 1 | PIN key derivation | Result to the lock view | Result applies to the device's lock | - | - |
| `crates/zalor-ui/src/account/my_profile_ui.rs` | 1 | Loads a picked avatar | Memory | View reset | - | View reset |
| `crates/zalor-ui/src/settings/settings_ui.rs` | 1 | Backup file dialogs | Answer to the settings dialog | Dialog reset: the answer is lost | - | Same |
| `crates/zalor-ui/src/settings/storage_ui.rs` | 1 | Folder dialog | Same | Same | - | Same |
| `crates/zalor-ui/src/settings/auto_backup.rs` | 1 | Folder dialog | Same | Same | - | Same |
| `crates/zalor-ui/src/attach/pick.rs` | 1 | File dialogs for attachments | Paths to the composer | `AttachUi::set_account` drops them | - | Same |
| `crates/zalor-ui/src/attach/editing.rs` | 1 | Loads a picture to edit | Memory | Editor dropped | - | Same |
| `crates/zalor-ui/src/attach/video_edit.rs` | 1 | Trims a video | Temporary copy | Editor dropped; temporaries removed | Removed at start | Same |
| `crates/zalor-ui/src/attach/videos.rs` | 1 | Looks into videos before sending | Memory | Probes dropped | - | Same |
| `crates/zalor-ui/src/conversation/chat_bg.rs` | 1 | Loads a chat background | Memory | View reset | - | Same |
| `crates/zalor-ui/src/gallery/worker.rs` | 1 | Makes the gallery's lists | Lists in memory | A list for another account is not shown | Ends with the process | Same |
| `crates/zalor-ui/src/groups/todo_ui/agenda/files.rs` | 1 | Calendar file save dialog | The user's file | The text was made at the click | - | Same |
| `crates/zalor-ui/src/messages/send_to.rs` | 1 | Previews of the pictures about to be sent | Textures of the dialog | Dialog dropped | Lost | Dialog dropped |
| `crates/zalor-ui/src/media/mod.rs` | 1 | Picture decoders | Textures in memory, by URL | Shown only where the model asks | - | Same |
| `crates/zalor-ui/src/media/qr_scan.rs` | 1 | Scans a picture or screen for a code (the phone's camera is read on the frame, and closed at a lock) | Result to the scanner view | View reset | - | Same |
| `crates/zalor-ui/src/media/voice.rs` | 1 | Voice recorder | Recording in memory | `drop_recording` | Lost | Same |
| `crates/zalor-ui/src/host/render.rs` | 1 | The render thread of chat surfaces (Android bubbles); waits until there is something to draw | Frames; a surface in front marks its chat read | Surfaces close, drawing nothing | Ends with the process | Draws only surfaces on screen |
| `crates/zalor-ui/src/platform/android_a11y.rs` | 3 | TalkBack and mouse input from Android | Input to the window; reads only what is drawn | Follows the views | Ends with the process | Same |
| `crates/zalor-ui/src/platform/android_window.rs` | 8 | Insets, fold, back and low memory from Android | Nothing of an account | - | Ends with the process | - |
| `crates/zalor-ui/src/stickers/emoji_art/mod.rs` | 1 | Decodes the emoji sheet for one context | A texture in that context | Not of an account | Ends with the process | Not of an account |
| `crates/zalor-ui/src/stickers/maker/mod.rs` | 1 | Reads a picture for a new sticker | Memory | Dialog dropped: the picture is lost | - | Same |
| `crates/zalor-ui/src/platform/desktop_mode.rs` | 1 | The system's keyboard shortcut helper asks for the list of keys | Action names and keys | Not of an account | - | - |
| `crates/zalor-ui/src/platform/android_phone.rs` | 1 | The native method for the contact picker | A contact picked on the phone, to the composer of the chat it was picked for | A pick for another account is dropped | Ends with the process | Same |
| `crates/zalor-ui/src/shell/phone/mod.rs` | 1 | Takes names off call shortcuts again after the system refused | Nothing but which shortcuts must be plain | Takes names off | Ends with the process; the next start looks at the shortcuts again | Same |
| `crates/zalor-ui/src/shell/phone/documents.rs` | 1 | Reads the device history for the files offered to the system's file picker | `documents/index` in the app's private files | Index removed, grants revoked, provider disabled; a late list is dropped | The list stays for the picker | Same as sign-out |
| `crates/zalor-ui/src/platform/android_ime.rs` | 3 | Android text input | Text to the focused field | Fields reset with their views | - | Same |
| `crates/zalor-ui/src/platform/files/mod.rs` | 1 | Save-as dialog | Path to the model | A request for a file the model no longer has does nothing | - | Same |
| `crates/zalor-ui/src/platform/files/portal.rs` | 1 | Desktop portal calls (open, print, share) | Hands a file to the system | The click already happened | - | - |
| `crates/zalor-ui/src/writing/panel.rs` | 2 | Export and import dialogs of own quick messages | The user's file; the file's text to the library window | The window is reset | - | Same |
| `crates/zalor-ui/src/writing/spell.rs` | 1 | Reads the system's English dictionary, once | Memory | Nothing of an account | - | - |
| `crates/zalor-ui/src/style/system_font.rs` | 1 | Loads system fonts | Nothing of an account | - | - | - |

## Other crates

| File | Jobs | What | Writes or announces | Sign-out | Quit | Change of account |
|---|---|---|---|---|---|---|
| `crates/zalo-realtime/src/client.rs` | 1 | The connection driver | Events; queue cursors under the fence | `shutdown` | Same | New client per sign-in |
| `crates/zalor-ui/src/ocr/mod.rs` | 2 | Asking once which engine there is; reading the words of one picture | The engine found, or words, to the view that asked | The job is dropped with its view; a late answer goes nowhere | Ends with the process | Same |
| `crates/zalor-ocr/src/engine.rs` | 1 | Text recognition by the system's engine, with a time limit | Words of one picture, to who asked | The job is dropped with its view; a late answer goes nowhere | Ends with the process | Same |
| `crates/zalor-ocr/src/tesseract.rs` | 2 | Feeds and reads the `tesseract` program | Same | Cancelled: the program is killed | Ends with the process | Same |
| `crates/zalor-audio/src/remote.rs` | 1 | Carries a voice message on while no frame is drawn | Sound | Ends when the playback stops | Ends with the process | Same |
| `crates/zalor-audio/src/cpal_out.rs` | 1 | Audio output | Sound | Ends with what plays | - | - |
| `crates/zalor-video/src/player.rs` | 1 | Video player | Frames | Dropped with the view | - | - |
| `crates/zalor-video/src/clip.rs` | 1 | Video trimming | A new file | Editor dropped | - | - |
| `crates/zalo-call-media/src/video/camera.rs` | 1 | Camera capture | Frames | Ends with the call | - | - |
| `crates/zalor-backend/src/transfer/mod.rs` | 1 | One "Move to another device", sending or receiving | A port on the local network; the staging folder; on the receiving side history, downloads, drafts and stickers under the sign-in check | Stops at once, at app lock too, and the staging folder goes | Ends with the process; the staging folder goes at the next start | Stops |
| `crates/zalo-call-media/src/video/portal.rs` | 1 | Camera through the portal: asks, then captures over PipeWire | Frames | Told to quit when the camera is switched off; with the system's question still open it opens nothing afterwards | Released with the process | - |
| `crates/zalor-fake/src/rt.rs` | 2 | Demo backend | Fake events | - | - | - |
| `apps/zalor-web/src/lib.rs` | 2 | Web demo backend | Fake events | - | Tab closed | - |
