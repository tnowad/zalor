//! Group calls in the call task (`docs/re/calls.md` §10): the `GroupCallEngine` and, while a
//! group call runs, a [`GroupSession`] on the call socket, one jitter buffer and decoder per
//! member (mixed to the speaker) and one decode thread per member's camera.
//!
//! The 1-1 engine and the group engine share the task, the socket slot, the audio clock and the
//! camera; at most one of them has a call.

mod media;
mod share;
mod view;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use zalo_call::group::{GroupCommand, GroupControl, GroupInfo, GroupSignal};
use zalo_call::group_call::{
    GroupCard, GroupEndReason, GroupEvent, GroupMediaCommand, GroupMediaParams, GroupOutput,
    GroupPhase, Invitee, Member, MemberOutcome, MemberState,
};
use zalo_call::group_media::{GroupMediaConfig, GroupMediaEvent, GroupSession, pcm_level};
use zalo_call::group_share::{ShareEvent, ShareSession};
use zalo_call::signal::{CallKind, OutgoingSignal, SignalCommand};
use zalo_call_media::jitter::JitterConfig;
use zalo_call_media::video::EncodedFrame;
use zalo_call_media::video::pipeline::SenderConfig;
use zalo_call_media::{AudioReceiver, FRAME_SAMPLES, Frame};
use zalor_model::{
    CallMember, CallMemberOutcome, CallMemberState, CallOutcome, CallPhase, CallUpdate,
    ClientEvent, ConvId, OngoingGroupCall, ScreenSource, UserId, VideoSource,
};

use super::{AudioIo, CallDriver, bind_udp, random_u32, start_audio, wall_ms};
use crate::real::composer::GROUP_TYPE_COMMUNITY;
use crate::video::{Downlink, Uplink, screen_config};
use zalo_call_media::loudness::boost;

/// A signal of either family, for the one signal worker.
#[derive(Debug, Clone)]
pub enum Sig {
    One(OutgoingSignal),
    Group(GroupSignal),
}

/// The command a signal answer belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SigCmd {
    One(SignalCommand),
    Group(GroupCommand),
}

impl Sig {
    pub fn command(&self) -> SigCmd {
        match self {
            Self::One(s) => SigCmd::One(s.command()),
            Self::Group(s) => SigCmd::Group(s.command()),
        }
    }

    pub fn call_id(&self) -> u32 {
        match self {
            Self::One(s) => s.call_id(),
            Self::Group(s) => s.call_id(),
        }
    }

    pub fn params(&self, imei: &str) -> String {
        match self {
            Self::One(s) => s.http_params(imei),
            Self::Group(s) => s.http_params(),
        }
    }
}

impl SigCmd {
    pub fn api_id(self) -> u32 {
        match self {
            Self::One(c) => c.api_id(),
            Self::Group(c) => c.api_id(),
        }
    }

    pub fn path(self) -> &'static str {
        match self {
            Self::One(c) => c.path(),
            Self::Group(c) => c.path(),
        }
    }

    pub fn code(self) -> u16 {
        match self {
            Self::One(c) => c.code(),
            Self::Group(c) => c.code(),
        }
    }
}

/// What the backend hands the call task for group calls.
#[derive(Debug)]
pub enum GroupInput {
    /// Call the group `conv`: ring `invitees`.
    Dial {
        conv: ConvId,
        info: GroupInfo,
        invitees: Vec<Invitee>,
        video: bool,
    },
    /// Join a group call that rang here earlier, or one known from its chat card.
    Join { call_id: u32, video: bool },
    /// Stop (or resume) playing one member.
    Silence { uid: u32, on: bool },
    /// A group's chat says a call is going on.
    Card(GroupCard),
    /// A group's chat says a call is over.
    CardEnded { call_id: u32 },
    /// Ring more members into the running call.
    Invite { invitees: Vec<UserId> },
}

/// The audio of a group call: our microphone out, every member's stream in, mixed.
pub(super) struct GroupAudio {
    pub(super) audio: super::Audio,
    /// One jitter buffer and decoder per member (by SSRC = UID).
    members: HashMap<u32, AudioReceiver>,
    jitter: JitterConfig,
    /// Members not played here.
    silenced: Vec<u32>,
}

