//! What the user asked of the call task, and what the engine answered.

use super::{
    AudioIo, CallDriver, CallEvent, CallInput, CallKind, CallOutcome, CallPhase, CallUpdate,
    ClientEvent, Current, EndReason, Instant, Peer, PeerMedia, Phase, UserId, Value, VoipControl,
    call_id_from_random, missing_device_blocks_calls, outcome, random_u32, request_shape, wall_ms,
};
use zalo_call::signal::CONTROL_MAX_AGE_MS;

impl<A: AudioIo> CallDriver<A> {
    #[allow(clippy::too_many_lines)] // one arm per input
    pub(super) fn input(&mut self, input: CallInput, now: Instant) {
        match input {
            CallInput::Control { act, data, ts } if act.starts_with("group_") => {
                // An invitation the queue delivers again, or late, must not ring (the age
                // limit of 1-1 controls).
                if act == "group_request"
                    && ts.is_some_and(|ts| wall_ms().saturating_sub(ts) > CONTROL_MAX_AGE_MS)
                {
                    return log::info!("call: an old group invitation is ignored");
                }
                self.group_control(&act, &data, now);
            }
            CallInput::Control { act, data, ts } => match VoipControl::parse(&act, &data) {
                Ok(mut control) => {
                    if control.ts_ms.is_none() {
                        control.ts_ms = ts;
                    }
                    log::info!(
                        "call: voip control {act} (call {})",
                        data.get("callId")
                            .or_else(|| data.get("id"))
                            .map_or_else(|| "?".to_owned(), Value::to_string)
                    );
                    if act == "request" {
                        log::debug!("call: request control shape: {}", request_shape(&data));
                    }
                    self.engine.on_control(control, wall_ms(), now);
                }
                Err(e) => log::warn!(
                    "call: cannot parse voip control {act}: {}",
                    zalo_redact::scrub(&e.to_string())
                ),
            },
            CallInput::Dial { conv, peer, video } => {
                if self.engine.call_id().is_some() || self.group.is_active() {
                    self.emit(ClientEvent::CallEnded {
                        call_id: None,
                        conv,
                        peer,
                        outgoing: true,
                        video,
                        outcome: CallOutcome::Failed(zalor_ui::i18n::t("err.in_a_call").to_owned()),
                        duration_s: 0,
                        ts: super::super::map::now(),
                    });
                    return;
                }
                if self.refuse_for_missing_device() {
                    return;
                }
                let call_id = call_id_from_random(random_u32());
                self.muted = false;
                self.camera_on = video;
                let target = Peer {
                    id: peer.to_string(),
                    name: String::new(),
                };
                let kind = if video {
                    CallKind::Video
                } else {
                    CallKind::Voice
                };
                if let Err(e) = self.engine.dial(target, kind, call_id, now) {
                    log::warn!("call: cannot dial: {e}");
                    return;
                }
                log::info!(
                    "call {call_id}: dialling {peer} ({})",
                    if video { "video" } else { "voice" }
                );
                self.current = Some(Current {
                    call_id: Some(call_id),
                    conv: conv.clone(),
                    peer: peer.clone(),
                    video,
                    connected: false,
                });
                if video {
                    // Our picture while it rings.
                    self.start_preview();
                }
                self.emit(ClientEvent::CallStarted {
                    call_id,
                    conv,
                    peer,
                    video,
                });
            }
            CallInput::Answer if self.group.is_active() => {
                if let Err(e) = self.group.answer(self.camera_on, now) {
                    log::info!("call: group answer: {e}");
                }
            }
            CallInput::Decline if self.group.is_active() => {
                if let Err(e) = self.group.reject(now) {
                    log::info!("call: group decline: {e}");
                }
            }
            CallInput::HangUp if self.group.is_active() => {
                if let Err(e) = self.group.hangup(now) {
                    log::info!("call: group hang up: {e}");
                }
            }
            CallInput::Mute(muted) if self.group.is_active() => {
                self.muted = muted;
                self.group.set_muted(muted);
            }
            CallInput::Group(g) => self.group_input(g, now),
            CallInput::ShareScreen(source) => self.share_screen(source),
            CallInput::Answer => {
                if let Err(e) = self.engine.answer(now) {
                    log::info!("call: answer: {e}");
                }
            }
            CallInput::Decline => {
                if let Err(e) = self.engine.reject(now) {
                    log::info!("call: decline: {e}");
                }
            }
            CallInput::HangUp => {
                if let Err(e) = self.engine.hangup(now) {
                    log::info!("call: hang up: {e}");
                }
            }
            CallInput::Mute(muted) => {
                self.muted = muted;
                self.engine.set_muted(muted);
            }
            CallInput::Camera(on) => self.set_camera(on),
            CallInput::Deafen(on) => self.desk.deafened = on,
            CallInput::Volume { uid, percent } => self.desk.set_volume(uid, percent),
            CallInput::Talk(on) => self.talk(on),
            CallInput::PauseShare(on) => self.pause_share(on),
            CallInput::ResumeSound => self.desk.output_lost = false,
            CallInput::TileWidths(widths) => self.tile_widths(&widths, now),
            CallInput::BoostVolume => self.boost_volume(),
            CallInput::TestCamera(on) => self.test_camera(on),
            #[cfg(test)]
            CallInput::HoldVideo(on) => self.hold_video(on),
            CallInput::Hold(on) => {
                self.engine.set_held(on);
            }
        }
    }

