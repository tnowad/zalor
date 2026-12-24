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

## Switching

`Command::Accounts(Switch)`:

1. The UI hands over unsent composer text (drafts) and asks about a running recording. It does
   not offer switching during a call.
2. The backend mutes the old sign-in (its late tasks reach nothing), ends the connection, and
   moves the session files.
3. `ClientEvent::AccountSwitched { next, cache }` clears the model through the code an account
   change already uses and puts the next account and its cached chats in, in one step. Just
   before clearing, the old account's state goes to the cache writer, which writes it at once.
   Messages not yet saved are not acknowledged, so the server delivers them again.
4. The usual sign-in of a stored session follows.

"Add account" does steps 1 and 2 without moving the active session, and shows the sign-in
screen, with the remembered accounts under it. Closing the app at that point comes back to the
account that was active. A new sign-in replaces `session.json`; the old account is already in
`sessions/`.

## Ending an account

- **Log out this account** (the active one): as before (docs/settings.md), its login and data
  leave this computer. The others stay, and the sign-in screen lists them.
- **Remove from this device** (another one): the same removal, without switching to it. The
  session on Zalo's server is not revoked in either case.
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
other accounts remembered, the next account to sign in starts locked. The hidden-chat PIN is
Zalo's, per account, as before.

## Command line

`zalor accounts` lists them. `--account <uid>` runs a command as that account without changing
the active one. `zalor login --add` keeps the current account and adds another;
`zalor --account <uid> logout` removes one.

## Note on risk

Using several accounts from one computer was flagged in docs/android/open-items.md as a possible
reason for Zalo to restrict an account. zalor never connects two at once; nothing here was tried
against Zalo's servers.
