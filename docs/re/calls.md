# Calls: signalling and media

Stage 3. How a Zalo 1-1 voice/video call is offered, answered, declined and ended, how the
relay, session and keys are handed out, and how audio and video are carried (video: §9; group
calls: §10). It also maps each step to the zalor code in `crates/zalo-call` and
`crates/zalo-call-media`.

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
- zcall hangs up after 20 s without peer audio. **[V-engine]** zalor waits 90 s (its own choice), so
  that a lost minute or a change of network does not end the call.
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
- zcall runs echo cancellation and noise suppression through PipeWire (WebRTC's). zalor runs its
  own on the 16 kHz mic frames (`zalo_call_media::apm::AudioProcessor`, between the mic queue and
  the encoder; every frame sent to the speaker is its echo reference), in 1-1 and group calls:
  - AEC: the bulk speaker-to-mic delay from a cross-correlation (up to 500 ms), then a block
    frequency-domain adaptive filter (64 ms tail; one filter adapts, the other cancels and takes
    its coefficients when they do better), slower adaptation in double talk, and a per-band
    residual echo suppressor. On synthetic echo (100 ms, -6 dB) it removes 36 dB; with a
    near-end talker 32 dB of the echo goes while the talker keeps -1.2 dB (correlation 0.97).
  - NS: RNNoise through `nnnoiseless` (BSD-3-Clause, pure Rust), at 48 kHz by exact 3x
    resampling; -38 dB on white noise with the speech level kept.
  - AGC: target -18 dBFS, at most +20 dB, learned on speech only, limiter at -1 dBFS.
  - Feature `audio-processing` of `zalo-call-media` (on by default) brings in NS; without it AEC
    and AGC still run. About 0.6 ms of CPU per 20 ms frame (0.2 ms without NS). The app can turn
    parts off (`CallDriver::with_audio_processing`; the loopback tests do, since their fake relay
    echoes our own tone). `webrtc-audio-processing` was not used: its bundled build needs meson,
    ninja, libclang and a download of abseil.

zalor, `crates/zalo-call-media`:

| piece | what |
|---|---|
| `codec::{Encoder, Decoder}` | `opus-pure` 0.2.6 (pure Rust, BSD-3-Clause): `encode_s16`, `decode_s16`, `decode_fec_s16`, PLC |
| `jitter::JitterBuffer` | keyed by the extended sequence; target from the 98th percentile of the last 500 relative delays, up to 440 ms (zalor's own, above zcall's ceiling); waits for a late packet instead of skipping it, drops a backlog at once; FEC, PLC, quiet after 5 PLC frames; late, duplicate, reset and shrink handling |
| `adapt::AudioAdapter` | encoder follows the measured loss: 32 kb/s (5 % expected), from 3 % loss 24 kb/s (20 %), from 15 % 20 kb/s (25 %); worse at once, better after 8 calm samples |
| `pipeline::{AudioSender, AudioReceiver}` | mute, speaker-off, decode carry for packets longer than 20 ms |
| `device::{CaptureConverter, PlaybackConverter}` | any device rate and channel count to and from 16 kHz mono (downmix, linear resampler with a 31-tap low-pass when going down) |
| `queue::PcmQueue` | bounded 16 kHz FIFO between the device thread and the call loop |
| `device::FakeDevice` | the same converters, driven by tests (no sound card) |
| `cpal_io::CpalAudio` (feature `cpal`) | default or named input/output via cpal 0.18; f32, i16, i32 and u16 devices |

Tests (`tests/loopback.rs`): Opus round trip and FEC/PLC; a muted sender; and a 3 s loopback. The
loopback runs a 48 kHz stereo fake mic through Opus, `RelaySession` SRTP, a fake relay that drops
1/17 of packets and swaps pairs, and the jitter buffer, out to a 44.1 kHz fake speaker. It checks
that the 440 Hz tone survives and that no device is opened.

## 6. Group calls

See §10. `CallEngine` ignores `CallControl::Group`; the app hands those controls to
`zalo_call::group_call::GroupCallEngine`.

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
- Echo cancellation and noise suppression: done in zalor's own pipeline (§5); how it fares
  against a real room and speakers is not measured.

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
  15 fps, 300 kb/s with the defaults.
- zalor adapts (`zalo_call::bwe::RateController`, in `RelaySession`): every packet we send is
  recorded by its transport-wide sequence; the peer's transport-cc gives the loss and the
  queueing delay (the median of arrival − send over the last second, minus its minimum over
  15 s), its report blocks a fallback loss. Once a second: loss above `bweSendSideHighLoss`
  (10 %), a queue above 150 ms or no transport-cc for 2 s while sending video steps one rung
  down (two at 30 % loss), at most every 2 s; 4 clean seconds in a row (loss under
  `bweSendSideLowLoss`, queue under 40 ms, at least 10 packets of transport-cc) step one rung
  up, not within a backoff after a step down (10 s, doubled up to 60 s when a step up is
  followed by a step down within 15 s). Report blocks alone never step up. Each change is a
  `RelayEvent::VideoRung`; the app restarts the encoder at the rung's size, frame rate and
  bitrate, so the next frame is a key frame. The thresholds are zcall's (`send-rate.js`), the
  code is zalor's. **[I]** that the phone copes with mid-call size changes (the decoder follows
  the SPS, §9.4).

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
  a voice call (zcall copies this). **[V-engine]** 12056 `requestaudio2video` is only an entry
  in the bundle's API table: no `sendSignal` case, no wrapper with keys, and no control that
  could be its counterpart (`audio2video` appears nowhere else in the bundle; zcall never sends
  or receives it). **[V-bundle]** How the phone app switches (it does, from its in-call camera
  button) is therefore unknown: its request keys, whether the peer must accept, and whether the
  1-1 relay session then carries video without renegotiating `extendData.callType` cannot be
  told from these sources. zalor implements only what is verifiable: the camera button of a
  voice call is shown greyed out with an explanation, as Zalo PC does. A capture of a phone
  upgrading a call is needed (§9.10).

