# 1-1 calls: signalling and media

Stage 3. How a Zalo 1-1 voice/video call is offered, answered, declined and ended, how the
relay, session and keys are handed out, and how audio and video are carried (video: §9). It also maps each step to the
zalor code in `crates/zalo-call` and `crates/zalo-call-media`.

## 0. Sources and markers

| marker | meaning |
|---|---|
| **[V-bundle]** | Seen in the official PC client's web bundle (`app/pc-dist/compact-app-pc.*.js` of zalo-for-linux, Zalo 26.11.x): the `/api/voicecall/*` API wrappers, the `sendSignal` switch, `handleRecvSignal` and `handleControl`. Studied read-only; nothing copied. |
| **[V-engine]** | Seen in the code of `zcall-native` (`zalo-for-linux/native/engines/zcall`, BSD-3-Clause). It replaces Zalo's `ZaloCall` helper and was checked against captures of the real helper; its comments date them (2026-09-29 to 2026-11-18). zalor has no capture of its own, so this is second-hand. |
| **[I]** | Inferred: consistent with the code above, but not seen end to end (in particular, no server response body was seen directly). |

zalor has **no network capture of a call** (`capture-2026-12-06-*` contain none). Everything
marked [V-engine] rests on the zcall authors' captures and live tests.

Prior art: the zca-js, ctdozlite and zcago sources were not used for this. ctdozlite claims call
support (`prior-art.md`) and is worth comparing later.

## 1. Architecture

The official desktop client splits a call in two:

```
Electron renderer (web bundle)              ZaloCall helper (native)
  call controller  --call-v2 IPC (TCP, AES, hex frames)-->  signalling state machine
     |  sendSignal N  -> HTTP /api/voicecall/*               relay / SRTP / Opus / video
     |  HTTP answer   -> recvSignal N
     |  realtime controls act_type "voip" -> control
```

- The helper decides; the bundle only transports. Each `sendSignal` with a number becomes one HTTP
  call, and the decrypted answer goes back as `recvSignal` with the same number. **[V-bundle]**
- Server-to-client events are realtime `controls[]` entries whose `content.act_type` is `"voip"`.
  The bundle forwards them unchanged as `control` frames. **[V-bundle]**
- The call-v2 IPC framing is already in `zalo_call::callv2`. zalor does not need it, because it
  is both sides: zalor sends the HTTP calls and reads the controls itself.

zalor's split:

| layer | module | replaces |
|---|---|---|
| typed requests and controls | `zalo_call::signal` | the bundle's API wrappers and the IPC JSON |
| call state machine (sans-IO) | `zalo_call::call::CallEngine` | `EngineCore` (zcall) / `ZaloCall` signalling |
| relay media session (sans-IO) | `zalo_call::relay::RelaySession` | `backends/zrtc-media.js` (relay part) |
| audio | `zalo_call_media` | `audio-io.py` |

## 2. Signalling messages

### 2.1 Requests (client to server)

All are `GET {voice_call domain}{path}?{common params}&params=<AES(session key, JSON)>`, the same
session encryption as other `/api/*` calls (`pc-network.md` §4). The domain is the `voice_call`
key of the service map. Key order is the bundle's `JSON.stringify` order. `imei` is
`getZaloClientID()`. **[V-bundle]** for the number-to-path mapping and the keys.

| # | API id | path | `params` keys, in order | sent by |
|---|---|---|---|---|
| 401 | 11300 | `/api/voicecall/requestcall` | `calleeId, callId, codec (default "[]"), typeRequest, imei` | caller, first |
| 416 | 11301 | `/api/voicecall/request` | `calleeId, rtcpAddress, rtpAddress, codec, session, callId, imei` (+ `extendData, subCommand:3` when there is extendData) | caller, after InitZRTP |
| 407 | 11302 | `/api/voicecall/ringring` | `callerId, callId, status:0, imei` | callee, on `request` |
| 402 | 11303 | `/api/voicecall/answer` | `callerId, callId, status, codec (or ""), rtcpAddress, rtpAddress, session_id` (+ `extendData, subCommand:3`); **no imei** | callee: accept (0) / decline (3) |
| 408 | 11304 | `/api/voicecall/answerack` | `calleeId, callId, status:0, imei` | caller, on `answer` |
| 405 | 11305 | `/api/voicecall/cancel` | `callerId, callId, callType, status:0, imei`. `callerId` carries the **peer's** id (the IPC field is `toId`) | caller, before an answer |
| 409 | 11306 | `/api/voicecall/endcall` | `uidTo, callId, status:3, imei` | either side, connected |
| 406 | 11311 | `/api/voicecall/logendcall` | `call_id, partner_id, status, logdata, duration, role, imei` | either side, at the end |
| 411-414 | 11307-11310 | `holdreq / holdresp / unholdreq / unholdresp` | `toId` | not used by the engine |
| 12006 | 12006 | `/api/voicecall/conf` | `calleeId, callId, isOnCam, isOnMic, data` | camera / mic state |
| 12064 | 12064 | `/api/voicecall/requestsharescreen` | `uidTo, callId, status` | screen share on/off |

