//! Pure, I/O-free wire formats of Zalo's call engine.
//!
//! This crate is a Rust port of the packet and crypto layers of `zcall-native`,
//! the native Linux call engine shipped by Zalo-Linux
//! (`zalo-for-linux/native/engines/zcall`, itself exported from
//! Zalo-Linux-Native-Dev at commit `b331561`). The JavaScript sources it follows
//! are, module by module:
//!
//! | module     | JS source                                   |
//! |------------|---------------------------------------------|
//! | [`rtp`]    | `native-engine/rtp.js`                      |
//! | [`rtcp`]   | `native-engine/rtcp.js`                     |
//! | [`srtp`]   | `native-engine/srtp-aes.js`                 |
//! | [`zrtp`]   | `native-engine/zrtp-packet.js`              |
//! | [`callv2`] | `tools/lib/callv2-crypto.js` and the frame splitting of `native-engine/zcall-native.js` |
//!
//! Original work: Copyright (c) 2024-now doandat943 and Việt Nam Linux Family,
//! released under the BSD 3-Clause License (see the `LICENSE` of zalo-for-linux).
//! The zcall README and source headers carry no further authorship notice.
//!
//! Above the packets (`docs/re/calls.md`):
//!
//! | module     | what                                                        |
//! |------------|-------------------------------------------------------------|
//! | [`signal`] | typed `/api/voicecall/*` requests and `voip` controls        |
//! | [`call`]   | the 1-1 call state machine (`engine-core.js`), [`call::CallIo`] boundary |
//! | [`relay`]  | the relay media session: `InitZRTP`, ping, SRTP audio and video, RTCP feedback (`backends/zrtc-media.js`) |
//! | [`video`]  | 1-1 H.264 payloads: packetizer and frame assembler (`native-engine/video.js`) |
//! | [`group`]  | typed `/api/voicecall/group/*` requests and `group_*` controls |
//! | [`group_call`] | the group call state machine: members, ringing, joining later |
//! | [`group_media`] | the group (SFU) media session: group `InitZRTP`, `ZaviPing`, per-member audio and video |
//! | [`group_share`] | the screen share peer of a group call: its own `InitZRTP` / `ZaviPing` and the screen's video under `shareScreenId` |
//! | [`bwe`]    | 1-1 video send-side rate control on the `zrtc_config` ladder (`native-engine/send-rate.js`) |
//!
//! These are reimplementations from the behaviour of the JS engine and of the
//! official web bundle's call controller, not translations of their code.
//!
//! Everything here is synchronous and side-effect free: no sockets, no clocks,
//! no environment. Where the JS read `Date.now()` or an environment variable,
//! the value is a parameter instead; timers are `poll_timeout` /
//! `handle_timeout` pairs driven by the caller.

pub mod bwe;
pub mod call;
pub mod callv2;
pub mod group;
pub mod group_call;
pub mod group_media;
pub mod group_share;
pub mod quality;
pub mod relay;
pub mod rtcp;
pub mod rtp;
pub mod signal;
pub mod srtp;
pub mod upgrade;
pub mod video;
pub mod zrtp;

mod js;
mod json;