impl GroupAudio {
    /// Mixes one 20 ms frame of every member, each as loud as chosen.
    fn mix(&mut self, desk: &super::desk::Desk) -> Frame {
        let mut acc = [0i32; FRAME_SAMPLES];
        for (uid, r) in &mut self.members {
            let mut f = r.pull();
            if self.silenced.contains(uid) {
                continue;
            }
            desk.apply(*uid, &mut f);
            for (a, s) in acc.iter_mut().zip(f.iter()) {
                *a += i32::from(*s);
            }
        }
        let mut out = [0i16; FRAME_SAMPLES];
        for (o, a) in out.iter_mut().zip(acc) {
            *o = a.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        }
        out
    }
}

/// How our screen share goes out in a group call (`docs/re/calls.md` §10.5 "Screen").
#[allow(clippy::large_enum_variant)] // one value per call
pub(super) enum GroupShare {
    Off,
    /// 12044 is sent, its answer is pending. The screen is already previewed; its frames wait.
    Requesting,
    /// 12044 named a share UID: the screen goes out on a peer of its own.
    Peer(ShareSession),
    /// Fallback (12044 failed, no `shareScreenId`, or the SFU refused the share peer): the
    /// screen replaces our camera on our own stream, as 1-1 calls do.
    OnCamera,
}

/// The running group call's media and display data.
#[expect(clippy::struct_excessive_bools, reason = "independent states")]
pub(super) struct GroupState {
    pub(super) call_id: u32,
    pub(super) conv: ConvId,
    pub(super) video: bool,
    pub(super) connected: bool,
    pub(super) session: Option<GroupSession>,
    pub(super) audio: Option<GroupAudio>,
    /// One decode thread per member's camera.
    downlinks: HashMap<u32, Downlink>,
    /// Zalo ids we invited, by member UID once known.
    users: HashMap<u32, UserId>,
    max_share_kbps: Option<u32>,
    pub(super) share: GroupShare,
    /// The socket of the share peer.
    pub(super) share_socket: Option<tokio::net::UdpSocket>,
    /// When the loss was last looked at.
    sampled_at: Option<Instant>,
    /// Nothing is coming in: said to the user until something does.
    silent: bool,
    /// Nothing for so long that the user is asked about it.
    asked: bool,
    /// The members on screen, the speaker first; `None` until the screen said so.
    view: Option<Vec<(u32, u32)>>,
    weak: zalo_call::group_media::WeakLink,
    /// Sound frames played and lost per member at the last look.
    counted: HashMap<u32, (u64, u64)>,
}

impl GroupState {
    fn new(call_id: u32, conv: ConvId, video: bool) -> Self {
        Self {
            call_id,
            conv,
            video,
            connected: false,
            session: None,
            audio: None,
            downlinks: HashMap::new(),
            users: HashMap::new(),
            max_share_kbps: None,
            share: GroupShare::Off,
            share_socket: None,
            sampled_at: None,
            silent: false,
            asked: false,
            view: None,
            weak: zalo_call::group_media::WeakLink::default(),
            counted: HashMap::new(),
        }
    }

    pub(super) fn share_kbps(&self) -> Option<u32> {
        self.max_share_kbps
    }
}

/// The model's member for the engine's.
fn to_model(m: &Member, users: &HashMap<u32, UserId>) -> CallMember {
    let uid = m.uid.unwrap_or(0);
    CallMember {
        uid,
        user: m
            .zalo_id
            .as_ref()
            .map(|z| UserId::new(z.as_str()))
            .or_else(|| users.get(&uid).cloned()),
        name: m.name.clone(),
        avatar_url: (!m.avatar.is_empty()).then(|| m.avatar.clone()),
        state: match m.state {
            MemberState::Calling => CallMemberState::Calling,
            MemberState::Ringing => CallMemberState::Ringing,
            MemberState::InCall => CallMemberState::InCall,
            MemberState::Left => CallMemberState::Left,
            MemberState::Failed(why) => CallMemberState::Failed(member_outcome(why)),
        },
        muted: m.muted,
        camera_on: m.camera_on,
        speaking: false,
    }
}