Field values:

- `callId`: chosen by the caller and kept for the whole call. It must be below 2^31: the server
  answers error 114 for larger ids on `requestcall`, `cancel` and `logendcall`. The real helper's
  ids are about 1.83e9; zcall draws from `[1e9, 2^31-1)`. **[V-engine]** (live test 2026-09-30)
- `typeRequest`: 1 voice, 3 video (`makeCall.type`). `callType`: 0 voice, 1 video. **[V-engine]**
- `codec`: `"[]\n"` in 401 and in a decline. Otherwise
  `[{"dynamicFptime":0,"frmPtime":20,"name":"opus/16000/1","payload":112}]\n`. **[V-engine]**
- `extendData`: JsonCpp text (keys sorted, no spaces, trailing `\n`); see §2.4. **[V-engine]**
- 406 `status`: 50 connected, 103 not connected (cancelled, unanswered or failed), 160 declined.
  `logdata` is a JSON string with `Codec`, `NewZRTC`, `RxTotalPkt`, `SrtpMode`, `TxTotalPkt` and
  `sysInfo`. `role` is a boolean, true for the caller. `duration` is in seconds. **[V-engine]**
- 12006: `isOnCam` 1/0/-1 (-1 = unchanged). Despite its name, `isOnMic` is a **mute** flag:
  1 shows our microphone as muted on the phone. **[V-engine]** (live test 2026-10-01)

zalor: `signal::OutgoingSignal`, `OutgoingSignal::http_params(imei)` (exact key order) and
`parse_http_params`. `SignalCommand::{code, api_id, path}`. Tests: `tests/signal.rs`.

### 2.2 Responses (recvSignal)

The bundle hands the HTTP answer's `data` back unchanged as `recvSignal N`. **[V-bundle]**
Only the answer to 401 drives the call:

| field | meaning | |
|---|---|---|
| `status`, `msg` | non-zero, or no `servers`: the call cannot be made | [V-engine] |
| `servers[]` | `{rtpaddr, rtcpaddr, rtpIPv6?, rtcpIPv6?}`, `"ip:port"` strings, UDP (port 4200 in tests) | [V-engine] |
| `sessId` | the session. Its first 30 bytes are the SRTP master key and salt (§4.3) | [V-engine] |
| `fromId`, `toId` | our and the callee's **media UIDs** (9 digits), not the 18-19 digit Zalo ids | [V-engine] |
| `zrtc_config` | media tuning (`srtpMode`, `minAudioDelayMs`, AEC/NS flags, ...) | [V-engine] |

The engine ignores the answers to 402, 405-409, 416, 12006 and 12064 (acks). **[V-engine]**
The exact response envelope (error codes beside `status`) was not seen. **[I]**

zalor: `signal::RequestCallResponse`, `CallEngine::on_response(SignalCommand, &data, now)`.

### 2.3 Controls (server to client)

These arrive in the realtime `controls[]` list (601 push, or the 603 answer to a poll). Each
`content` is `{act_type: "voip", act, data}`. `data` may be JSON text: the bundle parses it when it
starts with `{` or `[`. **[V-bundle]** (`zalo_realtime::ControlEvent` already parses it.)

The bundle drops a control whose `data.ts` is more than 60 s old. It also suppresses incoming
`request` / `group_request` when the user disabled call notifications, and adds
`inCallStatus: "zalo"` to them when a call is already running. **[V-bundle]**

