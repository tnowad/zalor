# Documentation

## Using zalor

- [guide/](guide/README.md): the user guide, in English and Vietnamese.
- [cli.md](cli.md): the `zalor` command line tool.
- [export.md](export.md): exporting chats.
- [bars.md](bars.md): the unread count in Waybar, Polybar, i3blocks and other status bars.

## Following the project

- [ROADMAP.md](ROADMAP.md): the direction.
- [parity.md](parity.md): what is done and missing against Zalo PC.
- [android/open-items.md](android/open-items.md): what is missing against the Android app;
  [android/calls.md](android/calls.md) for calls, notifications and settings, and
  [android/send-location.md](android/send-location.md), a design that waits for a decision.
- [live-checks.md](live-checks.md): what only a real account can confirm.

## Working on the code

Start with [CONTRIBUTING.md](../CONTRIBUTING.md).

- [architecture.md](architecture.md): crates, threads, window, input, desktop integration.
- [typing.md](typing.md): input methods (Telex, VNI) on each system, and the order of input.
- [ui-components.md](ui-components.md): how screens are built.
- [settings.md](settings.md), [accessibility.md](accessibility.md), [launch.md](launch.md),
  [linux.md](linux.md): settings and app features, screen readers and keyboard, start-up and
  links, Linux sessions.
- [chat-cache.md](chat-cache.md), [history.md](history.md): what is kept on the device.
- [locks.md](locks.md): lock order in the backend.
- [android-build.md](android-build.md), [android-media.md](android-media.md): the Android app.
- [web.md](web.md): the web build.
- [packaging.md](packaging.md): packages and releases.

## Matching the official clients

- [re/](re/README.md): protocol and behaviour notes, with an index.
- [ui-reference.md](ui-reference.md), [ui-message-view.md](ui-message-view.md),
  [ui-avatars.md](ui-avatars.md): measurements of the official desktop client.