/// The group conversation of a `groupId`.
pub(super) fn group_conv(group_id: &str) -> ConvId {
    super::super::map::conv_id(zalo_realtime::ThreadKind::Group, group_id)
}

fn outcome(reason: &GroupEndReason, outgoing: bool, connected: bool) -> CallOutcome {
    if connected {
        return match reason {
            GroupEndReason::MediaFailed(why) => CallOutcome::Failed(why.clone()),
            _ => CallOutcome::Completed,
        };
    }
    match reason {
        GroupEndReason::Local if outgoing => CallOutcome::Cancelled,
        GroupEndReason::Local | GroupEndReason::Declined => CallOutcome::Declined,
        GroupEndReason::NoAnswer => CallOutcome::NoAnswer,
        GroupEndReason::Missed | GroupEndReason::HandledElsewhere => CallOutcome::Missed,
        GroupEndReason::RequestFailed { status, msg } => CallOutcome::Failed(format!(
            "the server refused the group call ({status} {msg})"
        )),
        GroupEndReason::NoServer => {
            CallOutcome::Failed(zalor_ui::i18n::t("err.no_call_server").to_owned())
        }
        GroupEndReason::Removed { kicked: true } => {
            CallOutcome::Failed(zalor_ui::i18n::t("err.call_removed").to_owned())
        }
        GroupEndReason::Removed { kicked: false } | GroupEndReason::Alone => CallOutcome::Completed,
        GroupEndReason::PingFailed => {
            CallOutcome::Failed(zalor_ui::i18n::t("err.call_lost").to_owned())
        }
        GroupEndReason::MediaFailed(why) => CallOutcome::Failed(why.clone()),
    }
}

impl<A: AudioIo> CallDriver<A> {
    /// Stops (or resumes) playing one member here; the others still hear them.
    fn silence_member(&mut self, uid: u32, on: bool) {
        let Some(audio) = self.group_state.as_mut().and_then(|g| g.audio.as_mut()) else {
            return;
        };
        audio.silenced.retain(|u| *u != uid);
        if on {
            audio.silenced.push(uid);
        }
    }

    #[allow(clippy::too_many_lines)] // one arm per case
    pub(super) fn group_input(&mut self, input: GroupInput, now: Instant) {
        match input {
            GroupInput::Card(card) => return self.group.offer_card(card, now),
            GroupInput::CardEnded { call_id } => return self.group.end_card(call_id),
            GroupInput::Silence { uid, on } => return self.silence_member(uid, on),
            _ => {}
        }
        if let GroupInput::Invite { invitees } = input {
            let invitees = invitees
                .iter()
                .map(|u| Invitee {
                    zalo_id: u.as_str().to_owned(),
                    name: String::new(),
                    avatar: String::new(),
                })
                .collect();
            if let Err(e) = self.group.invite(invitees, Instant::now()) {
                log::info!("call: cannot add members: {e}");
            }
            return;
        }
        if self.engine.call_id().is_some() || self.group.is_active() {
            log::info!("call: group call asked for while in a call; ignored");
            return;
        }
        if self.refuse_for_missing_device() {
            return;
        }
        match input {
            GroupInput::Invite { .. }
            | GroupInput::Silence { .. }
            | GroupInput::Card(_)
            | GroupInput::CardEnded { .. } => {}
            GroupInput::Dial {
                conv,
                info,
                invitees,
                video,
            } => {
                let call_id = zalo_call::call::call_id_from_random(random_u32());
                let kind = if video {
                    CallKind::Video
                } else {
                    CallKind::Voice
                };
                log::info!(
                    "call {call_id}: group call to {} member(s) ({})",
                    invitees.len(),
                    if video { "video" } else { "voice" }
                );
                let title = info.name.clone();
                let state = GroupState::new(call_id, conv.clone(), video);
                self.muted = false;
                self.camera_on = video;
                self.group_state = Some(state);
                if let Err(e) = self.group.dial(info, invitees, kind, call_id, now) {
                    log::warn!("call: cannot start the group call: {e}");
                    self.group_state = None;
                    return;
                }
                self.emit(ClientEvent::CallUpdate(CallUpdate::GroupStarted {
                    call_id,
                    conv,
                    title,
                    video,
                }));
                if video {
                    self.start_preview();
                }
            }
            GroupInput::Join { call_id, video } => {
                let Some(inv) = self
                    .group
                    .ongoing()
                    .into_iter()
                    .find(|i| i.call_id == call_id)
                    .cloned()
                else {
                    log::info!("call {call_id}: no such group call to join");
                    return;
                };
                let kind_video = inv.kind == CallKind::Video;
                let conv = group_conv(&inv.group_id);
                self.group_state = Some(GroupState::new(call_id, conv.clone(), kind_video));
                self.muted = false;
                self.camera_on = kind_video && video;
                if let Err(e) = self.group.join(call_id, self.camera_on, now) {
                    log::info!("call {call_id}: cannot join: {e}");
                    self.group_state = None;
                    return;
                }
                log::info!("call {call_id}: joining the group call");
                self.emit(ClientEvent::CallUpdate(CallUpdate::GroupStarted {
                    call_id,
                    conv,
                    title: inv.group_name.clone(),
                    video: kind_video,
                }));
                if self.camera_on {
                    self.start_preview();
                }
            }
        }
    }

