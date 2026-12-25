# Encrypted chats

In an end-to-end encrypted chat only the devices of the people in it can read the messages.
zalor's support for this has not been confirmed with Zalo. Do not use it for secrets yet.

## Set up this computer

Encrypted chats work on a computer only, not on Android, and only after this computer has made
its own keys. This changes your account: Zalo PC stops reading encrypted messages until you open
it again.

1. Quit Zalo PC.
2. Start zalor once with the setting ZALOR_E2EE=register. On Linux, in a terminal:
   `ZALOR_E2EE=register zalor-desktop`
3. Open Zalo on your phone and keep it online until it has accepted this computer.

Messages from before this stay on the phone. **Sync messages from phone** copies them.

Without this, zalor says it cannot read the chat; read and reply on your phone.

## What the marks mean

- A lock by the name: the chat is encrypted.
- **Not encrypted** beside a message: that message arrived without encryption, although the chat
  is encrypted. Be careful with it.
- **End-to-end encryption was turned off for this chat.** Nothing is sent until you press
  **Send without encryption**. If you did not expect this, ask the other person by another way.
- A notice that a security key changed: often a reinstall or a new phone. Messages still arrive.
  Press **Dismiss** when you have read it. Zalo has no code to compare, so neither does zalor.

## What leaves encryption

Zalo keeps some things unencrypted. zalor tells you before text from an encrypted chat goes into
a task, reminder, pin, report, link preview, forward or My Documents.

## Keys

The keys stay on this computer, also after you sign out. They are not in zalor's backup file.
