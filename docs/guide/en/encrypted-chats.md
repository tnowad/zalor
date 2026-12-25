# Encrypted chats

In an end-to-end encrypted chat only the devices of the people in it can read the messages.

Never tried against real Zalo. Everything on this page has only run against made-up data.
Messages might not arrive or not be readable. Do not use it for secrets, and keep your phone at
hand.

## Set up this device

zalor can read and send encrypted messages on a computer or an Android phone after the device has
made its own keys and your phone has accepted them. This changes your account: Zalo counts zalor
as your Zalo PC, so Zalo PC on another computer may no longer read new encrypted messages, and
the apps of people in your encrypted chats may have to set up encryption with you again.

1. Keep your phone online with Zalo open.
2. Open **Settings** > **Privacy**, find **Encrypted chats** and press
   **Set up encrypted chats**. The same button is in the notice of an encrypted chat that cannot
   be read.
3. Read what it says it will do, then press **Set up**.
4. While it shows **Waiting for your phone**, keep Zalo open on the phone. You can close the
   window. If nothing happens, press **Ask again**.

Encrypted messages sent before this stay unreadable here: read them on your phone. If another
Zalo PC has taken this device's place, press **Set up again**. To move encrypted chats back to
Zalo PC, open it and sign in; it should register its own keys again.

Without setting up, zalor says it cannot read the chat; read and reply on your phone.

## What the marks mean

- A lock by the name: the chat is encrypted.
- **Not encrypted** beside a message: that message arrived without encryption, although the chat
  is encrypted. Be careful with it.
- **End-to-end encryption was turned off for this chat.** Nothing is sent until you press
  **Send without encryption**. If you did not expect this, ask the other person by another way.
- A notice that a security key changed: often a reinstall or a new phone. Messages still arrive.
  Press **Dismiss** when you have read it. Zalo has no code to compare, so neither does zalor.

## What leaves encryption

Zalo keeps some things unencrypted: tasks, reminders, notes, polls, pins, reports, forwards to
other chats and My Documents. zalor tells you before text from an encrypted chat goes into one of
them. Sticker and GIF searches also go to Zalo. An export of an encrypted chat is readable unless
you give it a password (see [Backup and export](backup.md)).

## Keys

The keys stay on this device, also after you sign out. They are not in zalor's backup files.