    /// A `group_*` control.
    pub(super) fn group_control(&mut self, act: &str, data: &Value, now: Instant) {
        match GroupControl::parse(act, data) {
            Ok(control) => {
                log::info!(
                    "call: voip control {act} (group call {})",
                    control
                        .call_id()
                        .map_or_else(|| "?".to_owned(), |c| c.to_string())
                );
                let busy = self.engine.call_id().is_some();
                if let GroupControl::Request(inv) = &control
                    && !busy
                    && !self.group.is_active()
                    && inv.is_answerable()
                {
                    let conv = group_conv(&inv.group_id);
                    self.group_state = Some(GroupState::new(
                        inv.call_id,
                        conv,
                        inv.kind == CallKind::Video,
                    ));
                }
                self.group.on_control(control, busy, now);
            }
            Err(e) => log::warn!(
                "call: cannot parse group control {act}: {}",
                zalo_redact::scrub(&e.to_string())
            ),
        }
    }

    /// Runs the group engine's and session's outputs. Returns whether anything happened.
    pub(super) fn pump_group(&mut self, now: Instant) -> bool {
        let mut busy = false;
        while let Some(out) = self.group.poll_output() {
            busy = true;
            match out {
                GroupOutput::Signal(s) => {
                    if let Some(tx) = &self.signals {
                        let _ = tx.send(Sig::Group(s));
                    }
                }
                GroupOutput::Media(m) => self.group_media_command(m, now),
                GroupOutput::Event(e) => self.group_event(e),
            }
        }
        let mut events = Vec::new();
        if let Some(s) = self.group_state.as_mut().and_then(|g| g.session.as_mut()) {
            while let Some(t) = s.poll_transmit() {
                let Some(socket) = &self.socket else { break };
                self.route.sends_to(t.to);
                if let Err(e) = socket.try_send_to(&t.data, t.to) {
                    log::debug!("call: UDP send to {} failed: {e}", t.to);
                }
            }
            events.extend(std::iter::from_fn(|| s.poll_event()));
        }
        for e in events {
            busy = true;
            self.group_media_event(e, now);
        }
        busy |= self.pump_share(now);
        busy
    }

    /// The share peer's datagrams out and its events in.
    fn pump_share(&mut self, now: Instant) -> bool {
        let mut events = Vec::new();
        if let Some(g) = &mut self.group_state
            && let GroupShare::Peer(s) = &mut g.share
        {
            while let Some(t) = s.poll_transmit() {
                let Some(socket) = &g.share_socket else { break };
                if let Err(e) = socket.try_send_to(&t.data, t.to) {
                    log::debug!("call: share UDP send to {} failed: {e}", t.to);
                }
            }
            events.extend(std::iter::from_fn(|| s.poll_event()));
        }
        let busy = !events.is_empty();
        for e in events {
            match e {
                ShareEvent::Prepared(true) => {
                    log::info!("call: the SFU took the screen share peer");
                    if let Some(GroupShare::Peer(s)) =
                        self.group_state.as_mut().map(|g| &mut g.share)
                    {
                        s.start(now);
                    }
                    self.screen_key();
                }
                ShareEvent::Prepared(false) => {
                    log::warn!("call: the SFU did not take the screen share peer");
                    self.group_share_fallback();
                }
                ShareEvent::KeyFrameRequest => self.screen_key(),
            }
        }
        busy
    }

