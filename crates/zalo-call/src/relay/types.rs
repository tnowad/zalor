//! What a relay session is configured with and reports.

use crate::call::{MediaEvent, PreparedRelay};
use crate::video::{Rung, VideoPacket};
use std::net::SocketAddr;
use std::time::Duration;

/// Timings of the real engine (captures 2026-09-29).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RelayConfig {
    /// After the first `InitZRTP` answer, wait this long for the others.
    pub init_wait: Duration,
    /// Resend `InitZRTP` when nothing answered for this long.
    pub init_retry: Duration,
    /// `InitZRTP` sends before giving up.
    pub init_tries: u32,
    /// Ping to the relay(s).
    pub ping_interval: Duration,
    /// `ReqForward` status (sub 10).
    pub status_interval: Duration,
    /// No peer audio for this long ends the call. The native engine waits 20 s; zalor waits
    /// longer, saying "reconnecting" meanwhile, so that a network that comes back keeps the call.
    pub media_timeout: Duration,
    /// The one `ReqForward` sub 8 after start.
    pub forward_delay: Duration,
    /// Before the answer, this many peer audio packets mean the `answer`
    /// control was lost (50 = one second of 20 ms frames).
    pub early_audio_stream: u32,
    /// Send RTCP feedback (transport-cc, reports, NACK). Key frame requests
    /// ([`RelaySession::request_key_frame`](crate::relay::RelaySession::request_key_frame)) go out either way.
    pub rtcp: bool,
    /// Transport-cc feedback period.
    pub twcc_interval: Duration,
    /// Sender / receiver report period.
    pub report_interval: Duration,
    /// At most one PLI per this.
    pub pli_min_gap: Duration,
    /// A video frame of more packets than this goes out this many packets per
    /// [`Self::video_pace`] (a 720p key frame is 30-70 packets: sent at once,
    /// a relay or a home router dropped the tail).
    pub video_burst: usize,
    pub video_pace: Duration,
    /// Sent video packets kept for the peer's NACKs.
    pub video_history: usize,
    /// Adapt the rung of our video to the path ([`crate::bwe::RateController`]; video calls
    /// only). Off: [`RelayEvent::VideoRung`] never comes and the start rung stays.
    pub bwe: bool,
    /// How often the rate controller closes a window and decides.
    pub bwe_interval: Duration,
}

impl Default for RelayConfig {
    fn default() -> Self {
        Self {
            init_wait: Duration::from_millis(600),
            init_retry: Duration::from_secs(1),
            init_tries: 3,
            ping_interval: Duration::from_secs(6),
            status_interval: Duration::from_secs(1),
            media_timeout: Duration::from_secs(90),
            forward_delay: Duration::from_millis(200),
            early_audio_stream: 50,
            rtcp: true,
            twcc_interval: Duration::from_millis(50),
            report_interval: Duration::from_secs(1),
            pli_min_gap: Duration::from_secs(1),
            video_burst: 8,
            video_pace: Duration::from_millis(1),
            video_history: 512,
            bwe: true,
            bwe_interval: Duration::from_secs(1),
        }
    }
}

/// A datagram to send.
#[derive(Clone, PartialEq, Eq)]
pub struct Transmit {
    pub to: SocketAddr,
    pub data: Vec<u8>,
}

zalo_redact::redacted_debug!(
    struct Transmit {}
);

/// A received audio frame.
#[derive(Clone, PartialEq, Eq)]
pub struct AudioPacket {
    /// Extended sequence number, `roc << 16 | seq`: the jitter buffer index.
    pub index: u32,
    pub ssrc: u32,
    /// Opus.
    pub payload: Vec<u8>,
}

zalo_redact::redacted_debug!(struct AudioPacket { index, ssrc });

/// Why the peer needs a key frame of our video.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyRequest {
    /// Our video has not sent a key frame yet; frames before one are useless
    /// to the peer, so they were dropped.
    Start,
    /// The peer sent a picture loss indication.
    Pli,
    /// The peer sent a full intra request.
    Fir,
}

/// What the session reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelayEvent {
    /// `InitZRTP` is over: the chosen relay, or `None` when none accepted.
    /// Give it to [`crate::call::CallEngine::on_relay_prepared`].
    Prepared(Option<PreparedRelay>),
    Audio(AudioPacket),
    /// A decrypted packet of the peer's video, for [`crate::video::FrameAssembler`].
    Video(VideoPacket),
    /// Encode the next frame of our video as a key frame.
    KeyFrameRequest(KeyRequest),
    /// For [`crate::call::CallEngine::on_media_event`].
    Media(MediaEvent),
    /// The rate controller moved our video to this rung of the ladder: encode at its size,
    /// frame rate and bitrate from now on.
    VideoRung(Rung),
    /// Stop (or resume) sending video: the link carries only the sound.
    VideoHeld(bool),
}

/// Packet counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RelayStats {
    /// Audio packets sent.
    pub tx: u64,
    /// Audio packets received.
    pub rx: u64,
    /// Audio that failed SRTP authentication.
    pub rx_bad: u64,
    pub video_tx: u64,
    pub video_rx: u64,
    /// Video that failed SRTP authentication.
    pub video_rx_bad: u64,
    /// PT 100 packets of the peer's video (ignored).
    pub video_rx_fec: u64,
    /// The peer's PLI / FIR for our video.
    pub key_requests: u64,
    /// Our video packets sent again for the peer's NACKs.
    pub retransmits: u64,
    /// Of the bad audio / video packets: not RTP, or too short for a tag.
    pub rx_not_rtp: u64,
    /// Of the bad audio / video packets: SSRC other than the peer's media UID.
    pub rx_foreign_ssrc: u64,
    /// Audio / video packets seen before (dropped, not counted as bad).
    pub rx_dup: u64,
    /// Good packets that needed another key candidate or a fallback ROC.
    pub rx_rescued: u64,
    /// Datagrams from our relays of a `MsgType` (or control) we do not use.
    pub rx_other: u64,
    /// Datagrams from addresses that are not our relays (dropped).
    pub rx_foreign_addr: u64,
}

/// Where an SRTP key candidate comes from (the source, never the bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeySource {
    /// [`MediaParams::sess_id`](crate::call::MediaParams::sess_id): the 401 `sessId` (caller) or the `request`
    /// control's `session` (callee).
    Session,
    /// [`MediaParams::alt_sess_ids`](crate::call::MediaParams::alt_sess_ids)`[i]` (callee: `request.params.sessId`).
    AltSession(usize),
    /// `zrtc_config.srtpKey`.
    SrtpKey,
}

impl core::fmt::Display for KeySource {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Session => f.write_str("the session id"),
            Self::AltSession(i) => write!(f, "alternate session id #{i}"),
            Self::SrtpKey => f.write_str("zrtc_config.srtpKey"),
        }
    }
}
