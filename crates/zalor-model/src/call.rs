//! Group calls and screen sharing in the model (`docs/re/calls.md` §10, §9.8).
//!
//! A group call is a [`crate::Call`] whose `group` is set: its conversation is the group, its
//! "peer" the group itself, and its [`GroupCall::members`] the others with their microphone,
//! camera and speaking state. A group call that rang here and was not taken stays *ongoing*
//! ([`OngoingGroupCall`]) for a while, which the conversation shows as a banner with a join
//! button.

use crate::ids::{ConvId, UserId};

/// Where a member of a group call is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallMemberState {
    /// Invited, not rung yet.
    Calling,
    Ringing,
    InCall,
    Left,
    /// Asked to join and did not, or lost.
    Failed(CallMemberOutcome),
}

/// Why a member of a group call did not join, or dropped out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallMemberOutcome {
    Busy,
    Declined,
    NoAnswer,
    Unreachable,
    Unsupported,
    Blocked,
    LostConnection,
    NotJoined,
}

/// A group call we made that ended with nobody joining: why, per person.
#[derive(Clone, PartialEq, Eq)]
pub struct MemberOutcomes {
    pub conv: ConvId,
    /// Name (may be empty) and why.
    pub members: Vec<(String, CallMemberOutcome)>,
}

zalo_redact::redacted_debug!(
    struct MemberOutcomes { conv }
);

/// One member of a group call (never us).
#[derive(Clone, PartialEq, Eq)]
pub struct CallMember {
    /// The member's media UID; 0 while only the Zalo id is known.
    pub uid: u32,
    /// The Zalo id, when known.
    pub user: Option<UserId>,
    pub name: String,
    pub avatar_url: Option<String>,
    pub state: CallMemberState,
    pub muted: bool,
    pub camera_on: bool,
    pub speaking: bool,
}

zalo_redact::redacted_debug!(struct CallMember { uid, user, muted, camera_on, speaking });

/// The group part of a running call.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct GroupCall {
    /// The group's name.
    pub title: String,
    /// Who invited us (incoming calls).
    pub inviter: String,
    pub members: Vec<CallMember>,
    /// Members (media UIDs) muted on this computer only.
    pub silenced: Vec<u32>,
}

zalo_redact::redacted_debug!(
    struct GroupCall {}
);

impl GroupCall {
    /// The members in the call.
    pub fn in_call(&self) -> impl Iterator<Item = &CallMember> {
        self.members
            .iter()
            .filter(|m| m.state == CallMemberState::InCall)
    }

    /// The members who are in the call or being asked into it.
    pub fn present(&self) -> impl Iterator<Item = &CallMember> {
        self.tiles()
            .filter(|m| !matches!(m.state, CallMemberState::Failed(_)))
    }

    /// The members shown as tiles: everyone not gone, and those who did not make it.
    pub fn tiles(&self) -> impl Iterator<Item = &CallMember> {
        self.members
            .iter()
            .filter(|m| m.state != CallMemberState::Left)
    }
}

/// A group call we are not in that can still be joined.
#[derive(Clone, PartialEq, Eq)]
pub struct OngoingGroupCall {
    pub call_id: u32,
    pub conv: ConvId,
    pub title: String,
    pub video: bool,
    /// Members known to be in it.
    pub in_call: u32,
}

zalo_redact::redacted_debug!(struct OngoingGroupCall { call_id, conv, video, in_call });

/// What to share in a call.
#[derive(Clone, PartialEq, Eq, Hash)]
pub enum ScreenSource {
    /// A whole monitor (`xcap::Monitor::id`).
    Monitor { id: u32, name: String },
    /// One window (`xcap::Window::id`).
    Window { id: u32, title: String },
}

zalo_redact::redacted_debug!(
    enum ScreenSource {
        Monitor,
        Window,
    }
);

impl ScreenSource {
    pub fn label(&self) -> &str {
        match self {
            Self::Monitor { name, .. } => name,
            Self::Window { title, .. } => title,
        }
    }
}

/// How the sound and picture of a 1-1 call are doing, for those who ask for the numbers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CallFigures {
    /// Sound that did not arrive in the last second, of 100.
    pub lost_percent: u8,
    /// How long their sound is held to smooth out the network.
    pub delay_ms: u16,
    /// Our picture as sent: width, height, pictures a second, kb/s.
    pub video: Option<(u32, u32, u32, u32)>,
}

/// Call commands beyond the 1-1 ones of [`crate::Command`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallCommand {
    /// Call the group `conv`. `invitees` are its members as the model knows them (the client
    /// loads them when the list is empty).
    StartGroupCall {
        conv: ConvId,
        video: bool,
        invitees: Vec<UserId>,
    },
    /// Join an [`OngoingGroupCall`].
    JoinGroupCall {
        call_id: u32,
        video: bool,
    },
    /// Share `source` in place of the camera, or stop sharing (`None`).
    ShareScreen {
        source: Option<ScreenSource>,
    },
    /// Ring more members of the group into the running group call.
    InviteToGroupCall {
        invitees: Vec<UserId>,
    },
    /// Stop (or resume) playing one member of the group call here.
    SilenceMember {
        uid: u32,
        on: bool,
    },
    /// Hold or resume the running 1-1 call.
    Hold {
        on: bool,
    },
    /// Play the running call louder.
    BoostVolume,
    /// Show our camera's picture for the check in Settings > Calls, or stop. No call.
    TestCamera {
        on: bool,
    },
    /// Play nobody here.
    Deafen {
        on: bool,
    },
    /// Play one person (media UID; 0 in a 1-1 call) at this percent.
    Volume {
        uid: u32,
        percent: u16,
    },
    /// Push to talk: send our voice although muted, or stop.
    Talk {
        on: bool,
    },
    /// Send no picture of the shared screen for now.
    /// Play again after a speaker or headset went away.
    ResumeSound,
    PauseShare {
        on: bool,
    },
    /// How wide the group members' tiles are drawn, so that the pictures asked for fit them.
    TileWidths(Vec<(u32, u32)>),
    /// Store the call notes on this computer.
    SaveNotes(Vec<CallNote>),
}