    #[allow(clippy::too_many_lines)] // one arm per event
    fn group_event(&mut self, event: GroupEvent) {
        match event {
            GroupEvent::Incoming(inv) => {
                let conv = group_conv(&inv.group_id);
                let inviter = inv
                    .members
                    .iter()
                    .find(|m| m.uid == inv.host_call)
                    .map(|m| m.name.clone())
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| inv.inviter_name.clone());
                let video = inv.kind == CallKind::Video;
                log::info!(
                    "call {}: incoming group call ({}), {} member(s)",
                    inv.call_id,
                    if video { "video" } else { "voice" },
                    inv.members.len()
                );
                self.muted = false;
                self.camera_on = video;
                self.emit(ClientEvent::CallUpdate(CallUpdate::GroupIncoming {
                    call_id: inv.call_id,
                    conv,
                    title: inv.group_name.clone(),
                    inviter,
                    video,
                    members: Vec::new(),
                }));
                if video {
                    self.start_ring_preview();
                }
            }
            GroupEvent::Phase { call_id, phase } => {
                log::info!("call {call_id}: group {phase:?}");
                if let Some(g) = &mut self.group_state {
                    g.call_id = call_id;
                }
                let phase = match phase {
                    GroupPhase::Calling => CallPhase::Dialing,
                    GroupPhase::Ringing => CallPhase::Ringing,
                    GroupPhase::Incoming => CallPhase::Incoming,
                    GroupPhase::Connecting => CallPhase::Connecting,
                    GroupPhase::Connected => CallPhase::Connected,
                };
                self.emit(ClientEvent::CallPhase {
                    call_id,
                    phase,
                    at: super::super::map::now(),
                });
            }
            GroupEvent::Members { call_id, members } => {
                let users = self
                    .group_state
                    .as_ref()
                    .map(|g| g.users.clone())
                    .unwrap_or_default();
                let members = members.iter().map(|m| to_model(m, &users)).collect();
                self.emit(ClientEvent::CallUpdate(CallUpdate::Members {
                    call_id,
                    members,
                }));
            }
            GroupEvent::Ongoing(inv) => {
                let in_call = inv.members.iter().filter(|m| m.in_call).count();
                self.emit(ClientEvent::CallUpdate(CallUpdate::Ongoing(
                    OngoingGroupCall {
                        call_id: inv.call_id,
                        conv: group_conv(&inv.group_id),
                        title: inv.group_name.clone(),
                        video: inv.kind == CallKind::Video,
                        in_call: u32::try_from(in_call).unwrap_or(u32::MAX),
                    },
                )));
            }
            GroupEvent::OngoingGone { call_id } => {
                self.emit(ClientEvent::CallUpdate(CallUpdate::OngoingGone { call_id }));
            }
            GroupEvent::Ended {
                call_id,
                outgoing,
                kind,
                reason,
                duration_s,
            } => {
                log::info!("call {call_id}: group call ended ({reason:?}), {duration_s} s");
                let state = self.group_state.take();
                self.group_stop_all();
                let connected = state.as_ref().is_some_and(|g| g.connected) || duration_s > 0;
                let conv = state.map_or_else(|| ConvId::new(""), |g| g.conv);
                self.sharing = None;
                let lost_conv = conv.clone();
                self.emit(ClientEvent::CallEnded {
                    call_id: Some(call_id),
                    conv,
                    peer: UserId::new(""),
                    outgoing,
                    video: kind == CallKind::Video,
                    outcome: outcome(&reason, outgoing, connected),
                    duration_s,
                    ts: super::super::map::now(),
                });
                // Lost, not left: offer to call again.
                if reason == GroupEndReason::PingFailed {
                    self.emit(ClientEvent::CallUpdate(CallUpdate::WeakNetwork {
                        conv: lost_conv,
                        video: kind == CallKind::Video,
                    }));
                }
            }
            GroupEvent::ShareFailed { call_id } => {
                log::warn!(
                    "call {call_id}: 12044 named no share peer; sharing on the camera stream"
                );
                self.group_share_fallback();
            }
            other => log::debug!("call: group event not mapped: {other:?}"),
        }
    }

    /// Everything of a finished group call off: audio, video, preview.
    fn group_stop_all(&mut self) {
        self.ticker = None;
        self.socket = None;
        self.stop_video();
        self.feed.clear_all();
    }

    /// One 20 ms step of a group call: our frame out, every member's mixed to the speaker.
    pub(super) fn group_audio_tick(&mut self, now: Instant) {
        self.expire_talk(now);
        self.follow_network(now);
        let Some(g) = &mut self.group_state else {
            return;
        };
        if let Some(a) = g.audio.as_mut() {
            let news = a
                .audio
                .follow_devices(now, &mut self.audio_io, &self.audio_errors_tx);
            let moving = a.audio.devices.moving;
            self.device_news(&news, moving);
        }
        let Some(g) = self.group_state.as_mut() else {
            return;
        };
        let (Some(a), Some(s)) = (g.audio.as_mut(), g.session.as_mut()) else {
            return;
        };
        let mut noisy = false;
        let muted = self.muted && !self.desk.talking;
        let mut talked_muted = false;
        for _ in 0..3 {
            let Some(mut frame) = a.audio.mic.pop_frame() else {
                break;
            };
            noisy |= a.audio.noise.push(&frame);
            a.audio.apm.capture(&mut frame);
            talked_muted |= muted && self.desk.heard_while_muted(&frame);
            let level = if a.audio.sender.is_muted() {
                127
            } else {
                pcm_level(&frame)
            };
            match a.audio.sender.encode(&frame) {
                Ok(opus) => s.send_audio(&opus, level, now),
                Err(e) => {
                    a.audio.encode_errors += 1;
                    if a.audio.encode_errors == 1 {
                        log::warn!("call: Opus encode failed: {e}");
                    }
                }
            }
        }
        if a.audio.speaker.len() < 5 * FRAME_SAMPLES {
            let mut mixed = a.mix(&self.desk);
            if a.audio.boosted {
                boost(&mut mixed);
            }
            a.audio.apm.render(&mixed);
            a.audio.speaker.push(&mixed);
        }
        self.group_second(now);
        let Some(a) = self.group_state.as_mut().and_then(|g| g.audio.as_mut()) else {
            return;
        };
        if noisy && !a.audio.boosted {
            self.offer_volume();
        }
        if talked_muted {
            self.say_muted();
        }
    }

    /// Once a second: the loss of every member's stream (usually our own link) sets how we
    /// encode, and a call that has gone silent is said to be.
    fn group_second(&mut self, now: Instant) {
        let Some(g) = self.group_state.as_mut() else {
            return;
        };
        if g.session.is_none()
            || g.sampled_at
                .is_some_and(|t| now < t + Duration::from_secs(1))
        {
            return;
        }
        let Some(a) = g.audio.as_mut() else {
            return;
        };
        g.sampled_at = Some(now);
        let quiet = self.group.silent_for(now);
        // Everybody muted may well send nothing: that is not a broken connection.
        let silent = !self.group.all_muted() && quiet.is_some_and(|d| d >= Duration::from_secs(4));
        let ask = quiet.is_some_and(|d| d >= Duration::from_secs(90));
        if ask != g.asked {
            g.asked = ask;
            let _ = self
                .events
                .send(ClientEvent::CallUpdate(CallUpdate::Silent {
                    call_id: g.call_id,
                    on: ask,
                }));
        }
        if silent != g.silent {
            g.silent = silent;
            let link = if silent {
                zalor_model::CallLink::Reconnecting
            } else {
                zalor_model::CallLink::Good
            };
            let _ = self.events.send(ClientEvent::CallUpdate(CallUpdate::Link {
                call_id: g.call_id,
                link,
            }));
        }
        let (played, lost) = a.members.values().fold((0, 0), |sum, r| {
            let s = r.stats();
            (sum.0 + s.played, sum.1 + s.fec + s.concealed)
        });
        if let Some(loss) = a.audio.follow.missing(played, lost) {
            a.audio.follow.apply(loss, &mut a.audio.sender);
        }
        self.group_judge(now);
    }

    /// A member's picture needs a key frame.
    pub(super) fn group_member_key(&mut self, uid: u32, now: Instant) {
        if let Some(s) = self.group_state.as_mut().and_then(|g| g.session.as_mut())
            && s.request_key_frame(uid, now)
        {
            log::info!("call video: PLI sent to member {uid}");
        }
    }

    /// The group session's next timer.
    pub(super) fn group_deadline(&self) -> Option<Instant> {
        let s = self
            .group_state
            .as_ref()
            .and_then(|g| g.session.as_ref())
            .and_then(GroupSession::poll_timeout);
        let share = match self.group_state.as_ref().map(|g| &g.share) {
            Some(GroupShare::Peer(p)) => p.poll_timeout(),
            _ => None,
        };
        [self.group.poll_timeout(), s, share]
            .into_iter()
            .flatten()
            .min()
    }

    pub(super) fn group_timeout(&mut self, now: Instant) {
        self.group.handle_timeout(now);
        if let Some(s) = self.group_state.as_mut().and_then(|g| g.session.as_mut()) {
            s.handle_timeout(now);
        }
        if let Some(GroupShare::Peer(p)) = self.group_state.as_mut().map(|g| &mut g.share) {
            p.handle_timeout(now);
        }
    }

    /// A datagram for the group session. Returns whether there is one.
    pub(super) fn group_datagram(
        &mut self,
        from: std::net::SocketAddr,
        buf: &[u8],
        now: Instant,
    ) -> bool {
        match self.group_state.as_mut().and_then(|g| g.session.as_mut()) {
            Some(s) => {
                s.handle_datagram(from, buf, now);
                true
            }
            None => false,
        }
    }

    pub(super) fn group_stats(&mut self) {
        if let Some(s) = self.group_state.as_ref().and_then(|g| g.session.as_ref()) {
            let st = s.stats();
            self.group.set_media_stats(st.rx, st.tx + st.video_tx);
        }
    }
}