| `act` | `data` (fields read) | meaning | |
|---|---|---|---|
| `request` | `callId, uidN` (caller Zalo id), `uidFrom` (caller UID), `uidTo` (our UID), `session`, `rtpAddress, rtcpAddress` (caller's relay), `params` (JSON text: `Dname, avatar, sessId, zrtc_config, extendData`), `ts` | incoming call | [V-engine] |
| `ring_ring` | `callId` | callee rings | [V-engine] |
| `answer` | `callId`, `status`, `params` (JSON text: `rtpSerIp, status`) | callee answered (status 0) or declined (3, no extendData). Also sent when **our own account** answered on another device | [V-engine] |
| `answer_ack` | | caller's 408 | [V-engine] |
| `end_call`, `cancel`, `reject`, `busy` | `callId` | the peer ended / cancelled / declined / is busy | [V-engine] |
| `onoff_camera` | `params.type` 1 on, 0 off | peer camera | [V-engine] (capture 2026-10-01) |
| `mute_audio` | `params.type` 1 muted | peer mic | [V-engine] (capture 2026-10-01) |
| `share_screen` | `params.type` / `status` 1 sharing | peer screen | [I] (assumed, not captured) |
| `group_*` | | group calls (§6) | [V-bundle] (names) |

`callId` can also come as `id`. Ids come as numbers or strings. **[V-engine]**

zalor: `signal::VoipControl::{parse_content, parse}` gives `CallControl`, and `is_stale(now_ms)`.
`to_content()` writes the same shape for fakes. The exact server-side shape of `request` has been
seen only through the engine's reads. **[I]**

### 2.4 extendData

This is how each side tells the other its media capabilities and relay. It is sent in 416
(caller) and 402 (callee), and the callee gets the caller's in `request.params.extendData`.
**[V-engine]** (the key set is what the real helper sent):

```
callType (0/1), fecTP 0, gccAudio 1, gccEarlyCall 0, gccMode 1, gccSVLR 1, maxFT 60,
newZrtc 1, p2p [{ip, port, type}], packetMode 2, platform 2, sP2P 0,
serverAddr [{rtp, rtcp, rtpIPv6, rtcpIPv6, tpType 0}], spTcp 1, srtcp 0, srtpMode 1,
supportCallBusy 1, supportHevcDecode 0, tpType 0, video {codec [{name "h264", payload 97}]}
```

The callee adds `numServers 0`, `select2side 1` and `supportCallBusy 0`. In `p2p`, type 0 is a
local address and type 1 is the public address the relay reported (`"ip|port"` in the InitZRTP
answer). zcall offers `sP2P 0` (relay only), but still lists candidates: the phone ignores our P2P
bind without them. **[V-engine]**

zalor: `signal::ExtendData::{native, native_callee, parse, to_jsoncpp}`.

## 3. Call flows

Timers come from `ZCallConstParam` **[V-engine]**: 15 s for the callee to start ringing
(`kDefaultToRingingTimeOut`) and 45 s of ringing (`kDefaultHandshakeTimeOut`).

### 3.1 Outgoing, answered

```
caller (zalor)                       server                         callee
401 requestcall {callId, type} --->
<--- recvSignal 401 {servers, sessId, fromId, toId, zrtc_config}
InitZRTP (UDP) to every server, keep the fastest token   (§4.1)
416 request {relay, session, codec, extendData} --->  control request --->
                                                      <--- 407 ringring
<--- control ring_ring                     (15 s timer -> 45 s timer)
                                                      <--- 402 answer status 0 {callee extendData}
<--- control answer {params.rtpSerIp}
Start media on rtpSerIp's relay, EndCall to the other relays
408 answerack --->
... audio ...
409 endcall {uidTo} --->                       control end_call --->
406 logendcall {status 50, duration} --->
```

Every step is **[V-engine]**. The 401-before-InitZRTP-before-416 order and the server-side
translation of 416 into the callee's `request` are **[V-engine]** and **[I]** respectively.

Details:

- A `requestcall` failure (status or no servers) ends the call with 406 status 103 and no media.
  **[V-engine]**
- Video: after connecting, send 12006 `isOnCam` with our camera state. The engine repeats it 2 s
  later because the phone missed the first. **[V-engine]** (zalor sends it once.)
- **Lost answer.** Peer RTP can arrive before the `answer` control. The first packet means the
  callee is in the call, so the caller shows ringing. 50 packets (1 s) with still no answer means
  the control was lost: connect on our relay. **[V-engine]** (2026-10-12)
- Ringing while waiting: the caller pings every relay that gave a token, every 6 s, until the
  answer. Without this, the relay dropped a call that rang for 13 s. **[V-engine]** (2026-11-18)

### 3.2 Incoming

```
<--- control request {callId, uidN, uidFrom, uidTo, session, rtpAddress, params}
407 ringring --->                      (ring; UI accept / decline)
accept:  InitZRTP cmd 12 to the caller's relay (only that one)
         402 answer status 0 {codec, extendData (callee), relay = caller's, session_id} --->
         start media on that relay
decline: 402 answer status 3 {codec "[]\n", extendData "{}\n", no relay} --->
         406 logendcall status 160 --->
```

**[V-engine]** (capture 2026-09-30). The callee always uses the caller's relay
(`request.rtpAddress` = `extendData.serverAddr[0].rtp`). 402 waits for the InitZRTP answer so that
it can carry our public P2P candidate. **[V-engine]**

The real helper also sends a `request` `action` (id 5 answer, 8 reject) to the bundle. Those are
UI-statistics actions and do not reach the server. **[V-bundle]** zalor skips them.

### 3.3 Ending, and multi-device

| situation | signals | 406 status | |
|---|---|---|---|
| we hang up, connected | 409 | 50 | [V-engine] |
| we hang up before the answer, or the setup / ring timer fires | 405 cancel | 103 | [V-engine] |
| we decline (or hang up while it rings) | 402 status 3 | 160 | [V-engine] |
| peer `end_call` / `cancel` / `reject` / `busy`, or relay EndCall | none | 50 connected, 103 otherwise | [V-engine] |
| peer `answer` with status 3 | none | 160 | [V-engine] |
| incoming call, then `answer`, `end_call` or `cancel` before we answered (another device of ours took it, or the caller gave up) | **none**, call dropped silently | none | [V-engine] |

Duplicates: an ended `callId` is remembered for 60 s (at most 256 ids). A `request` for it is
ignored, which covers a `cancel` that overtook its `request` and polling re-delivering a request.
A second `request` while a call is running is ignored. **[V-engine]**

The relay can also end the call: a server-reply EndCall (`MsgType 2, cmd 3`) from the relay in use,
for this callId. EndCall acks from the other probed relays must not end it. **[V-engine]**

zalor: `call::CallEngine` implements §3.1-3.3, the timers and the ended-id memory. Tests:
`tests/call_flow.rs`, including a caller and callee wired through a fake server and fake relay.

## 4. Media transport (1-1, relay)

The packet formats are already in `zalo_call::{zrtp, rtp, srtp, rtcp}`, with vectors. This section
covers the session logic.

### 4.1 InitZRTP: choosing a relay

- Send `RequestInitZRTP` (`MsgType 1`, magic 0x7e, cmd 11 caller / 12 callee, sub 2; payload
  `callId, peer UID, u16str sessId`) to **every** relay of 401. The callee sends it only to the
  caller's relay. **[V-engine]**
- A relay answers `MsgType 2` with the same cmd: `res` (0 = accepted), `callId`, a **token**
  (u32), and our public address `"ip|port"`. Wait 600 ms after the first answer, or less if all
  have answered. Resend after 1 s while nothing has answered, at most 3 times. Keep the
  lowest-RTT relay. **[V-engine]** (all answered within about 35 ms in the 2026-09-29 capture)
- No accepting relay: the caller cancels (405), and the callee sends its 402 and then hangs up.
  **[V-engine]**

### 4.2 Running

- At start, keep the relay named by `answer.params.rtpSerIp` if we have a token for it, otherwise
  ours. Send EndCall (cmd 3, payload callId) to every other relay that gave a token. **[V-engine]**
- Ping (cmd 2, magic 1, u16str sessId) to the kept relay at once, then every 6 s. **[V-engine]**
- `ReqForward` (cmd 32, magic 1): sub 8 with `04 00 00 00 00 00 00 00` once, 200 ms after start.
  Then sub 10 every second with six u32 LE `[20, 0, 1, 1, rx packets in the last second, 0]`.
  **[V-engine]** (the meaning of the other words is unknown)
- Audio up: `MsgType 3 | u32 token LE | SRTP(RTP)`. Audio down: `MsgType 4 | SRTP(RTP)`, no token.
  **[V-engine]**
- No peer audio for 20 s: hang up. **[V-engine]**
- RTCP feedback (TWCC 50 ms, SR/RR 1 s) and video (types 13/14) are in `RelaySession`; see §9.
  P2P (type 0x7f; bind to the peer's candidates; the phone moves to P2P on its own) is
  implemented in zcall but **not** in `RelaySession` yet.

### 4.3 Keys: no in-band key exchange

There is no DH or ZRTP-style key agreement. The server hands both sides the same `sessId`
(401 answer / `request.session`). The SRTP master key is `sessId[0..16]` and the master salt is
`sessId[16..30]`, through the RFC 3711 KDF. The cipher is AES-128-CM with an 80-bit HMAC-SHA1 tag,
and the ROC is tracked per RFC 3711 §3.3.1. **[V-engine]** (`srtp-aes.js`, vectors in
`tests/js_vectors.rs`). In practice the server can decrypt the media.

Key source, **verified live (2026-12-06)**: when `zrtc_config.srtpKey` is non-empty it is the key
input (`parseCallConfig`); the session id is used only when `srtpKey` is empty. The first incoming
call answered by zalor failed both ways because zalor keyed with the session: the request had a
152-char session and a 30-char `srtpKey` (`srtpMode 1`), and the phone's packets authenticated
only with `srtpKey`. With it, both directions worked: audio tx 16474 / rx 16380 and video tx 8166
/ rx 28873, `rx_bad` 0. **[V-live]** The `request` control also carries the session twice, as
`session` and as `params.sessId`.

zalor's `RelaySession` therefore sends with `srtpKey` from the first packet when it is non-empty,
and with the session otherwise, on both sides (the caller reads `zrtc_config` from the 401
answer). It keeps a key ring as a safety net: the other keys (the session, then `params.sessId`)
follow. A peer packet that fails with the active key is tried with the engine's fallback ROCs
(0, guess ± 1), then with the other keys. If the active key never authenticated a packet and
another key does, that key becomes the active one for sending too. The HMAC tag makes a false
match negligible. The app logs the key source (never the bytes), the `zrtc_config` SRTP switches,
the shape of the `request` control, and the first bad packets (MsgType, length, RTP fixed header,
SSRC owner, reason) at debug level.

### 4.4 RTP

1-1 audio header: 20 bytes. `0x90`, PT 112, a random initial seq and ts, ts += 320 per frame.
SSRC = our **media UID**. One-byte extension `0xBEDE` with TWCC (id 5). **[V-engine]**
`zalo_call::rtp::AudioRtpHeader`.

zalor: `relay::RelaySession` (sans-IO: `prepare`, `start`, `send_audio`, `handle_datagram`,
`handle_timeout`/`poll_timeout`, `poll_transmit`, `poll_event`, `stop`). It reports
`Prepared(relay)`, received `Audio{index = roc<<16|seq, ssrc, payload}`, and `MediaEvent`s
(`FirstPeerAudio`, `PeerAudioStream`, `Timeout`, `ServerEnded`) for the `CallEngine`. It drops
datagrams from addresses that are not its relays, and duplicate packets (last 256 indices).
Relays must be IP literals (no DNS).

## 5. Audio

- Opus, 16 kHz, mono, 20 ms (`opus/16000/1`, PT 112). **[V-engine]**
- Encoder (`audio-io.py` 1-1 defaults): VoIP, 32 kb/s, complexity 10, in-band FEC on with 5 %
  expected loss (off with `audioFecInband` false). **[V-engine]**
- Jitter buffer: the floor is `zrtc_config.minAudioDelayMs` (80-100 ms in 1-1 calls, 100 by
  default) and the ceiling is `maxAudioDelayMs` / `audioJitterMax` (200 ms). Lost frames use FEC
  from the next packet when it is there, otherwise PLC (at most 100 ms), then silence.
  **[V-engine]**
- Muted: keep sending encoded silence. The mute state goes to the phone through 12006.
  **[V-engine]**
- zcall runs echo cancellation and noise suppression through PipeWire. zalor does none yet.

zalor, `crates/zalo-call-media`:

| piece | what |
|---|---|
| `codec::{Encoder, Decoder}` | `opus-pure` 0.2.6 (pure Rust, BSD-3-Clause): `encode_s16`, `decode_s16`, `decode_fec_s16`, PLC |
| `jitter::JitterBuffer` | keyed by the extended sequence; target = 20 ms + 4 × RFC 3550 jitter, clamped to [min, max]; FEC, PLC, quiet after 5 PLC frames; late, duplicate, reset and shrink handling |
| `pipeline::{AudioSender, AudioReceiver}` | mute, speaker-off, decode carry for packets longer than 20 ms |
| `device::{CaptureConverter, PlaybackConverter}` | any device rate and channel count to and from 16 kHz mono (downmix, linear resampler with a 31-tap low-pass when going down) |
| `queue::PcmQueue` | bounded 16 kHz FIFO between the device thread and the call loop |
| `device::FakeDevice` | the same converters, driven by tests (no sound card) |
| `cpal_io::CpalAudio` (feature `cpal`) | default or named input/output via cpal 0.18; f32, i16, i32 and u16 devices |

Tests (`tests/loopback.rs`): Opus round trip and FEC/PLC; a muted sender; and a 3 s loopback. The
loopback runs a 48 kHz stereo fake mic through Opus, `RelaySession` SRTP, a fake relay that drops
1/17 of packets and swaps pairs, and the jitter buffer, out to a 44.1 kHz fake speaker. It checks
that the 440 Hz tone survives and that no device is opened.

## 6. Group calls (not implemented)

Group calls use separate signalling: 12433 `group/requestcall`, 12434 `group/request`, 12436
answer, 12437 cancel, 12438 endcall, 12439 ringring, 12445 state, 12446 finish, 12097 ping,
12098 broadcast, 12043 join, 12044 sharescreen. Their controls are `group_*`. They also use an SFU
(port 3000, ZaviPing, per-member SSRC, `zrtcConfig.srtpKey` or plain RTP). **[V-bundle]** for
the paths and keys, **[V-engine]** for the flow. `CallEngine` ignores `CallControl::Group`, and
`zalo_call::zrtp` already has the group packet builders.

## 7. Wiring calls into the app (not done here)

`zalo-call` does not depend on `zalo-client` or `zalo-realtime`. The app drives it like this:

1. **Controls.** For each `zalo_realtime::RealtimeEvent::Control(ev)` with
   `ev.act_type == "voip"`, call `VoipControl::parse(&ev.act, &ev.data)`. If `data` has no `ts`,
   fill `ts_ms` from `ev.ts`. Then call `engine.on_control(ctl, wall_ms, Instant::now())`.
2. **Signals.** Implement `call::CallIo::send_signal`: take `signal.command()`, encrypt
   `signal.http_params(imei)` with the session key, and `GET` the path on the `voice_call` domain.
   `zalo-client`'s `endpoints_table` already lists ids 11300-11311 / 12006 / 12064 under
   `DomainType::VoiceCall`. Feed the decrypted `data` to
   `engine.on_response(signal.command(), &data, now)`.
3. **Media.** In `CallIo::media`, map the commands to a `RelaySession` on a UDP socket:
   `Negotiate` creates it (random seq/ts), `Prepare` calls `prepare`, `Start` calls `start`,
   `Stop` calls `stop`, and `Mute` sets `AudioSender::set_muted`. Forward `RelayEvent::Prepared`
   to `engine.on_relay_prepared` and `RelayEvent::Media` to `engine.on_media_event`. Call
   `engine.set_media_stats(rx, tx)` from `RelaySession::stats` before ending.
4. **Audio loop** (every 20 ms, on the playback clock):
   - mic: `PcmQueue::pop_frame`, then `AudioSender::encode`, then `RelaySession::send_audio`;
   - received audio: `RelayEvent::Audio`, then `AudioReceiver::push`;
   - speaker: `AudioReceiver::pull`, then push to the speaker `PcmQueue`.

   Start `CpalAudio` on `Start` and drop it on `Stop`. Seed `JitterConfig::min_delay` from
   `zrtc_config.minAudioDelayMs`.
5. **Timers.** Call `handle_timeout` on both state machines at the earlier of their
   `poll_timeout()`.
6. **UI.** `CallEvent::Incoming` (ring, then `answer()` or `reject()`), `Phase`, `PeerMedia`,
   and `Ended` (the chat "call" line with its duration). For outgoing calls, draw `dial(peer, kind,
   call_id_from_random(rand))`.

## 8. Open questions

- The raw server bodies of `requestcall` and of the `request` / `answer` controls, which are known
  here only from the engine's reads. A zalor capture of one call would settle §2.2 and §2.3.
- Whether the server accepts 402 / 416 without `imei` beyond what the bundle sends.
- The meaning of the `ReqForward` sub 10 words, and of sub 8.
- P2P (the phone moves audio to P2P when it can, and relay audio may thin out without our
  binding) is missing from `RelaySession`.
- Video (§9.10): whether the phone answers our NACKs with retransmissions, whether it accepts
  our retransmissions (we resend the identical SRTP packet), what `requestaudio2video` (12056)
  does, and the send-side bandwidth estimator (we stay on the start rung).
- Echo cancellation and noise suppression for the cpal path.

## 9. Video

1-1 video calls. Sources as in §0: the call controller of the PC bundle (**[V-bundle]**), and
zcall's `native-engine/video.js`, `backends/zrtc-media.js`, `rtcp.js`, `send-rate.js`,
`engine-core.js` and its call window `plugins/zcall/ui/call.js` (**[V-engine]**, with the dates of
the zcall captures and live tests they cite). **[I]** marks what is inferred. zalor has no capture
of a video call either.

### 9.1 Asking for a video call

- The bundle's `makeCall` sends `type` 1 (voice) or 3 (video) to the native helper, 5 / 6 for
  groups (`o = group ? (video ? 6 : 5) : (video ? 3 : 1)`). **[V-bundle]**
- 401 `requestcall` carries it as `typeRequest` 3; 405 `cancel` as `callType` 1; `extendData`
  has `callType` 1 and `video: {codec: [{name: "h264", payload: 97}]}`, `supportHevcDecode` 0.
  The `codec` field of 401 / 416 / 402 stays the Opus list. **[V-engine]**
- The callee learns it from the caller's `extendData.callType` (1 = video) in `request.params`.
  **[V-engine]**
- 12056 `/api/voicecall/requestaudio2video` is in the bundle's API table, but its `sendSignal`
  switch has no case for it: the PC client never sends it. **[V-bundle]** What it does is
  unknown. **[I]**

### 9.2 Codec and packetization

- H.264. With `supportHevcDecode` 0 the phone sends H.264 (High profile, progressive, CABAC);
  with HEVC announced it sends H.265 in the same packetization. **[V-engine]** (capture
  2026-10-01) VP8 / VP9 are not used.
- What the PC side sends: zcall's call window encodes with WebCodecs (Chromium's OpenH264):
  `avc1.42E01E` (Constrained Baseline, level 3.0) up to 640 pixels on the long side, `42E028`
  (level 4.0) above, Annex-B, real-time; a 1920x1080 picture at level 3.0 never showed on the
  phone. **[V-engine]** Whether Zalo's own `ZaloCall` encodes Baseline too is not known; the
  phone decodes zcall's. **[I]**
- **Not RFC 6184.** The RTP payload is a piece of the **whole Annex-B access unit** (start codes
  included): either the whole unit (it starts with `00 00`), or a fragment behind a 2-byte header
  `1c 80` (first), `1c 00` (middle), `1c 40` (last). `1c` reads as an FU-A indicator (type 28, NRI
  0) and the second byte as an FU header with S / E bits and NAL type 0, but the unit cut up is
  the access unit, not one NAL unit. The phone's fragments carry 1068 bytes (1070 with the
  header). The marker bit is on the last packet of a frame; all packets of a frame share the
  timestamp. **[V-engine]** (capture 2026-10-01)
