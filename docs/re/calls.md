# 1-1 calls: signalling and media

Stage 3. How a Zalo 1-1 voice/video call is offered, answered, declined and ended, how the
relay, session and keys are handed out, and how audio is carried. It also maps each step to the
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
- RTCP feedback (TWCC 50 ms, SR/RR 1 s), video (types 13/14) and P2P (type 0x7f; bind to the
  peer's candidates; the phone moves to P2P on its own) are implemented in zcall. They are **not**
  in `RelaySession` yet.

### 4.3 Keys: no in-band key exchange

There is no DH or ZRTP-style key agreement. The server hands both sides the same `sessId`
(401 answer / `request.session`). The SRTP master key is `sessId[0..16]` and the master salt is
`sessId[16..30]`, through the RFC 3711 KDF. The cipher is AES-128-CM with an 80-bit HMAC-SHA1 tag,
and the ROC is tracked per RFC 3711 §3.3.1. **[V-engine]** (`srtp-aes.js`, vectors in
`tests/js_vectors.rs`). In practice the server can decrypt the media.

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
  binding), RTCP feedback and video are missing from `RelaySession`.
- Echo cancellation and noise suppression for the cpal path.