    /// Declines the ringing call when Settings > Calls says not to take it without a
    /// microphone or speaker and one is missing.
    pub(super) fn decline_for_missing_device(&mut self, call_id: u32) -> bool {
        if !missing_device_blocks_calls() {
            return false;
        }
        log::info!("call {call_id}: declined, no microphone or speaker here");
        if let Err(e) = self.engine.reject(Instant::now()) {
            log::info!("call: decline: {e}");
        }
        true
    }

    #[allow(clippy::too_many_lines)] // one arm per case
    pub(super) fn call_event(&mut self, event: CallEvent) {
        match event {
            CallEvent::Incoming(inc) => {
                if self.decline_for_missing_device(inc.call_id) {
                    return;
                }
                let conv = (self.conv_for)(&inc.caller_id);
                let peer = UserId::new(inc.caller_id.as_str());
                let video = inc.kind() == CallKind::Video;
                log::info!(
                    "call {}: incoming from {}, relay {}",
                    inc.call_id,
                    inc.caller_id,
                    inc.server.rtp_addr
                );
                self.muted = false;
                self.camera_on = video;
                self.current = Some(Current {
                    call_id: Some(inc.call_id),
                    conv: conv.clone(),
                    peer: peer.clone(),
                    video,
                    connected: false,
                });
                if video {
                    self.start_ring_preview();
                }
                self.emit(ClientEvent::CallIncoming {
                    call_id: inc.call_id,
                    conv,
                    peer,
                    peer_name: inc.caller_name.clone(),
                    video,
                });
            }
            CallEvent::Busy(inc) => {
                log::info!("call {}: missed, another call runs", inc.call_id);
                self.emit(ClientEvent::CallEnded {
                    call_id: Some(inc.call_id),
                    conv: (self.conv_for)(&inc.caller_id),
                    peer: UserId::new(inc.caller_id.as_str()),
                    outgoing: false,
                    video: inc.kind() == CallKind::Video,
                    outcome: CallOutcome::Missed,
                    duration_s: 0,
                    ts: super::super::map::now(),
                });
            }
            CallEvent::Phase { call_id, phase } => {
                log::info!("call {call_id}: {phase:?}");
                if phase == Phase::Connected
                    && let Some(c) = &mut self.current
                {
                    c.connected = true;
                }
                let phase = match phase {
                    Phase::Calling => CallPhase::Dialing,
                    Phase::Ringing => CallPhase::Ringing,
                    Phase::Incoming => CallPhase::Incoming,
                    Phase::Answering => CallPhase::Connecting,
                    Phase::Connected => CallPhase::Connected,
                };
                self.emit(ClientEvent::CallPhase {
                    call_id,
                    phase,
                    at: super::super::map::now(),
                });
            }
            CallEvent::PeerMedia { call_id, change } => {
                log::info!("call {call_id}: peer {change:?}");
                match change {
                    PeerMedia::Mic { muted } => {
                        self.emit(ClientEvent::CallPeerMuted { call_id, muted });
                    }
                    PeerMedia::Camera { on } => {
                        self.emit(ClientEvent::CallPeerCamera { call_id, on });
                    }
                    PeerMedia::Screen { .. } => {}
                    PeerMedia::Hold { on } => {
                        self.emit(ClientEvent::CallUpdate(CallUpdate::PeerHold {
                            call_id,
                            on,
                        }));
                    }
                }
            }
            CallEvent::Ended {
                call_id,
                peer_id,
                caller,
                reason,
                duration_s,
            } => {
                log::info!("call {call_id}: ended ({reason:?}), {duration_s} s");
                // A declined or missed video call closes the preview it opened.
                self.stop_video();
                let current = self.current.take().filter(|c| c.call_id == Some(call_id));
                let connected = current.as_ref().is_some_and(|c| c.connected) || duration_s > 0;
                let (conv, peer, video) = match current {
                    Some(c) => (c.conv, c.peer, c.video),
                    None => (
                        (self.conv_for)(&peer_id),
                        UserId::new(peer_id.as_str()),
                        false,
                    ),
                };
                self.emit(ClientEvent::CallEnded {
                    call_id: Some(call_id),
                    conv: conv.clone(),
                    peer,
                    outgoing: caller,
                    video,
                    outcome: outcome(&reason, caller, connected),
                    duration_s,
                    ts: super::super::map::now(),
                });
                if reason == EndReason::MediaTimeout {
                    self.emit(ClientEvent::CallUpdate(CallUpdate::WeakNetwork {
                        conv,
                        video,
                    }));
                }
            }
            other => log::debug!("call: event not mapped: {other:?}"),
        }
    }
}