- Group calls use another packetization (SVC NAL units 14 / 15 / 20 dropped, an SFU extension);
  not covered here. **[V-engine]**

### 9.3 RTP, SSRC, relay and SRTP

- Payload types: **98** on every packet of a key frame (SPS / PPS / IDR), **97** on the others,
  one RTP sequence for both. The phone also sends **PT 100** with a sequence of its own (FEC?);
  zcall ignores it. **[V-engine]** zalor drops PT 100 before the ROC, NACK and statistics, so
  its sequence cannot disturb them. **[I]**
- SSRC = the sender's media UID, **the same SSRC as its audio**, with a video sequence number and
  ROC of its own; clock 90 kHz. Our header is the 20-byte audio layout (`0x90`, one-byte
  extension `0xBEDE` with transport-cc id 5) with PT 97 / 98 and the marker. The transport-wide
  sequence is **shared** by audio and video. **[V-engine]**
- Relay: up as `MsgType` 13 (`0x0d`) with the u32 LE token, down as 14 (`0x0e`) without it, on
  the same relay, socket and token as the audio. P2P: kinds 8 (video) and 9 (video RTCP).
  **[V-engine]**
- SRTP: the same session keys as audio (§4.3), AES-CM + HMAC-SHA1-80, indexed by the video
  sequence and ROC. **[V-engine]** Since audio and video share the SSRC and the keys but count
  their sequences separately, an audio and a video packet with the same index get the same
  AES-CM keystream (a two-time pad). zalor matches the wire format. **[I]**
