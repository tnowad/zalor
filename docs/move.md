# Move to another device

Settings, Sync & backup, "Move to another device" copies what zalor keeps on one device to another
one signed in to the same account: computer to phone, phone to computer, computer to computer.
It goes straight over the local network. No cloud, no Zalo server. Not offered on the web.
Code: `crates/zalor-backend/src/transfer/`, the card in `crates/zalor-ui/src/settings/move_ui.rs`.

## Steps

1. Sending device: "Send from this device", choose what, "Show code". It shows a QR code, the
   same as text to type, the size and the time it takes.
2. Receiving device: "Receive on this device", scan or type the code.
3. Both show a six-digit number. If they are the same, the user says yes on the sending device.
4. The receiving device takes everything into a folder of its own (pause and continue there; a
   lost connection goes on by itself), then asks before anything is changed, also whether to use
   the other device's settings.

## What goes

| Kept on the device | Moved | How it merges |
|---|---|---|
| Message history (the newest 128 MiB) | yes | added; what was removed or recalled here stays so |
| Chat list, names, starred messages | yes | added where missing |
| Folders, collections, archive, snoozes, notes about people | yes | what is here stays; folders and collections are taken only where this device has none |
| Imported Zalo PC history | yes | added by message id |
| Drafts | text only | added where there is none here |
| Own quick messages, spelling words, planned messages | yes | added; a planned one arrives switched off, so that the two devices never both send it |
| Own stickers, GIF favourites, hidden sticker sets | yes | added |
| Downloaded files | with "everything" | added under a free name; one already here is kept |
| Favourites, muted callers, chat backgrounds | yes | added |
| Mute exceptions | yes | only where this device has none |
| Theme, language, notification, chat and accessibility settings, shortcuts, emoji | asked | replace this device's only when the user switches it on; message previews and pictures from strangers can only be switched off by it |

Hidden chats are left out unless the user switches them on and types their PIN. Their ids still
go, so that they stay hidden on the other side. Nothing can be sent while it is not known which
chats are hidden, also after "Show chats anyway", unless hidden chats are switched on.

Never moved: the sign-in session, the keys of end-to-end encrypted chats, the app lock code,
cached secrets, messages waiting to be sent, pictures pasted into drafts, custom background
pictures, save folders, trusted file types, start-up and window settings, recent searches, the
audio and video devices. Labels, quick messages, the to-do board and pins are kept by Zalo and
come with signing in.

Without a common network: the encrypted backup file on the same page. It restores on a computer;
a phone restores chats and drafts from the automatic backup. Unlike a move, that file (as before) also holds this account's app lock hash, and
a restore sets it where no lock is set.

## Connection

- The sending side listens on its local network address only (private or link-local IPv4), on a
  port the system picks, while the card is open. It closes when the card or Settings close, at
  sign-out and at app lock, 5 minutes after the code if nobody connects, 3 minutes after the other
  device goes quiet, and after 30 minutes in any case.
- The code holds the address, the port and 64 random bits, one time only.
- Noise `Noise_NNpsk0_25519_ChaChaPoly_SHA256` (the `snow` crate), the code's secret hashed as the
  pre-shared key. The six digits come from the handshake hash and a random value from each side:
  the receiving side commits to its value, then sees the sending side's, then shows its own, so
  that somebody in the middle who has the code cannot try keys until both screens match. After the user's yes the sending
  side hands out a new key for reconnecting, and the code's secret is worth nothing.
- One device at a time. An address with twenty connections that do not prove the secret is not
  listened to any more; ten connections with the secret that go away before the yes end the move.
- The receiving side connects to local addresses only and treats the other side as hostile:
  limits on the list (16 MiB, 20 000 files), on each part and on the total, no more bytes than
  asked for, file names cleaned, no paths taken, free space checked first.
- Android needs no new permission (`INTERNET`; `CAMERA` for scanning, asked when pressed). It asks
  before using a network that is not unmetered Wi-Fi.

## Not done

- IPv6-only networks.
- Going on after zalor was closed: start again.
- A firewall that blocks incoming connections stops the sending side; send from the other device
  instead.
- Not tried between two real devices: tests run two instances over the loopback address.
- A move that stops while adding (disk full, sign-out, lock) says what it had added; chats and
  drafts are added last.
