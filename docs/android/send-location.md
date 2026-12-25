# Sending the current position from Android: design for the owner to decide

Nothing here is built. zalor receives and shows places; it asks for no location permission and
never reads this device's position.

**In short.** Recommendation of this note: do not build it yet. The call that sends a position is
not documented, so it needs a capture from the Android app first; and a zalor session presents
itself as a PC client, which never sends one. What Zalo does about that is not known: assume the
worst case is a restricted or locked account.

## What would be built

One action in the composer's attach menu, Android only: "Send my location". Desktop and web get
nothing, and there is no map picker on any platform, so the only position that can be sent is the
one the phone reports.

1. The user picks the action. Only then is the permission asked (never at start-up or sign-in).
2. Ask for `ACCESS_FINE_LOCATION` and `ACCESS_COARSE_LOCATION` together. Android 12 and later
   let the user answer "approximate"; that is accepted as it is, with no second prompt.
3. Take one fix (`LocationManager.getCurrentLocation`, no Google Play services), with a timeout.
4. Show a confirmation: the recipient, the coordinates, the accuracy in metres, "approximate"
   when it is, whether the chat is encrypted, and Send / Cancel. Nothing is sent before Send.
5. A denial leaves the rest of the app as it is; the dialog says how to change it in the system
   settings.

Foreground only: no `ACCESS_BACKGROUND_LOCATION`, no foreground service of type `location`, so
no live location. The position is not stored, logged or put in a diagnostics report. A fix that
the system marks as mocked (`Location.isMock`) is refused with a plain message.

## What docs/re documents

| Path | What is known | Where |
|---|---|---|
| Forward a received location, plain | `msgType` 7, `msgInfo {title, desc, lat, lon}` on the forward endpoints. Key names are inferred | message-actions.md |
| Forward into an encrypted chat | type 7, `{desc, title, prmE2EE {latitude, longitude, placeId, isUserLocation, srcId}}` | e2ee.md §5.6 |
| Receive | `chat.location.new` with `params {latitude, longitude}`, `title`, `description`, `href`, `thumb` | message-types.md |
| **Send a new location** | **Not documented.** No endpoint, socket command or field list for it | |

The PC and web clients, which zalor's session presents itself as, cannot share a location; they
only receive and forward one. So there is no official send from this kind of session to copy.

Before any code: a capture from the Android app sending its current location (1-1, group and an
encrypted chat) showing the command or endpoint, every field and its value (`isUserLocation`,
`placeId`, `srcId`), and what the receiving side gets (whether the server adds `href` and
`thumb`). Sending a current location as a "forward" with made-up fields is not an option.

## The risk to the account

- The official desktop client never sends a location. A "PC" session that does so is unusual
  and may be flagged. Nothing in the notes says whether it is, or what follows.
- Android Zalo detects mock locations (`warning_mock_location_detected`); zalor on a rooted or
  modified phone cannot rule them out.
- Sending a place that was picked or typed would be the riskiest, and this design has neither.

## Decision for the owner

1. Do not build it (current state).
2. Build the current position from Android only, as above, after a capture shows the send call,
   accepting the risk. It would be off by default behind a switch that states the risk.

## Live location

Sharing is not covered: it needs background location and a protocol that is not documented.
Receiving it is limited for the same reason. To show "until when" and the moving position, a
capture would have to show, for one share from start to end: the `chat.livelocation` message's
full `content` and `params` (the sharing's id and version, its duration or end time), how each
new position arrives (a `chat.msg.update` action, a new message, or a socket command outside the
chat), and what arrives when it expires without being stopped by hand. Today only
`live.location.end` is known (android-endpoints.md), and zalor follows it.