- RTCP is plain (no SRTCP) behind the 5-byte relay header: `MsgType` 5 (`0x05`, the "audio FEC"
  type) carries the audio RTCP, 15 (`0x0f`) the video RTCP; sender SSRC = our UID, media SSRC =
  the peer's UID. **[V-engine]** (strace of `ZaloCall.exe`, 2026-09-29 / 30)

### 9.4 Resolution, frame rate and bitrate (`zrtc_config`)

- The server sends a ladder in `zrtc_config.bwProfiles` (`[{id, res, fps, bitrate}]`, res = the
  shorter side). Seen in a call of 2026-10-08: id 1 240p 8 fps 30 kb/s, 2 240p 10 / 100, 3 360p
  15 / 300, 4 360p 20 / 500, 5 360p 24 / 700, 6 480p 24 / 900, 7 720p 24 / 1100. Bounds:
  `maxWidth` / `maxHeight` (1280 x 720), `codecMaxFps` (24), `maxBitrate` (1500),
  `startupBitrate` (300), `keyFrameIntervalMs` (0 = key frames only on request), and
  `bweSendSideHighLoss` / `bweSendSideLowLoss` (10 / 2 %). **[V-engine]**
- Landscape sizes per rung: 426x240, 640x360, 848x480 (a multiple of 16), 1280x720. **[V-engine]**
- macOS `ZaloCall` moves along the ladder with webrtc's send-side estimator (GoogCC: delay and
  loss from transport-cc, "Feedback timed out"). zcall's `send-rate.js` approximates it.
  **[V-engine]** There is no in-band resolution negotiation: each side encodes what its rung says
  and the decoder follows the SPS. **[I]**
