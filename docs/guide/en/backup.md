# Backup and export

Two different things:

- A backup is for zalor to read again: it brings chats and drafts back.
- An export is for people to read: web pages, plain text and JSON. It cannot be restored.

## Export chats to read elsewhere

Press **Export chat** in a chat's details, or open **Settings** > **Data & storage** and press
**Export chats**. On the command line, `zalor export`.

You can choose the dates, what to include, and a folder or a zip file. A zip file can have a
password. Only what this device holds is exported; **Download the rest first, slowly** fetches
missing files before that (not yet tried against real Zalo). Disappearing messages and unsent
messages are left out, and so are photos and videos of chats where sharing is blocked. Without a
password, anyone who has the files can read them.

## Back up automatically

On a computer and on Android, open **Settings** > **Sync & backup** and find
**Automatic backup**.

1. Press **Choose folder**.
2. Press **Set password**. If you forget it, the backups cannot be opened.
3. Turn on **Back up automatically**.

After each backup zalor reads it back and shows when the last one was checked and how many messages
it holds. **Look into this backup** lists its chats with their dates and counts and changes nothing;
tick some and press **Restore chosen chats** to get only those back. **Restore** brings back the chats
and drafts of the newest good backup. Both keep what is newer on the device.

Old backups can be thinned out: one a day for a week, then one a week for a month, then one a month.
zalor removes none until you say so. When there is no room, the folder is not there or the password
is missing, the page says what to do. Backups are made only while zalor is running.
The message history is in them only if you turn on **Include message history**.

## Save a backup by hand (computer)

In **Settings** > **Sync & backup**, find **Back up and restore zalor**, type a password if you
want one, and press **Back up…**. To get it back press **Restore…**, pick the file, press
**Restore**, then close zalor and start it again. Sign in to the same account.

A backup holds this account's chats on this device, unsent drafts, imported messages and the
settings; the message history if you include it. It holds no login, no encryption keys and no
messages still waiting to be sent. Own quick messages, your spelling words and planned messages are
in it too; a planned one comes back switched off, so that two devices never both send it: send it
yourself or choose a new time. Without a password anyone who has the file can read your
messages.

## Move to another device

To set up a phone or a second computer in a few minutes, connect both to the same network and
sign in to the same account on both.

1. On the device that has your chats, open **Settings** > **Sync & backup**, find **Move to
   another device**, press **Send from this device**, choose what to move and press
   **Show code**.
2. On the other device press **Receive on this device**, then scan the code or type it.
3. Check that both show the same number and press **Yes, send** on the first device.
4. When everything has arrived, press **Add to this device**.

It goes straight between the two devices, adds to what is already there, and leaves out the
sign-in, encryption keys, the app lock code and (unless you type their PIN) hidden chats. This has
not yet been tried between two real devices.

No common network? On the same card press **Save a backup file**, take the file to the other
device and press **Open a backup file** there. Downloaded files are not in it.

The app lock is never in a backup. If the backup came from a device with a lock, zalor asks you to
set a new one.

## Bring in a Zalo PC backup

Under **Import a Zalo PC backup**, choose the file, type the **Backup key** that Zalo PC asked you
for, and press **Import messages**. Only text is imported. This has not been tried with a real
Zalo PC backup.

## Get messages from your phone instead

Use **Sync messages from phone** on the same page.
