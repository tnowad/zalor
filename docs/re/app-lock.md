# App lock ("Zalo Lock") and two-factor setting (parity #20)

Offsets are characters into `app/pc-dist/compact-app-pc.6ed8ac72dac5ca3df561.js` (`pc`) or
`app/main-dist/main.js` (`main`).

## What the PC client has

| Part | In PC? | Notes |
|---|---|---|
| Set / remove passcode | yes | Settings > Security > "Zalo Lock" (row at pc @8656739); popup class `S` (pc @4152500). |
| Lock on start | yes | `_initAppLock(e, 0)` (pc @5688600) from `componentDidMount` (pc @5689400) and `_initPassCode` (pc @5686300) once the account is known. |
| Lock by shortcut | yes | `CmdOrCtrl + L` (`J.CmdOrCtrl+J.K_L`, pc @5688700); with no passcode it opens the set dialog (`SHOW_SET_PASS_CODE`). Text `SET_SETTINGS_LOCK_CONTENT`, `STR_PASS_CODE_INSTALL`. |
| Lock after N idle minutes | **no** | No idle timer, no setting, no string. `LOCK_SCREEN` / `RESUME` in the active-deactive manager (pc @14644800) are OS power events for keep-alive pings, they do not lock. zalor adds one of its own (below). |
| Hide in tray menu, desktop search | **no** | The bundles have no tray or launcher-search code that reads the lock; only notifications. zalor hides both anyway (see below). |
| Notifications | yes | pc @5705500: while `status.isAppLock`, `createNotify("Zalo", STR_PASS_CODE_NOTIFY_MESSAGE, ...)`; the sound still plays (`allowedToPlaySound`, `h=...||this.props.status.isAppLock`, pc @5708309). Clicking focuses the passcode field (`_onNotiClicked`). |
| Forgot passcode | partly | Only "Log out" at the bottom of the lock screen (`_showLogOut`, pc @14720800+): confirm `STR_LOGOUT_CONFIRM` with the "delete chat history" option, then `logout()`. No reset by phone or password. |
| Two-factor (2FA) | yes, behind a flag | `tfa:{enable:0,...}` default (pc @8476111): the section is hidden unless the online config turns it on. Turning it on needs the server's OTP flow; turning it off is "not supported on Zalo PC" (`STR_TURN_OFF_2FA_GUIDE_TITLE`, `guide_turn_off_on_mobile:1`). |

## The lock screen (class `N`, pc @14720800+)

* Replaces the whole window (`this.props.status.isAppLock ? <lock screen>`, pc @5733017). Open modals,
  the photo viewer and the cocos window are closed (`_closeActivityWhenLock`, pc @5686200). Child
  windows lock too (`R.b.onAppLock`, pc @2738300).
* Layout: logo, account avatar (`xxxl`), display name, a masked input (`minLength/maxLength 4`,
  placeholder `STR_PASS_CODE_PLACEHOLDER_4`) with the "Unlock" button (`STR_APP_UNLOCK`), an alert
  line, "Log out" at the bottom (`STR_MENU_LOGOUT`). The button is enabled at 4 characters; Enter
  submits.
* After a failed try: the input gets the red `alert` class and the line shows `STR_PASS_CODE_WRONG`.
  Typing removes the red mark only.
* While the lockout runs: input and button disabled and cleared, the line shows
  `STR_PASS_CODE_MANY_TRIES_1` and a `HH : MM : SS` countdown (class `C`); when it ends the input
  is enabled and focused again.
* Locked, the app keeps running but stops keep-alive pings (`stopKeepingAlive`) and sends no seen
  receipts (`_toSendSeen` untouched while `isAppLock`).

## The passcode and its limits (pin vault, `main` @1376700+)

* Four characters (`4===this.passCode.length`), typed twice to set (`STR_PASS_CODE_ALERT_1` when
  they differ). Remove asks for the current one (`STR_PASS_CODE_HEADING_2`, `ALERT_2` when wrong).
