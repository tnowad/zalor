# Problems

## zalor cannot connect

- **No internet connection. Please check your computer connection**: check your network, then
  press **Reconnect now**.
- Disconnected because another Zalo Web/PC session took over: close Zalo PC or Zalo Web, then
  press **Reconnect**. Only one can be connected.
- **You have been signed out**: press **Sign in** and scan the code again.

## Messages are missing

- Older messages are on your phone: use **Sync messages from phone** and keep Zalo open there.
- Nothing new arrives on Android: turn on **Keep receiving messages in the background** and
  allow zalor to run in the background in the phone's battery settings.
- **This message can't be shown.** Read it on your phone.

## No notifications

Check **Notify new messages** in **Settings** > **Notifications**, that **Do not disturb** is off,
that the chat is not muted, and that your system allows zalor to notify.

## The window does not open or looks broken

Start zalor in safe mode: `zalor-desktop --safe-mode`. It also does this by itself after a start
that failed.

## Report a problem

1. Open **Settings** > **Help** > **Diagnostics**. **Self-checks** shows what works on this
   device.
2. If you can make the problem happen again, turn on **Detailed log** first.
3. Press **Make report**, read it, then **Save report** or **Copy**.
4. Open an issue at <https://github.com/tnowad/zalor/issues>. Write what you did, what you
   expected and what happened, and attach the report.

The report holds no message text, names, phone numbers or file names, apart from what you type in
your own notes. zalor never sends it: you do. Never post your login files or a backup file.

After a crash, the next start offers to **Show** what happened.