- zalor: `zalo_call::video::plan_from_zrtc_config` reads the ladder (rungs under 100 kb/s are
  dropped, as zcall does) and starts on the highest rung at or under `startupBitrate`: 640x360,
  15 fps, 300 kb/s with the defaults. **It does not adapt yet** (no bandwidth estimator).

### 9.5 RTCP feedback

- What `ZaloCall.exe` sends: transport-cc (RTPFB fmt 15) about every 50 ms on the audio channel,
  covering audio and video; SR + SDES (empty CNAME) about once a second on the audio channel; RR
  (or SR) + SDES, generic NACK (RTPFB fmt 1) and PLI (PSFB fmt 1) on the video channel.
  **[V-engine]** No REMB or TMMBR was seen; bandwidth runs on transport-cc. **[I]**
- Without this feedback the phone's estimator sees a dead return path and stays on its lowest
  rung (240p, 8 fps, 30 kb/s; measured 2026-10-01). **[V-engine]**
- Key frame requests: the phone's PLI (PSFB fmt 1) or FIR (PSFB fmt 4) naming our SSRC asks for an
  IDR. **[V-engine]** zcall sends a PLI on a hole in the received video or a decoder error, at
  most one a second. **[V-engine]**
- NACK: zcall NACKs a hole of up to 64 packets at once, then every 40 ms, 5 times, forgotten after
  400 ms. **[V-engine]** zcall does not answer the phone's NACKs. Whether the phone retransmits
  for ours, and whether it NACKs us expecting a retransmission, is not known. **[I]**

