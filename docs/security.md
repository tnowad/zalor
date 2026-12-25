# Security: threat model

What zalor protects, from whom, how, and what it does not protect. It describes the code, not an
audit by a third party. Report a weakness privately to the maintainer.

## What is worth protecting

- The signed-in session (cookies and secret key): whoever has it can act as the account.
- End-to-end keys and the links to trusted devices.
- Messages, media, contacts and drafts, on the wire and on the disk.
- The user's machine: nothing received may run code, fill the memory or reach the home network.
- That reading is not told to strangers (no requests to a sender's address without a press).

## Who is assumed to attack, and what stands in the way

| From | Defences |
|---|---|
| A stranger or group member who sends something | Sizes, counts and time are limited before decoding; decoder panics are caught; video over zalor's size limits is refused before the decoder sees it; pictures are decoded in the formats Zalo sends only; pictures and videos from outside Zalo wait for a press; automatic downloads stay on Zalo's hosts through every redirect; only `http`, `https`, `mailto`, `tel` and `sms` links are handed to the system; file names are made safe; only a short list of pictures, sound, video, text, PDF and macro-free office documents opens without asking, and the question shows the name, its ending and the sender. |
| A web page or server behind a link | Downloads refuse this machine and private networks, also after redirects and name lookups; cookies go to Zalo's hosts over `https` only; no redirect from `https` to `http`. |
| Somebody on the network | TLS (rustls with the Mozilla roots) for the API and the realtime connection; no switch turns certificate checks off. |
| Another user of the same computer | Session, key, cache and export files are written for this user only; temporary copies are in a folder closed to others. |
| Another program on the session bus | Replies, clicks and buttons of notifications are taken from the notification server only; the single-instance socket is in a folder closed to others and bounds what it reads. |
| Another Android app | Only the launcher activity is exported; notification and widget intents carry a private token; only `content:` URIs of other apps are read; a share that arrives while the send dialog is open ticks no chat; the dialog names the chat it ticked and, when the system says, the sharing app. |
| A hostile backup or archive | Unpacked size and database contents are bounded; names are matched against a fixed list; restored settings cannot loosen privacy or start-up. |
| The other side of "Move to another device" ([move.md](move.md)) | A port open only while the card is, on the local network address; Noise with a one-time key from the code and a number the user compares (both sides draw a value, the first committed to, so that it cannot be steered); only named kinds of data cross, never a path; limits on size, count and time; nothing is merged before all of it has arrived. |
| Somebody with the unlocked device | App lock: covers the window, and stops notification replies, mark-as-read, launch links and desktop search; hidden chats stay out of lists, search and notifications. |

## Parsing

Release builds check integer overflow in the crates that read outside input, and a panic there
is caught where the input is read.

## Cryptography

- zalor's own archives: Argon2id and AES-256-GCM, salt and nonce from the system's generator.
- Stored end-to-end keys: AES-GCM under a random key kept in the system keyring.
- Data kept on the device: AES-256-GCM, a random key per account in the secret store, a random
  nonce per record, each record bound to its file. A whole file put back from an older copy, or
  one cut at a record's boundary, is not noticed.
- App lock passcode: PBKDF2-HMAC-SHA256 with a random salt; only the hash is kept, and it goes
  into no backup and no move.
- Zalo's own formats (transport encryption, PC backups with CBC and no authentication,
  WinZip AES for password-protected exports) are used as they are, with their limits.

## What is not protected

- **Programs running as you.** They can read zalor's files, ask the keyring, use the session
  bus and drive the single-instance socket. Desktop search gives them chat names while zalor is
  unlocked (never hidden chats), and last messages only if previews are switched on.
- **A disk read without the computer running**: not covered for now, as encryption at rest is
  built but off by default. Where it is on, with a secret store (the system
  keyring; the Android Keystore) the message history, synced history, chat cache, drafts, send
  queue with its attachment copies and search indexes are encrypted under a key per account
  ([history.md](history.md), "Encrypted at rest"). Still plain: imported history, downloaded
  and decrypted media, contact and group lists, tasks, recent searches. Without a keyring
  everything is plain, and the session and the keys are plain files too (mode 0600). The web
  version stores nothing sealed. Use full-disk encryption.
- **The app lock is a screen lock, not encryption.** The count of wrong passcodes is kept on
  disk, so restarting zalor or changing the clock gives no new tries; the wait is at most 30
  minutes. Somebody who can delete zalor's files can clear both the count and the lock.
- **Sign-out keeps** the end-to-end keys, trusted-device links, the device id, files you saved,
  and imported messages unless you tick "Also delete imported messages".
- **Exports** without a password are plain. With a password, names of files in the zip can be
  read, and the zip format's key derivation is weak: the dialog shows the password's strength
  and points to zalor's own encrypted backup.
- **Command line.** `--password` and `--key` given as values can be seen by other processes and
  stay in the shell history (zalor warns). Use `--ask-password` / `--ask-key`,
  `--password-file` / `--key-file` (`-` is standard input) or the environment variables.
  `--hidden-pin` has only the variable as an alternative.
- **Received files** are marked as from the internet on Windows (`Zone.Identifier`) and macOS
  (`com.apple.quarantine`); neither has been tried on a real system. Linux and Android have no
  such mark, and file systems without streams or attributes cannot keep it.
- **Video decoding** (OpenH264, C++) runs in the zalor process, without a sandbox. zalor reads
  each stream's parameter sets first and refuses pictures over 8192 pixels on a side, about
  9.4 megapixels, or too many reference pictures; this limits what the decoder allocates, not
  bugs inside it. A separate decoder process would contain those, and is not built:
  - Work: a protocol for data in and pictures out, a supervisor that restarts a crashed
    decoder, and a sandbox per platform (roughly 600-900 lines, plus 200-500 per platform; an
    estimate).
  - Data: 4K at 30 frames a second is about 370 MB/s of raw pictures, so it likely needs
    shared memory.
  - Linux: seccomp or Landlock. Windows: AppContainer or a job object with a restricted token.
    macOS: App Sandbox. Android: an isolated-process service, or the system's decoder.
  - Size: little if zalor runs itself again as the decoder; 1-2 MB as a separate program
    (an estimate).
- **Flatpak** can reach the whole Secret Service, not zalor's items only. The Secret portal
  would be narrower but needs a different secret store, and moving existing sign-ins needs this
  permission for one more release.
- **Proxies** named in the environment resolve names themselves; zalor can only check beforehand.
- **Android:** screenshots and the recent-apps picture are blocked only with a passcode set; call
  notifications show on the lock screen.
- **Zalo itself** sees what the official client would send it. Chats that are not end-to-end
  encrypted are readable by the server.