/// The channel of the members' key frame requests.
pub(super) fn key_channel() -> (UnboundedSender<u32>, UnboundedReceiver<u32>) {
    mpsc::unbounded_channel()
}

/// Whom to ring for a group call of `me`: `picked`, or every member when nobody was picked. A
/// community that hides its member list (or does not say) lets a member ring its owner and
/// deputies only. `None` when that leaves nobody because of the rule.
fn to_ring(
    info: &zalo_client::api::GroupInfo,
    me: &str,
    picked: Vec<String>,
) -> Option<Vec<String>> {
    let admins: Vec<&str> = std::iter::once(&info.creator_id)
        .chain(&info.admin_ids)
        .map(zalo_client::api::NumStr::as_str)
        .filter(|a| !a.is_empty())
        .collect();
    let hidden = info.kind == GROUP_TYPE_COMMUNITY
        && info
            .setting
            .as_ref()
            .is_none_or(|s| s.lock_view_member != 0)
        && !admins.contains(&me);
    let mut ids = picked;
    if hidden {
        if ids.is_empty() {
            ids = admins.iter().map(|a| (*a).to_owned()).collect();
        }
        ids.retain(|u| admins.contains(&u.as_str()));
    } else if ids.is_empty() {
        ids = info
            .mem_ver_list
            .iter()
            .filter_map(|e| e.split('_').next())
            .filter(|u| !u.is_empty())
            .map(str::to_owned)
            .collect();
    }
    ids.retain(|u| u != me);
    ids.dedup();
    (!hidden || !ids.is_empty()).then_some(ids)
}