zalor (`RelaySession`): transport-cc every 50 ms and SR + SDES every second (type 5), RR + SDES
every second once video arrived (type 15), NACK as above, `request_key_frame` (PLI, at most one a
second), `RelayEvent::KeyFrameRequest(Pli | Fir)` for the peer's requests, and a retransmission
of the identical SRTP packet for each NACKed sequence still in a 512-packet history **[I]**.
`RelayConfig::rtcp` turns the feedback off (it is on for voice calls too, as `ZaloCall.exe` does).

### 9.6 Key frames and sending

- Until our first key frame went out the phone shows nothing, so other frames are dropped and a
  key frame is asked of the encoder instead. **[V-engine]**
- The phone sends key frames rarely (2 in a 20 s call), so a hole is decoded through (the decoder
  conceals it) rather than freezing until the next key frame; only the very first frame must be
  a key frame. Frames go out in sequence order; a complete frame waits up to 200 ms (at most 3
  frames) for an earlier one. **[V-engine]** (over P2P packets came up to ~13 late)
- With `keyFrameIntervalMs` 0, zcall still sends a key frame every 10 s in case a PLI is lost.
  **[V-engine]**
- A 720p key frame is 30-70 packets; sent at once, a relay or home router dropped the tail.
  zcall paces frames of more than 8 packets at 8 packets per millisecond. **[V-engine]**
