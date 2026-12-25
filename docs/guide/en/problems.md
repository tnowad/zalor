# Problems

## zalor cannot connect

- **No internet connection. Please check your computer connection**: check your network, then
  press **Reconnect now**.
- Disconnected because another Zalo Web/PC session took over: close Zalo PC or Zalo Web, then
  press **Reconnect**. Only one can be connected.
- **Session expired**: press **Log in** and scan the code again.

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

zalor has no report button in this version. On Linux, start it from a terminal and keep what it
prints:

`zalor-desktop 2> zalor.log`

Then open an issue at <https://github.com/tnowad/zalor/issues>. Write what you did, what you
expected, what happened, your system and the zalor version (**Settings** > **About**). zalor tries
to leave messages, names and passwords out of the log, but read it before you share it. Never post
your login files or a backup file.
