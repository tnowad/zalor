# Several accounts

zalor remembers several Zalo accounts and runs one of them at a time. A user with one account
sees one addition: "Add account" in the account dialog.

## What is stored

| Where | What |
|---|---|
| `<data>/session.json` | the active account, as before |
| `<data>/sessions/<uid>.json` (0600) | every other remembered account, in the same format, with its name and avatar URL for the list |
| keyring `session:<uid>` | the secrets of either (unchanged; Android: the sealed store) |

Switching moves files; no secret is read or rewritten for it. `SessionStore::save` and `clear`
keep a keyring item that a file in `sessions/` still refers to. All other data was already kept
per account (`chat-cache/<uid>/`, `drafts/`, `media/<uid>/`, `e2ee/`, `accounts/<uid>.json`
preferences, imported history). Shared on purpose: the device identity, the picture cache, app
settings. `sync2.json` holds one account's key at a time: syncing another account from the phone
makes a new one.

Before the first "Add account" the app says, once, that zalor is unofficial, that every account
on this device shows Zalo the same device id, that nobody has tested how Zalo treats that and
that an account could be restricted (Cancel, Continue). `zalor login --add` prints the same
when no other account is remembered yet.

## Switching

`Command::Accounts(Switch)`:

1. The UI hands over unsent composer text (drafts) and asks about a running recording. It does
   not offer switching during a call, or while a message or file is still being sent: the result
   of a send is heard only while its account is signed in. From the choice until the model holds
   the next account, the window shows "Switching accounts" and notification buttons are refused.
2. The backend mutes the old sign-in (its late tasks reach nothing), ends the connection, and
   moves the session files. Conversation ids repeat across accounts, so it then drops every
   command until the model says it has applied step 3 (`AccountsCommand::Switched`): a send or
   a read receipt queued for the old account is not carried out by the new one.
3. `ClientEvent::AccountSwitched { next, cache }` clears the model through the code an account
   change already uses and puts the next account and its cached chats in, in one step. Just
   before clearing, the old account's state goes to the cache writer, which writes it at once,
   the way it always writes: the folder is updated, never replaced, so set-aside and damaged
   files stay. Messages that could not be shown and are not put away yet go with it; if they
   cannot be written, nothing is. An account left before its folder was read into the model
   keeps that folder as it is. No queue position is confirmed by this write, so the server
   delivers again what was not already on the disk.
   Dialogs, pickers, viewers, voice playback and a message selection left open are closed.
4. The usual sign-in of a stored session follows.

A message that failed to send is not kept across a switch on this branch: the outbox
(feat/outbox, `docs/outbox.md` there) already keeps unsent messages on disk per account, and no
second store is built. See "Merging with the outbox".

"Add account" does steps 1 and 2 without moving the active session, and shows the sign-in
screen, with the remembered accounts under it. Closing the app at that point comes back to the
account that was active. A new sign-in replaces `session.json`; the old account is already in
`sessions/`.

## Ending an account

- **Log out this account** (the active one): as before (docs/settings.md), its login and data
  leave this computer. The others stay, and the sign-in screen lists them.
- **Remove from this device** (another one): the same removal, without switching to it, and
  also what a sign-out keeps: imported history, saved bank accounts, the account's preferences
  and its app lock passcode. Encrypted-chat keys and the record of trusted devices stay, as after
  a sign-out. The session on Zalo's server is not revoked in either case.
- An **expired session** shows on that account only; the prompt offers the others.

## Receiving

Only the active account has a connection, so only it receives messages, notifications, calls and
unread counts. The account dialog says so. Unread counts for the others would need a second
connection per account, which zalor does not make. Switching withdraws the old account's
notifications, so none of them can act on the new one. On Android the background service,
notifications and share sheet belong to the active account.

## App lock and hidden chats

The app lock is the device's: a passcode set under any account locks all of them, an account's
own passcode first. Turning it off removes every one. After "Log out" on the lock screen with
other accounts remembered, after a lock that ended on a sign-in screen (the session was
refused), and when the active account was added from the command line, the next account to sign
in starts locked. The command line does not ask for the passcode. The hidden-chat PIN is
Zalo's, per account, as before.

## Command line

`zalor accounts` lists them. `--account <uid>` runs a command as that account without changing
the active one. `zalor login --add` keeps the current account and adds another;
`zalor --account <uid> logout` removes one's login; the app deletes its chats and downloads at
its next start, and the command says what stays. `logout --remove` deletes at once what "Remove
from this device" deletes (the app drops the passcode entry at its next start).

## Note on risk

Using several accounts from one computer was flagged in docs/android/open-items.md as a possible
reason for Zalo to restrict an account: all of them use the one device identity (the same
`imei`, user agent and computer name), each with its own cookies and session key. The app never
connects two at once; `zalor --account <uid> tail` or `sync` beside the running app does.
Nothing here was tried against Zalo's servers.

## Merging with the outbox

feat/outbox queues every send on disk in `outbox/<uid>.json` and `outbox/<uid>/` and shows the
queue's rows again at sign-in, so failed, unconfirmed and waiting messages survive a switch with
their account. When the two branches meet:

- `State::sending()` must count only entries in `OutboxState::Sending` (and uploads that are not
  queued). A waiting entry shows as pending, so as written here an offline queue would block
  switching for good.
- The writers of an ended sign-in in `Runner::ended` become `(uid, fence, [Writer; 4])`, with
  the outbox's writer, so that `silence` closes it when the account is removed.
- `zalo_client::accounts::account_files` (and `known_accounts`) need `outbox/<uid>.json`, its
  `.json.tmp`, `.json.bad` and `.lock` neighbours and `outbox/<uid>/`; the test `what_signing_out_removes_is_part_of_what_removing_an_account_does`
  fails until they do.
- The "Remove from this device" question should say that unsent messages go too, as the outbox's
  sign-out question does.
- `AccountsCommand::Switched` drops every command until it arrives, outbox commands included.
  That is intended.
- A queue left for more than `Limits::max_wait` while another account was in use is held until
  the user says to send it, as after any long absence.