/// [`zalor_model::CallCommand::StartGroupCall`]: the group's name and picture (and its members
/// when the model knew none) from `getmg-v2`, then the dial for the call task.
pub async fn prepare_group_dial<T: zalo_client::Transport + 'static>(
    live: std::sync::Arc<super::super::Live<T>>,
    conv: ConvId,
    group: String,
    video: bool,
    invitees: Vec<UserId>,
    calls: UnboundedSender<super::CallInput>,
) {
    let info = live
        .api
        .call_api(&zalo_client::api::GetGroupInfo::all([&group]), &live.codec)
        .await
        .ok()
        .and_then(|r| r.grid_info_map.get(&group).cloned());
    let picked = invitees.iter().map(|u| u.as_str().to_owned()).collect();
    let Some((info, ids)) = info.and_then(|i| {
        let ids = to_ring(&i, &live.uid, picked)?;
        Some((i, ids))
    }) else {
        // Without the group's settings nobody is rung: it may hide its member list.
        live.emit(ClientEvent::CallEnded {
            call_id: None,
            conv,
            peer: UserId::new(""),
            outgoing: true,
            video,
            outcome: zalor_model::CallOutcome::Failed(
                zalor_ui::i18n::t("err.group_call_info").to_owned(),
            ),
            duration_s: 0,
            ts: super::super::map::now(),
        });
        return;
    };
    let avatar = if info.full_avt.is_empty() {
        info.avt
    } else {
        info.full_avt
    };
    let name = info.name;
    let invitees = ids
        .into_iter()
        .map(|id| Invitee {
            name: String::new(),
            zalo_id: id,
            avatar: String::new(),
        })
        .collect();
    let input = GroupInput::Dial {
        conv,
        info: GroupInfo {
            group_id: group,
            name,
            avatar,
            max_users: zalo_call::group::DEFAULT_MAX_USERS,
        },
        invitees,
        video,
    };
    let _ = calls.send(super::CallInput::Group(input));
}