/// The loudest one person can be made here, in percent.
pub const MAX_PEER_VOLUME: u16 = 200;
/// The longest note about a call, in characters.
pub const MAX_CALL_NOTE: usize = 2000;
/// How many call notes are kept.
pub const MAX_CALL_NOTES: usize = 300;

/// What was written down about one call. It stays on this computer.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CallNote {
    pub conv: ConvId,
    /// When the call began, Unix ms.
    pub started: i64,
    pub outgoing: bool,
    pub video: bool,
    pub text: String,
}

zalo_redact::redacted_debug!(struct CallNote { conv, started });

/// The most people in a group call, us included.
pub const MAX_GROUP_CALL_USERS: usize = 8;

/// Why a call cannot be made, or has no sound or picture: what Zalo PC shows in a dialog
/// (`STR_CALL_NO_MIC`, `STR_CALL_NO_SPEAKER`, `STR_CALL_NO_MIC_SPEAKER`, `STR_CALL_NO_CAMERA`,
/// `STR_CALL_CRASH`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallProblem {
    NoMicrophone,
    NoSpeaker,
    NoMicrophoneNorSpeaker,
    NoCamera,
    /// A device is there but cannot be opened (another program may hold it).
    DeviceFailed,
    /// The system does not let the app use the microphone (Android).
    MicrophoneDenied,
    /// The system does not let the app use the camera (Android).
    CameraDenied,
}

/// How the connection of a running 1-1 call is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CallLink {
    #[default]
    Good,
    /// The other side's connection is unstable.
    PeerUnstable,
    /// Ours is.
    OwnUnstable,
    /// Nothing arrives.
    Reconnecting,
}

/// A 1-1 call that did not get through, offered again in its conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Redial {
    pub conv: ConvId,
    pub video: bool,
    /// It dropped for lack of media (else: not answered, or busy).
    pub weak_network: bool,
}

/// Call events beyond the 1-1 ones of [`crate::ClientEvent`].
#[derive(Clone, PartialEq, Eq)]
pub enum CallUpdate {
    /// The network is too weak for our video: only the sound goes out (or both again).
    VideoHeld { call_id: u32, on: bool },
    /// The numbers behind the connection, about once a second.
    Figures { call_id: u32, figures: CallFigures },
    /// Nothing has come from anyone in a group call for long: the user decides.
    Silent { call_id: u32, on: bool },
    /// This system cannot tell when a headset is unplugged.
    OutputUnwatched { call_id: u32 },
    /// Our camera stopped and is off now.
    CameraLost { call_id: u32 },
    /// The speaker or headset in use went away: nothing plays until the user says so.
    OutputLost { call_id: u32 },
    /// The client started the group call the user asked for (or joined one).
    GroupStarted {
        call_id: u32,
        conv: ConvId,
        title: String,
        video: bool,
    },
    /// A group call rings us.
    GroupIncoming {
        call_id: u32,
        conv: ConvId,
        title: String,
        inviter: String,
        video: bool,
        members: Vec<CallMember>,
    },
    /// The member list of the running group call.
    Members {
        call_id: u32,
        members: Vec<CallMember>,
    },
    /// A member started or stopped talking.
    Speaking { call_id: u32, uid: u32, on: bool },
    /// A group call can be joined (shown as a banner in its conversation).
    Ongoing(OngoingGroupCall),
    /// It can no longer be joined.
    OngoingGone { call_id: u32 },
    /// The peer of the 1-1 call put it on hold, or resumed it.
    PeerHold { call_id: u32, on: bool },
    /// The connection of the 1-1 call got worse or recovered.
    Link { call_id: u32, link: CallLink },
    /// The 1-1 call with `conv` was dropped because the media stopped arriving.
    WeakNetwork { conv: ConvId, video: bool },
    /// The place is noisy: offer to turn the volume up.
    Noisy { call_id: u32 },
    /// Our screen share started or stopped (or could not start).
    Sharing { call_id: u32, on: bool },
    /// A device problem to tell the user about. `refused`: the call they just asked for was
    /// not made.
    Problem { problem: CallProblem, refused: bool },
    /// The microphone this call was refused is allowed now.
    MicrophoneAllowed,
    /// We seem to talk while muted.
    TalkingMuted { call_id: u32 },
    /// The stored call notes.
    NotesLoaded(Vec<CallNote>),
}

zalo_redact::redacted_debug!(
    enum CallUpdate {
        GroupStarted,
        GroupIncoming,
        Members,
        Speaking,
        VideoHeld,
        Figures,
        OutputLost,
        OutputUnwatched,
        Silent,
        CameraLost,
        OngoingGone,
        PeerHold,
        Noisy,
        Link,
        WeakNetwork,
        Sharing,
        Problem,
        MicrophoneAllowed,
        TalkingMuted,
        NotesLoaded,
    },
    nested { Ongoing }
);