### 9.8 Screen sharing

- 1-1: 12064 `/api/voicecall/requestsharescreen` `{uidTo, callId, status}` (1 start, 0 stop).
  **[V-bundle]** (wrapper and keys) The screen then **replaces the camera** in the same video
  stream (same SSRC, PT 97 / 98, the same packetization; zcall encodes it at level 4.0, up to
  1280 px, 10 fps, 1.5 Mb/s). **[V-engine]** The peer's `share_screen` control is assumed to be
  `params.type` 1 / 0 like `onoff_camera`. **[I]**
- Group calls use 12044 and a separate share peer (UID = `shareScreenId`). **[V-engine]** zalor
  opens that peer (§10.5 "Screen"); the 1-1 behaviour above (the screen replaces the camera in
  the same stream) is also its fallback in a group call when 12044 gives no peer. **[I]**
- zalor: `CallEngine::set_sharing` sends 12064 (connected calls only); the app swaps the camera
  for a screen source (`crates/zalor-backend/src/video.rs` `ScreenCamera`, profile `screen_config`: up to
  1280x720, 10 fps, `maxShrScreenBr` or 1.5 Mb/s, a key frame at least every 5 s) and back. The
  source is picked in the call (screens, then windows, listed with `xcap`). A monitor streams
  through xcap's video recorder: X11, or on Wayland the xdg-desktop-portal screencast over
  PipeWire (the portal asks the user which screen to share; no extra crate). A window is grabbed
  10 times a second with `xcap::Window::capture_image` (X11; Wayland compositors do not let
  clients capture other windows, so pick a screen there). While sharing, the call shows "You are
  sharing …" with a stop button. Feature `screen-share` (on by default; `cargo dev` leaves it
  out). The rate controller's rung changes do not touch the screen's profile.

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
| camera / decode threads, preview, fake peer | `crates/zalor-backend/src/video.rs` |
| driver wiring | `crates/zalor-backend/src/real/call/mod.rs` (`CallInput::{Dial{video}, Camera, ShareScreen}`) |
| send-side rate control on the ladder | `zalo_call::bwe::RateController` (in `RelaySession`, `RelayEvent::VideoRung`) |
| (zalor's own) video pause below the lowest rung, silent group call ends after 90 s | `RateController::video_paused`, `RelayEvent::VideoHeld`, `GroupConfig::media_lost`; no new message to Zalo, only what is sent less or a normal leave |
| camera preview while ringing (outgoing, and the incoming prompt); closed on decline | `crates/zalor-backend/src/real/call/camera.rs` (`start_preview`), `zalor_ui::call_bar` |
| pictures to the UI | `zalor_model::VideoFeed` (latest RGBA per source) |
| stage, picture-in-picture, controls, corner window, incoming prompt | `zalor_ui` `calls/video_view.rs`, `calls/call_bar.rs` |

Tests: `crates/zalo-call/tests/video.rs` (packetizer / assembler round trips with fragmentation,
reordering and loss; ladder; RTCP parsing; relay video both ways, pacing, PLI / FIR, NACK and
retransmission, feedback timers), `crates/zalo-call-media/tests/video_loopback.rs` (H.264 round
trip; a 3 s two-way call through a lossy fake relay with a lost first key frame, recovered by PLI,
and lost packets recovered by NACK), `crates/zalor-backend/src/real/call/tests/video.rs` (a video call through
the driver, a localhost relay and the test-pattern camera), `apps/zalor/src/fake.rs` (the
simulated video call), `crates/zalor-ui/src/ui_tests/video_tests.rs` (headless UI).

### 9.10 Open questions

- A capture of a zalor video call with a phone: the phone's resolution and frame rate with our
  feedback, its RTCP, and whether it NACKs or retransmits.
- What the phone does with our retransmitted packets (zcall never sent any).
- How the rate controller (§9.4) behaves on real networks; whether the phone retransmits so our
  NACK-driven loss figures are lower than the transport-cc ones.
- 12056 `requestaudio2video` (a capture of a phone turning a voice call into a video call), and
  1-1 screen sharing on the wire (the phone's `share_screen` control).

## 10. Group calls

Group voice and video calls, and how zalor makes them. Sources as in §0: the PC bundle's
`/api/voicecall/group/*` wrappers and `sendSignal` switch (**[V-bundle]**: paths, keys and their
order), and zcall-native's `engine-core.js`, `backends/zrtc-media.js`, `rtp.js`,
`zrtp-packet.js` and `video.js` (**[V-engine]**: the values the macOS `ZaloCall` helper puts in
those keys, the flow and the media, checked by the zcall authors against a capture of Zalo for
macOS (2026-10-08) and in live calls with phones (2026-10-01 to 2026-11-28)). **[I]** is
inferred. zalor has made **no group call** yet; everything here is second-hand or inferred.

### 10.1 Asking for a group call

- The bundle's `makeCall(partners, video, isGroup, cb, groupInfo)` sends the helper `type`
  5 (voice) / 6 (video), `partner[]` (the invited members' Zalo ids, names, avatars, without
  us) and `groupInfo {id, name, avatar, maxUsers}` (`id` = the group's Zalo id,
  `maxUsers` = `group_call_max_users`). The group's header opens a member picker first
  (`GROUP_CALL` modal). **[V-bundle]**
- The helper does not repeat the type in 12433: `typeRequest` is the constant 1 for voice and
  video; the kind goes in 12434's `callType` (0 voice, 1 video). **[V-engine]**

### 10.2 Requests

All are `GET {voice_call domain}{path}?{common params}&params=<AES(JSON)>` like the 1-1 ones; the
signal number equals the API id. Key order is the bundle's (`JSON.stringify` of the wrapper's
object); keys the helper leaves undefined are dropped by `JSON.stringify`, so they are not sent.
`data` values are JsonCpp text (sorted keys, no spaces, trailing `\n`). **[V-bundle]** keys,
**[V-engine]** values.

| # | path | `params` keys as sent | values |
|---|---|---|---|
| 12433 | `group/requestcall` | `groupId, callId, typeRequest, data, partners` | `typeRequest` 1; `data` = `{extraData "", groupAvatar, groupId, groupName, maxUsers, noiseId: JsonCpp([ids])}`; `partners` = JsonCpp of the invited Zalo ids |
| 12434 | `group/request` | `callId, callType, data, session, partners, groupId` (no `calleeId`) | `data` = `{codec "", data: JsonCpp{groupAvatar, groupName, hostCall, maxUsers, noiseId [ids]}, extendData "", rtcpAddress, rtcpAddressIPv6, rtpAddress, rtpAddressIPv6}` (the SFU in use); without `partners` nobody rang (live 2026-10-01) |
| 12435 | `group/adduser` | `calleeId, callId, callType, hostCall, data, session, partners` | invite into a running call. zalor fills `data` like 12434's inner data **[I]** and leaves `calleeId` out |
| 12436 | `group/answer` | `callId, hostCall, data` | `data` = `{callType, codec "", extendData "", groupId, status}`; status 0 accept, 3 decline |
| 12437 | `group/cancel` | `callId, hostCall, data` | `data` = `{callType, duration 0, extraData "", groupId}` |
| 12438 | `group/endcall` | `callId, hostCall, data` | `data` = `{callType, duration, extraData "", groupId, status 0}` |
| 12439 | `group/ringring` | `callId, hostCall, data` | `data` = `{callType 1, extraData "", status 1}` |
| 12445 | `group/state` | `callId, hostCall, callType` | not sent by the helper; answer not seen |
| 12446 | `group/finish` | `callId, callType, data, duration, hostCall, status, joinTime` | `data` = JSON `{Codec, RxTotalPkt, TxTotalPkt, sysInfo}`; `status` 50 connected; `joinTime` ms |
| 12447 | `group/notify` | `callId, hostCall, callType, status, data` | not used |
| 12097 | `group/ping` | `callId, hostCall, userId, callstate, audiostate, videostate` | every `interval` (9-10 s); lower-case keys on the wire |
| 12098 | `group/broadcast` | same | our state: `callstate` 3, `audiostate` 1 muted, `videostate` **1 camera off** (the inverse) |
| 12043 | `group/join` | `userId, callId, hostCall, status, srcJoinCall, audiostate, videostate, data` | **not sent by zcall; values unknown.** zalor has the shape but does not send it |
| 12044 | `group/sharescreen` | `userId, callId, hostCall, status, audiostate, videostate, data` | `data` = `{shareScreenId}`; the answer names the share peer's UID |

Answers:

- 12433: `status`, `msg`, `callId`, `hostCall` (**our** media UID as the host), `groupId` (a
  number; kept when it is below 2^31), `interval` (the 12097 period, seconds when small),
  `callSetting {servers[], session, zrtcConfig}`, `toId` (the UIDs being rung), `noise` (the
  Zalo ids, as a list in `toId` order or a map) and `failedId`. They come in `data` or in a
  nested `data` / `params` string. Refused or incomplete (no session, SFU or `hostCall`): no
  call. **[V-engine]**
- 12434: `toId` again (the UIDs rung). **[V-engine]**
- 12097: `error` -3 "List incall empty" is normal while our own call still rings; any other
  error (e.g. -1 "uid invalid timestamp": we left on another device) ends the call, but only
  once no media came for 10 s, because the error also came 36 s into a call whose media kept
  flowing (live 2026-10-01). **[V-engine]**

### 10.3 Controls

| `act` | `data` (fields read) | meaning | |
|---|---|---|---|
| `group_request` | `id` (callId), `hostCall`, `groupId`, `receiverId` (our UID), `callType` (1 video), `callSetting` (JSON text: `servers, session, zrtcConfig`), `partnerInfo[] {userId, name, avatar, callState (3 in call), audioState, videoState}`, `interval`, `groupName`, `groupAvatar`, `Dname` | a group call rings us | [V-engine] |
| `group_answer` | `id`, `userId` / `fromId` | someone joined; our own UID: we answered on another device | [V-engine] |
| `group_ring_ring` | `id`, `fromId` (the member rung) | | [V-engine] |
| `group_end_call` / `group_cancel` | `id`, `userId` / `fromId` | a member left; before we answered, from the host or with our UID: the call is over for us (cancelled, or handled on another device); in the call, our UID: we were dropped | [V-engine] |
| `group_broadcast` | `id`, `userId`, `callState`, `audioState`, `videoState` | a member's state, every few seconds | [V-engine] |

The bundle treats `group_request` like `request` (call notifications off: dropped; a call
running: `inCallStatus: "zalo"`). **[V-bundle]**

### 10.4 Flow

```
outgoing: 12433 -> answer {callSetting, hostCall, toId, noise}
          group InitZRTP (cmd 11, host) to callSetting.servers
          -> 12434 (Zalo rings the members) -> 12098 -> 12097 every interval
          nobody in the call after 60 s -> 12437; we leave -> 12438 + 12446
incoming: group_request -> 12439 -> ring
          accept: group InitZRTP (cmd 12) -> 12436 status 0 -> 12098 -> 12097 ...
          decline: 12436 status 3
```

**[V-engine]** throughout. Details:

- **Members.** The invited are known by Zalo id until UIDs show up. 12433's `toId` / `noise`
  pair them when the lists line up; a single invitee is whoever answers; with several and no
  pairing the UIDs replace them nameless (zcall's 3-person call of 2026-11-28). A member is in
  the call from `group_answer`, a `group_broadcast` with `callState` 3, their first audio, or
  the SFU's room list. **[V-engine]**
- **Greeting.** A member who joins after our mic / camera change never saw that 12098, so ours
  is broadcast again when someone joins and once more 2 s later (live 2026-10-08). **[V-engine]**
- **Alone.** Everyone else gone (left, or never answered while we were the only one), the
  helper ends the call (`_countIncallPartner`). **[V-engine]**
- **Join later.** The PC bundle has no "group call in progress" banner and no join button: the
  12043 wrapper exists, but nothing in the bundle or zcall sends it. Phones show such a banner
  and join from it: §10.8. zalor remembers a group call that
  rang here and was not taken (declined, missed, or rung while in a 1-1 call) for up to 10
  minutes after the last control about it, unless its host cancelled it, and offers to join it.
  Joining runs the accept path (group `InitZRTP`, 12436 status 0) with the stored
  `group_request`. That the server accepts a late 12436 is **[I]**; if the SFU refuses, zalor
  says so and keeps offering the call.

### 10.5 Media (SFU)

- **Servers.** `callSetting.servers` are SFUs (port 3000), not 1-1 relays. **[V-engine]**
- **Joining.** Group `InitZRTP`: cmd 11 (host) / 12, sub 4 or 6, payload `u32, u32, session,
  extra [0, 5, video on, 1]`. Which of four payload layouts the SFU wants is **not settled**
  (zalo_call::zrtp::GroupInitLayout); a refusal moves on to the next one. The reply has the token
  but no public address (12 bytes). No P2P. **[V-engine]**
- **Keep-alive.** `ZaviPing` (cmd 0x33 sub 1, extra `[0, 5, video on]`; the bit tells the SFU we
  send video) every 5 s (the helper's period is not known). With it: the `VidQual` request
  (cmd 32 sub 13, `count, (uid, quality id)*`: which layer of each member's camera we want; id
  0xff without a layer table) and our layer table (sub 12). **[V-engine]** zalor names only the
  members whose tiles are on screen; whether the SFU stops forwarding the pictures of those left
  out is **unverified** (their packets are dropped undecoded either way).
- **Per member.** Each member's audio comes down as type 4 and video as 14, SSRC = their UID,
  each with its own sequence and ROC. The SFU sends cmd 50 with the UIDs in the room, and cmd 3
  when someone leaves (header UID = who; our UID with reason 1 = the host ended the call, 2 = we
  were kicked; others ignored, as the helper does). **[V-engine]**
- **Keys.** `zrtcConfig.srtpKey` only (no fallback to the session as in 1-1); empty means plain
  RTP (a live call of 2026-10-01 had none). `srtpNoSeq` / `audSrtpNoSeq` switch to AES-CM at
  index 0 with no tag (`srtp::unprotect_rtp_no_seq`). **[V-engine]** One key for all members:
  there is no per-participant key.
- **Our audio.** RTP extensions: audio level (RFC 6464, id 2) and capture time (id 13, NTP);
  **no transport-cc** (the SFU's feedback only follows video). **[V-engine]**
- **Our camera.** Simulcast exists (the Mac sends two layers at once: 480x240 / 100 kb/s and
  720x360 / 300 kb/s, 12 fps), but zalor, like zcall, sends **one layer**: the second spatial
  row of `zrtcConfig.groupcall.spatialLayers` (sizes = `maxWidth` / `maxHeight` x
  `factorNum / factorDen`), announced as layer 0 in sub 12. Announcing 0 / 3 / 6 while sending
  only one froze our tile on the phone (live 2026-10-08). Extensions: abs-send-time (3),
  transport-cc (5), the SFU layer (12 short / 14 long by `groupcall.codec`: 60/61 short, 4 none)
  with a per-layer packet counter, capture time (13). PT 98 key / 97 delta. Paced 8 packets per
  ms. **[V-engine]**
- **Members' video.** Key frames are told by their NAL units (the group PT is not settled), and
  the SVC NAL units (14, 15, 20) are dropped so the base layer decodes as AVC. **[V-engine]**
  zalor asks for the lowest layer (it does not report tile sizes yet). **[I]**
- **Speaking.** From each member's audio level: on when 4 of the last 10 packets are at or
  under -50 dBov, off 600 ms after the last such packet. **[V-engine]**
- **Feedback.** transport-cc (type 5) about the video we receive, every 50 ms; without
  feedback the SFU kept us on the members' lowest layer. PLI (type 15) per member, at most one a
  second. **[V-engine]**
- **Screen.** The helper shares the screen on a second peer (its own socket, `InitZRTP`
  (`[0, 0xff, 1, 0]`), `ZaviPing`, SSRC = the `shareScreenId` of 12044's answer).
  **[V-engine]** zalor does the same, in this order (`zalo_call::group_share::ShareSession`,
  `crates/zalor-backend/src/real/call/group/`):
  1. 12044 `{userId (our media UID), callId, hostCall, status 1, audiostate, videostate, data
     {"shareScreenId":0}}`; `audiostate` / `videostate` as in 12098 (`videostate` 1 = camera
     off). The values 0 for `shareScreenId` in the ask, and `status` 1 / 0, are **[I]**.
  2. `shareScreenId` of the answer (in `data`, a nested `data` / `params`, as for 12433).
  3. A second UDP socket; share `InitZRTP` (cmd 12, sub 4, `u32 0, u32 0, session, [0, 0xff, 1,
     0]`, control header UID = the share UID **[I]**) to the SFU our own session joined **[I]**;
     the reply's token goes on every later packet; retried 3 times a second.
  4. `ZaviPing` (no extra) with the share UID every 5 s **[I]** (period as the group's).
  5. The screen's video (H.264, `screen_config`: up to 1280x720, 10 fps, `maxShrScreenBr` or 1.5
     Mb/s, key frame at least every 5 s) as PT 98 / 97 with SSRC = the share UID, our group
     key (SRTP context of the share SSRC) and the camera's RTP extensions (abs-send-time,
     transport-cc, SFU layer, capture time) **[I]**. Our camera goes on on the main peer
     meanwhile, with its own preview off (the screen takes the local picture) **[I]**.
  6. Stop: 12044 `status 0, data {"shareScreenId": id}`, then `EndCall` (cmd 3, payload callId)
     under the share UID on the share peer **[I]**, and the camera preview is back. Leaving the
     call while sharing sends the 12044 stop before 12438.
  - **Fallback (the old behaviour).** 12044 failing, naming no `shareScreenId` (0 or absent), the
    share socket not opening, or the SFU refusing / not answering the share `InitZRTP` (a
    refusal at once, silence after 3 tries): no share peer; the screen replaces our camera on
    our own stream as in 1-1 calls, our state still says camera on. When the SFU had named a
    peer that is not used, 12044 status 0 is sent for it. **[I]**
  - **What other members see is not verified**: that Zalo clients show the share peer as a
    screen tile, and how they tell it from a member (the `shareScreenId` -> owner mapping is
    unknown), needs a capture. zalor does not show other members' shared screens as a distinct
    tile: a video stream whose SSRC is no member's UID is decoded into a feed nobody draws.

### 10.6 zalor's code

| piece | where |
|---|---|
| requests, controls, answers (12433 / 12044 / 12097), `callSetting` | `zalo_call::group` |
| the state machine: dialling, ringing, accept / decline, members, greeting, ping, alone, cancel / leave / finish, joinable calls, invites | `zalo_call::group_call::GroupCallEngine` |
| the SFU session: group `InitZRTP` with layout fallback, `ZaviPing`, `VidQual`, room / left, per-member SRTP or plain audio and video, speaking, our audio and paced camera, PLI, transport-cc | `zalo_call::group_media::GroupSession` |
| the screen share peer: share `InitZRTP`, `ZaviPing`, paced screen video under `shareScreenId`, `EndCall`, PLI / FIR; the engine's 12044 state (`set_sharing`, `GroupMediaCommand::{ShareStart, ShareStop}`, `GroupEvent::ShareFailed`) | `zalo_call::group_share::ShareSession`, `GroupCallEngine` |
| driver: signals of both families on one worker, one jitter buffer and decoder per member mixed to the speaker, one decode thread per member's camera | `crates/zalor-backend/src/real/call/group/` |
| model: `Call::group` (members, speaking), `OngoingGroupCall`, `CallCommand` / `CallUpdate` | `zalor_model::call`, `state/call_group.rs` |
| UI: the header's call buttons start a group call in a group; the incoming group prompt (group, inviter, who is in it, our camera's preview); the grid (tiles, names, muted, ringing, a green ring while speaking); "group call in progress" banner with Join / Join with video | `zalor_ui` `calls/call_bar.rs`, `calls/video_view.rs` |

Tests: `crates/zalo-call/tests/group_share.rs` (12044 in the engine: ask, answer, failure, stop
before the answer, leaving; the share peer against a fake SFU: init bytes, token, ping, SSRC and
PT of the screen's packets, pacing, EndCall, PLI / FIR, refusal, retries, plain RTP),
`crates/zalor-backend/src/real/call/tests/group.rs` (`group_screen_share_*`: a group call through the driver
against a localhost fake SFU: share peer opened, camera unaffected, stop, fallback without an id
and on a refusal) and `crates/zalo-call/tests/group.rs` (request shapes byte for byte, answers and controls,
the engine through outgoing / incoming / decline / join later / busy / cancel / ping errors /
invites, and the session against a fake SFU: layout fallback, retries, per-member decryption,
plain RTP, speaking, room and leave, pacing, `VidQual`), `zalor-model` `state/call_group.rs`,
`zalor-ui` `ui_tests/video_tests.rs` (grid, prompts, banner).

### 10.7 Open questions

- A capture of a zalor group call: which `InitZRTP` layout the SFU takes, whether a late 12436
  is accepted, the `ZaviPing` period.
- Whether 12043 with the Android values (§10.8) is accepted on the PC session; 12445 `group/state`'s answer
  (a better way to know whether a missed call is still going on).
- The member tile size → layer request (`VidQual` ids).
- Screen share on a capture: 12044's answer, the share peer's `InitZRTP` header UID and which
  SFU it goes to, the `ZaviPing` period, whether `EndCall` (or just silence) ends it, the SRTP
  context of the share SSRC, how members' share streams are announced (to show them as a tile),
  and whether the camera may run next to the screen.

### 10.8 Joining from the chat line (12043)

Source: Zalo Android 26.12.01, static reading (`rd4.R0`, `wi2`, `tbl`, `l5c`, `cbt.groupJoin`,
`b630.A`). Marked **[V-android]**: read from the client, never exercised from zalor.

- **The line.** A group call posts a `chat.recommended` message with `action`
  `recommened.groupcall`; `params` (JSON text) has `calltype` (1 video), `type` (0: going on,
  otherwise over), `callId`, `hostId`, `data` (an object, called `extraData`) and `members[]`
  (`{userId}`). **[V-android]** That the web session gets the same `params` as the phone is **[I]**.
- **Join.** Android sends socket command 457: `i32 callId, i32 hostCall, i32 userId, u8 0,
  i32 srcJoinCall, i32 0 (audiostate), i32 videostate, u16 len + data`. These are 12043's keys,
  in order. `userId` is our own id, `hostCall` the line's `hostId`, `data` the line's `data`,
  `srcJoinCall` 100 from the line and 101 from the banner button. **[V-android]**
- **Answer.** `data`: `status`, `msg`, `hostCall`, `id`, `userId`, `interval` (ms),
  `pingTimeout`, `gridMaxUser`, `callSetting` (`session`, and the object handed to the media
  engine), `partnerInfo[]` (`userId, name, avatar, callState, audioState, videoState, ownerId`).
  `status` 3: the call is over, drop the banner. **[V-android]**
- **zalor.** Lines up to 2 hours old (live ones and the newest history page) make the banner
  (`real/call/group_cards.rs`, `zalo_client::group_call_card`); a line with another `type` removes it.
  Join sends 12043 (`GroupCallEngine::join`), takes `userId` (else `receiverId`) as our media UID
  and `callSetting` as for 12433, then runs the SFU path of §10.5 without a 12436. A call that
  rang here keeps the 12436 path. **[I]** (that the answer's `userId` is the media UID)

### 10.9 Hold and resume (411 / 413)

- **Android** [V-android] (`q8t`, `o8t`, `m8t`, `yat`): sends socket commands 411 (hold) and 413
  (resume) with `i32 peerId, i32 callId, i32 0`; on `error_code` 0 it holds its own audio. The
  peer gets the same cmd as `{error_code, data:{id (callId), status, needACK}}`. An incoming hold
  mutes the receiver. Server setting `settings.supportResumeCall`.
- **PC** [V-bundle]: `holdreq` / `unholdreq` (and `holdresp` / `unholdresp`) with `{toId}`. The
  window has no hold button; the wrappers run when the native helper asks.
- **zalor** (1-1 only, connected): sends 411 / 413 with `{toId}`, plus 12006 (muted, camera off),
  which the phone is known to understand; sends silence and no video, plays nothing, and waits
  10 minutes instead of 90 s before hanging up for lack of media. An incoming hold is taken from
  a `voip` control `act` `holdreq` / `unholdreq`: **the names are assumed [I]**, not seen.
- **Open:** whether the server relays `holdreq` to a phone, under which `act`, and whether it
  also wants `callId`.

### 10.10 Connection notices and unanswered calls (zalor's own rules)

Android has the notices (`incall_quality_*`, `str_call_unstable_*`); its thresholds are in
native code and were not read, so these are zalor's (`zalo_call::quality`, sampled once a
second in 1-1 calls): no peer audio for 4 s is "Reconnecting"; more than 10 % of the audio
indices missing over 6 s is "their connection is unstable"; a peer report block about our SSRC
above 10 % is "your connection is unstable"; each clears below half its limit. A media timeout
ends in "Call ended: weak network" with "Call again"; an unanswered or busy outgoing call
offers "Call again" and "Voice message" (the chat's voice recorder).

zalor's own in-call tools use no new messages: per-person volume and "mute everyone for me" act on
the decoded audio here; push to talk mutes and unmutes our encoder without sending 12006 (others
keep seeing us as muted); a shared screen is replaced by black frames while something private is
on screen; call notes are a local file (`call-notes/<uid>.json`).
A shared screen is held back 200 ms in the client, and a pause drops what is held, so the pictures
captured between the first draw of a private thing and the pause are not sent (a capture or compositor
slower than that is not covered). A call that rings while another runs is recorded as missed. The held talk key is a 500 ms lease that the window renews; without
it the microphone is muted again. A connected 1-1 call with nothing from the peer for 20 s gives way
to a new incoming call.

### 10.11 Voice to video, and other Android in-call signals

Recovered from Android (static reading) but **not implemented**: they are socket commands of the
Android transport, and nothing shows what the PC session sends or receives for them.

- **Voice to video.** Request 412: `i32 peerId, i32 callId, i32 0`. Reply and peer push, same
  cmd: `data:{id, config, status, needACK, msg}` (`status` != 0: refused; `config` is opaque,
  handed to the media engine). `needACK` 1: the peer sends 423 `i32 0, i32 callId, i32 412`,
  then asks the user. Accept, decline and camera state are 421: `i32 peerId, i32 callId,
  i32 type (1 on, 0 off), u16 len + string, i32 reason` (10 accepted, 11 rejected, 13 camera
  toggle, 15 blocked). Gate `enableA2V` (401 reply and incoming request). The PC's table has
  12056 `requestaudio2video` with no wrapper, so its params are unknown. zalor has only the rules of the exchange
  (`zalo_call::upgrade`: 30 s to answer, 60 s for the prompt, no camera before agreement, tested
  between two peers), with no wire behind it and no button.
- **New relay mid-call:** 440 / 441 `{id, extraData}`; group ZRTP change 418 / 419
  `{sessId, servers[]}`; 447 updates `zrtcConfig`.
- **Partner device trouble:** 448 `{id, err_type, err_code}`.
- **Sticker in a call:** 444 `{id, type, data:{Sticker_id, Cate_id, sticker_type}}`.
- **Group add member** 456: `i32, u16 len + session, i32, i32 hostCall, u8 callType 1,
  u16 len + data, u16 len + partners`; `data` = `{rtpAddress, rtcpAddress, rtpAddressIPv6,
  rtcpAddressIPv6, data:"{hostCall, maxUsers, groupName, groupAvatar, groupId}"}` (the shape
  zalor's 12435 already sends).

### 10.12 Why a member did not join

Read from Zalo Android 26.12.01 (`hat.t` / `hat.u`, `o9t`, `aat`, `wma`, `b630`), **[V-android]**,
never seen on the PC session; that the PC `voip` controls carry the same `status` is **[I]**.

- **`group_answer` `status`** (Android cmd 454): 0 joined, 1 busy, 3 declined (what 12436 sends to
  decline), 5 their connection failed.
- **`group_end_call` `status`** (cmd 455): 1 their connection failed, anything else: left.
- **`failedId`** in the answers of 12433 / 12434 / 12435: an object `{zalo id: code}`: -1000
  unreachable, -102 their app has no group calls, -101 blocked; any other code shows nothing on
  Android. jadx prints these branches inverted (as written the "blocked" one could not be reached),
  so the pairing was checked in the bytecode (`dexdump` of `wma`: `if-eq` on -1000, -102, -101,
  each jumping to its own text). -1000 also marks every invitee of an add request that failed.
- **Ring time out** (`aat`): a member never rung (`callState` 1) is unreachable, a rung one did
  not answer.

zalor (`MemberOutcome`): the tile says why (a code not listed above: only "did not join"), with
"Ring again" (12435; not after a block or an unsupported app, at most three times per person in a
call, and only the owner and deputies where the member list is hidden); when nobody at all joined,
the reasons stay in the conversation until closed. zalor does not send `status` 1 itself while
busy (what Android sends then was not read).

## 11. Parts not implemented

- **Call history.** The bundle has no call history page. Calls are chat messages.
  **[V-bundle]**
- **A third person in a 1-1 call.** The helper sends the window an `addFriend` request; the
  `GROUP_CALL` picker offers friends and hands their (noised) ids back. The helper then talks to
  the group-call endpoints (12435 `group/adduser`) with no group. How the running relay call moves
  to the SFU, and what the first peer receives, is not known. **[V-bundle]** / **[I]**
- **Adding to a group call.** zalor has it: `GroupCallEngine::invite` sends 12435; the picker is
  the group's members who are not in the call. The `data` value and the answer's shape are
  **[I]**.