- The frame rate gate is a schedule (one frame per 1/fps, half a period of slack), not "at least
  1/fps since the last frame", which let only 9 of 15 frames a second through. **[V-engine]**

### 9.7 Camera on / off, answering without the camera, voice to video

- Our camera: 12006 `/api/voicecall/conf` with `isOnCam` 1 / 0 (`isOnMic` -1). The phone gets it
  as the control `onoff_camera`, `params.type` 1 on / 0 off; ours arrives the same way.
  **[V-engine]** (capture 2026-10-01) The caller sends it when it connects and again 2 s later,
  because the phone missed the first and showed the camera as off. **[V-engine]**
- With the camera off nothing is sent on the video stream. **[V-engine]**
- The incoming notice offers "answer without camera": 402 as usual, then 12006 `isOnCam` 0.
  **[V-engine]**
- Voice to video in the middle of a call: the official desktop client greys the camera button in
  a voice call (zcall copies this). **[V-engine]** The unused 12056 `requestaudio2video` (§9.1)
  may be the phones' way; not implemented. **[I]**

### 9.8 Screen sharing (not implemented)

- 1-1: 12064 `/api/voicecall/requestsharescreen` `{uidTo, callId, status}` (1 start, 0 stop).
  **[V-bundle]** (wrapper and keys) The screen then **replaces the camera** in the same video
  stream (same SSRC, PT 97 / 98, the same packetization; zcall encodes it at level 4.0, up to
  1280 px, 10 fps, 1.5 Mb/s). **[V-engine]** The peer's `share_screen` control is assumed to be
  `params.type` 1 / 0 like `onoff_camera`. **[I]**
- Group calls use 12044 and a separate share peer (UID = `shareScreenId`). **[V-engine]**
- In zalor it would be a screen source in place of the camera (`xcap` is already in `zalor-ui`)
  plus 12064; left out to keep this change to the camera path.

### 9.9 zalor's code

| piece | where |
|---|---|
| packetizer, frame assembler, SPS size, `zrtc_config` ladder | `zalo_call::video` |
| video RTP / SRTP up and down, pacing, RTCP feedback, PLI / FIR / NACK, retransmission | `zalo_call::relay::RelaySession` (`send_video_frame`, `request_key_frame`, `RelayEvent::{Video, KeyFrameRequest}`) |
| PLI / FIR / NACK parsing, FIR building | `zalo_call::rtcp::{parse_feedback, build_fir}` |
| 12006 repeat 2 s after connecting, camera state before answering | `zalo_call::call::CallEngine::set_camera` |
| I420 frames, RGBA / YUYV / NV12 / RGB conversion, scaling | `zalo_call_media::video::frame` |
| H.264 encoder (Constrained Baseline) and decoder | `zalo_call_media::video::codec` (OpenH264 0.9, built from source) |
| frame rate gate, rung size, key frames; assembly + decoding + "want a key frame" | `zalo_call_media::video::pipeline::{VideoSender, VideoReceiver}` |
| test pattern with a frame counter | `zalo_call_media::video::pattern::TestPattern` |
| camera (feature `camera`) | `zalo_call_media::video::camera` (nokhwa) |
| camera / decode threads, preview, fake peer | `apps/zalor/src/video.rs` |
| driver wiring | `apps/zalor/src/real/call.rs` (`CallInput::{Dial{video}, Camera}`) |
| pictures to the UI | `zalor_model::VideoFeed` (latest RGBA per source) |
| stage, picture-in-picture, controls, corner window, incoming prompt | `zalor_ui` `video_view.rs`, `call_bar.rs` |

Tests: `crates/zalo-call/tests/video.rs` (packetizer / assembler round trips with fragmentation,
reordering and loss; ladder; RTCP parsing; relay video both ways, pacing, PLI / FIR, NACK and
retransmission, feedback timers), `crates/zalo-call-media/tests/video_loopback.rs` (H.264 round
trip; a 3 s two-way call through a lossy fake relay with a lost first key frame, recovered by PLI,
and lost packets recovered by NACK), `apps/zalor/src/real/call_tests.rs` (a video call through
the driver, a localhost relay and the test-pattern camera), `apps/zalor/src/fake.rs` (the
simulated video call), `crates/zalor-ui/src/video_tests.rs` (headless UI).

### 9.10 Open questions

- A capture of a zalor video call with a phone: the phone's resolution and frame rate with our
  feedback, its RTCP, and whether it NACKs or retransmits.
- What the phone does with our retransmitted packets (zcall never sent any).
- The bandwidth estimator (we stay on the start rung, 300 kb/s by default).
- 12056 `requestaudio2video`, and 1-1 screen sharing on the wire.