* Stored: `PBKDF2-HMAC-SHA256`, 16-byte random salt, 210000 iterations (`Gr=21e4`, `$r`, `buildCredentialFromSecret`),
  compared with `timingSafeEqual`; the file `pin-vault-data/pin-vault.json` holds the entry under
  `entries.<userId>.app-lock` (mode `"local"`), the hash encrypted by Electron `safeStorage`
  (the OS keyring) when available.
* `verify`: while locked nothing is tried; the attempt is counted before the comparison; the 6th
  wrong try (`r>=6`) sets `lockedUntil = now + multiplier * lockout_base_ms` (`vr`, base 180000 ms by
  default: pc @9666860 `lockout_base_ms:18e4`); when a lock ends the count restarts and the
  multiplier grows by one (`Tr`); a correct passcode resets count and multiplier. The state lives
  in memory (`lockout_persist` default 0): a restart forgets it.
* A missing or unreadable credential at start for an account that was locked force-logs out
  (`_kickoutOnAppLockTamper`, pc @5688500, `YRNt` @12785000).

## Where zalor differs

* The wrong tries are kept on disk, by account, in `app_lock_tries.json` beside the settings, and
  written before the passcode is compared, so a restart or a killed app gives no new ones. The
  wait is kept as the time still to run and counts on the monotonic clock only: changing the
  system time does nothing, and time with zalor closed does not count. Since the count is kept,
  the wait is capped at 30 minutes; a damaged file costs one 3-minute wait. A correct passcode,
  removing the passcode or signing out from the lock screen clears it.
* The credential is a `LockStore` (user id -> salt, iterations, hash) in `settings.json`, which is
  written `0600`. The original encrypts the hash with the OS keyring; zalor does not (a 4-character
  passcode is brute-forceable offline from the hash, as it would be from the original's file if the
  keyring key leaked). Moving the hash into the keyring is a later step.
* "Log out" on the lock screen also drops that account's passcode (the original's logout path does
  not clear it visibly; without this a forgotten passcode would come back after logging in again).
* "Lock after a time without use" (off by default; 1, 5, 15, 30 minutes, 1 hour) is zalor's own:
  the original has no idle lock. Keys, pointer and touch in any of its windows are use
  (`account/idle_lock.rs`); a call, or a video playing in the viewer, puts it off and starts the
  time anew. The wall clock counts, so sleep counts, and a timer more than a minute late locks
  even during a call. From the due moment `is_locked()` is true for notifications, tray and
  search even if no window has run yet. Setting the clock back restarts the count, no more.
* The tray menu lists no conversations, the desktop search returns nothing, and notification
  actions (reply, mark read, picture) are off while locked: the original does not do these (it has
  no tray menu content to hide), the brief asks for them.
* No "delete chat history after logout" checkbox on the lock screen's confirmation.

## Two-factor and password change

Built from the PC bundle in `zalo_client::api::account_security` (unverified, behind
`unverified-api`), shown on Settings > Privacy > Account security, each change confirmed first.

Endpoint `GET <auth domain>/api/update/setting/2FA?...&params=<AES>` with `{updateType: 1|2,
submitOTP: 0|1, otp}` (pc @15495452; `updateType` 1 = on, 2 = off). The status is read from the
privacy setting `setting_2FA_status` (pc @20533533). Errors drive the UI: `-1` open "send OTP" confirm,
`-2` enter code, `-3` manual code, `18015` invalid code, `18021` rate limited (`data.time_left`),
`18033` SMS quota, `18073` rejected, `18076` OTP required (`data.count_down`, `data.introduction`).
Strings `STR_2FA`, `STR_SETTINGS_2FA_DESCRIPTION`, `STR_TURN_*_2FA*`, `STR_OTP_*`. Not verified live, and
the original hides it unless the server config turns it on; a server that does not offer it
answers with an error, which the card shows. The request also carries `imei`.