fn member_outcome(why: MemberOutcome) -> CallMemberOutcome {
    match why {
        MemberOutcome::Busy => CallMemberOutcome::Busy,
        MemberOutcome::Declined => CallMemberOutcome::Declined,
        MemberOutcome::NoAnswer => CallMemberOutcome::NoAnswer,
        MemberOutcome::Unreachable => CallMemberOutcome::Unreachable,
        MemberOutcome::Unsupported => CallMemberOutcome::Unsupported,
        MemberOutcome::Blocked => CallMemberOutcome::Blocked,
        MemberOutcome::LostConnection => CallMemberOutcome::LostConnection,
        MemberOutcome::NotJoined => CallMemberOutcome::NotJoined,
    }
}

#[cfg(test)]
mod dial_tests {
    use super::*;

    #[test]
    fn a_hidden_member_list_is_never_rung_as_a_whole() {
        let info = |kind: i64, setting: serde_json::Value| -> zalo_client::api::GroupInfo {
            serde_json::from_value(serde_json::json!({
                "type": kind, "creatorId": "1", "adminIds": ["2"], "setting": setting,
                "memVerList": ["1_0", "2_0", "3_0", "4_0"],
            }))
            .expect("group info")
        };
        let ids = |u: &[&str]| u.iter().map(|u| (*u).to_owned()).collect::<Vec<_>>();
        let hidden = info(2, serde_json::json!({"lockViewMember": 1}));
        assert_eq!(to_ring(&hidden, "3", Vec::new()), Some(ids(&["1", "2"])));
        // The whole roster handed over by a caller that did not know.
        let all = ids(&["1", "2", "4"]);
        assert_eq!(to_ring(&hidden, "3", all), Some(ids(&["1", "2"])));
        assert_eq!(to_ring(&hidden, "3", ids(&["4"])), None);
        // No settings in the answer: not known to be open.
        let unsaid = info(2, serde_json::Value::Null);
        assert_eq!(to_ring(&unsaid, "3", Vec::new()), Some(ids(&["1", "2"])));
        // The owner sees the list, and so does a member of an open community or a group.
        let everyone = Some(ids(&["2", "3", "4"]));
        assert_eq!(to_ring(&hidden, "1", Vec::new()), everyone);
        for open in [
            info(2, serde_json::json!({"lockViewMember": 0})),
            info(1, serde_json::Value::Null),
        ] {
            assert_eq!(to_ring(&open, "3", Vec::new()), Some(ids(&["1", "2", "4"])));
        }
    }
}
