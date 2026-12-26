//! `RealBackend`: the [`Backend`] on zalo-client (HTTP) and zalo-realtime (websocket).
//!
//! Lifecycle:
//! - start-up: a stored session signs in right away (`me-v2` for the account, then the
//!   realtime connection); without one the QR login runs, and its session is saved before the
//!   account is signed in.
//! - signed in: commands turn into the verified calls of `docs/re/web-api-catalog.md`, realtime
//!   events into model events. The mapping is listed in [`map`] and in the table below.
//! - `Logout` forgets the session and the account's files on this computer
//!   ([`files::sign_out`]), also after the session expired; the server session is not revoked.
//!
//! | Command | Zalo call |
//! |---|---|
//! | `StartQrLogin` | `getServerInfo` → `reqqr` → scan/confirm polls → `getLoginInfo` (ignored while signed in) |
//! | `LoadConversations` | `hiddenconvers/get-all` first, then `getlg/v4` + `getmg-v2` + `get-last-msgs` + `getfriends` + `pinconvers/list` + `archivedchat/list` + `conv/getUnreadMark` (+ `getminiprofiles` for non-friends), with the synced store (as `zalor chats`) |
//! | `LoadHistory` (group) | `getrecentv2`; an empty newest page falls back to the synced copy, else `HistoryUnavailable` with the reason |
//! | `LoadHistory` (1-1) | the copy synced from the phone (local store), else `HistoryUnavailable` |
//! | `SyncFromPhone` | Sync V2 (`zalo_client::sync2`): ws 590/591/592 + 601 controls, batch downloads, `gid/decrypt`; saved to the local store, then `ConversationsDiscovered` + `HistoryLoaded`, then `LoadConversations` again |
//! | `CancelSync` | ends the running sync (cmd 591 reason 0) |
//! | `SendText` (group) | `group/sendmsg` with `clientId` = `local_id`; ack → `SendAcked`, cmd 521 echo reconciles |
//! | `SendText` (1-1) | `message/sms` (`SendText`, request matched against PC; docs/re/api-verification.md); to an end-to-end encrypted peer `/api/e2ee/pc/message/sms` ([`e2ee`], docs/re/e2ee.md) |
//! | `MarkRead` (group) | `group/deliveredv2` with `seen` 1 for the message (when known) + `subtab/seen` |
//! | `MarkRead` (1-1) | `message/seenv2` (`SeenV2`, unverified); arriving 1-1 messages are acked with `message/deliveredv2` (`UserDelivered`, `seen` 0) |
//! | `React` / `LoadPins` / `Pin` / `Unpin` | the unverified reaction and pin-board calls ([`social`]) |
//! | `Link` (`Load` / `Send`) | `message/parselink`, `message/link` / `group/sendlink` (unverified), see [`link`] |
//! | `SendRich` / `SendSticker` / `LoadGroupMembers` / sticker and quick-message loads | see [`composer`] (unverified calls) |
//! | every send | queued on disk first and sent in order: see [`outbox`] |
//! | `Logout` | local only: see [`files::sign_out`] |
//! | `Attach` | photos, files, contact and bank cards: see [`attach`] |
//! | `StartCall` / `AnswerCall` / `DeclineCall` / `HangUpCall` / `SetCallMuted` / `SetCallCamera` | the call task ([`call`]): `/api/voicecall/*` on the `voice_call` domain, relay UDP, audio and video |
//! | `GroupTools` | polls, reminders and notes ([`group_tools`]) |
//! | `GroupAdmin` | roles, settings, join link and requests, leave and disband ([`group_admin`]) |
//!
//! Realtime controls with `act_type` `"voip"` go to the call task as well.
//! Every group message that arrives over the websocket (own echoes included) is acknowledged
//! with `group/deliveredv2` (`seen` 0) about 250 ms later, batched per group, as Zalo Web does.

mod account;
pub(crate) mod attach;
mod call;
mod chat;
mod composer;
mod contacts;
mod e2ee;
mod export_data;
pub(crate) use stores::draft_store::export as draft_export;
mod files;
mod groups;
mod live;
mod map;
/// What [`zalor_model::State::terminated`] says after another session took the connection.
pub use map::TAKEN_OVER;
mod outbox;
pub(crate) use outbox::taking_back;
mod phrases;
mod platform;
pub(crate) mod scrub;
#[cfg(test)]
mod sealed_stores_tests;
mod session;
mod stores;
#[cfg(test)]
mod tests;
mod todo;

use account::{account_security, auto_reply, catalog, privacy};
use attach::photo;
use call::group_cards;
use chat::history::{
    load_conversations, load_group_history, load_synced_history, look_up_users, mark_group_read,
    receipts_loop, resolve_users, send_group_text, send_user_text, text_now_for,
};
use chat::local_history;
use chat::{
    actions, chat_list, cloud_segments, gallery, remote_delete, social, translate, vanish,
    voice_text,
};
pub(crate) use composer::my_stickers::restore as restore_stickers;
use composer::{emoji, gif, link, quick_manage, sticker_store};
use contacts::{avatar_renew, my_profile, presence};
pub use export_data::{device_messages, from_group_msg, kept_chats, local_data, local_file};
pub use files::media::cached_picture_path;
use files::media::{fetch_body, fetch_media, read_local_photo};
use files::{autodl, media_cache, resp_cache};
pub(crate) use files::{candidates, safe_name};

/// Seals drafts written plain, as the next sign-in would.
#[cfg(test)]
pub(crate) fn seal_drafts(root: &std::path::Path, uid: &str) {
    let _ = draft_store::load_and_seal(root, uid);
}

/// The stored drafts of `uid` as JSON; an error when they are there and cannot be read.
pub(crate) fn stored_drafts(root: &std::path::Path, uid: &str) -> std::io::Result<Option<Vec<u8>>> {
    draft_store::as_json(root, uid)
}
pub use files::{download_index, file_prefs};
use groups::{group_admin, group_avatars, group_cache, group_create, group_invite, group_tools};
pub use scrub::restored as scrub_restored;
use session::phone_sync::phone_sync;
use session::qr::{qr_flow, signed_in};
use session::{connection, maintenance, password_login};
use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
pub(crate) use stores::writing_store::restore as restore_writing;
use stores::{
    call_note_store, draft_store, list_store, recent_store, synced_search, versions_live,
    writing_store,
};
use zalor_ui::i18n::{t, tf};

use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender, WeakUnboundedSender};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use zalo_client::api::pins::pin_event;
use zalo_client::api::unverified::SendText;
use zalo_client::api::{GetMe, GroupDelivered, GroupMsg, SendGroupText, SubtabSeen};
use zalo_client::compose::{
    ListContext, Names, fetch_chat_list_reporting, fetch_group_history, fetch_names, is_self,
};
use zalo_client::imei::DeviceId;
use zalo_client::login::qr::{LoginResult, QrEvent, QrLogin, QrOutcome};
use zalo_client::realtime::config_from_session;
use zalo_client::sync2::{
    self, HistoryStore, IDENTITY_FILE, LiveSyncIo, StoredConversation, SyncEvent, SyncIdentity,
    SyncOptions, SyncResult, SyncRun, merge_synced_rows, to_group_msg,
};
use zalo_client::{
    ApiClient, CookieJar, HostMap, LoginCodecs, ParamCodec, Session, SessionCodec,
    SignedPlainCodec, Transport,
};
use zalo_realtime::{EventReceiver, RealtimeEvent, RealtimeHandle, Sync2Control, ThreadKind};
use zalor_model::{
    ClientEvent, Command, ConnectionState, ConvId, Conversation, ConversationKind, LocalId, MsgId,
    Preview, Profile, SyncPhase, SyncStatus, Timestamp, UserId,
};
use zalor_ui::EventSink;

use crate::backend::Backend;

#[cfg(target_os = "android")]
pub use platform::set_file_opener;
pub use platform::{Platform, SystemPlatform};

/// This process's folder for passing copies (videos, files being opened), for Data & storage.
pub fn temp_dir() -> std::path::PathBuf {
    files::temp::private_dir()
}

/// Most messages `getrecentv2` is asked for (the web uses 50).
const MAX_HISTORY: u32 = 50;
/// Group messages kept for read receipts (`deliveredv2` needs the whole item).
const RECENT_MESSAGES: usize = 500;
/// How long receipts for arriving group messages are collected before they are sent.
const RECEIPT_DELAY: Duration = Duration::from_millis(250);
/// Days of history "Sync messages from phone" asks for.
const SYNC_DAYS: u32 = 30;

const LOGGED_OUT: &str = "Signed out on this computer. The session was not revoked on Zalo's \
     servers (server logout is not implemented).";

pub struct RealBackend<P> {
    platform: Arc<P>,
    video: zalor_model::VideoFeed,
}

impl<P: Platform> RealBackend<P> {
    pub fn new(platform: P) -> Self {
        Self {
            platform: Arc::new(platform),
            video: zalor_model::VideoFeed::new(),
        }
    }

    /// Where the pictures of video calls go (the UI's feed).
    #[must_use]
    pub fn with_video(mut self, feed: zalor_model::VideoFeed) -> Self {
        self.video = feed;
        self
    }
}

impl<P: Platform> Backend for RealBackend<P> {
    async fn run(self, commands: UnboundedReceiver<Command>, events: EventSink) {
        let mut runner = Runner::new(self.platform, events);
        runner.video = self.video;
        runner.run(commands).await;
    }
}

fn emit_to(events: &EventSink, event: ClientEvent) {
    // The ttl of arriving messages goes first, so the model knows it when the message lands.
    if let Some(ttls) = vanish::announce(&event) {
        events.send(ttls);
    }
    if !events.send(event) {
        log::debug!("the model is gone; dropping a client event");
    }
}

/// Runs blocking storage work off the runtime.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> zalo_client::Result<T> + Send + 'static,
) -> Result<T, String> {
    match tokio::task::spawn_blocking(f).await {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(e)) => Err(e.to_string()),
        Err(e) => Err(format!("storage task failed: {e}")),
    }
}

/// The signed-in account, shared with the tasks that run its calls.
struct Live<T> {
    uid: String,
    /// The device id the session was made on (to check `transfer_msg` controls).
    imei: String,
    /// What the phone shows for this computer during a sync (Zalo PC sends the host name).
    device_name: String,
    /// See [`Platform::sync_root`]; `None` when there is no data directory.
    sync_root: Option<PathBuf>,
    /// [`Platform::open_dir`]: passing copies, emptied at start-up and sign-out.
    passing: PathBuf,
    /// The session's "My Documents" account, if the session knows it.
    send2me_id: Option<String>,
    /// `settings.features.task_setting` of this sign-in ([`Session::task_setting`]).
    task_setting: Mutex<Option<serde_json::Value>>,
    api: ApiClient<T>,
    codec: SessionCodec,
    events: EventSink,
    names: Mutex<Names>,
    /// What the chat-list load may skip ([`zalo_client::list_cache`]), kept in [`list_store`].
    list_cache: Mutex<zalo_client::list_cache::ListCache>,
    /// Versioned labels, quick messages, mutes, nicknames and profile stamps ([`versions_store`]).
    versions: Mutex<zalo_client::versions::VersionCache>,
    /// Orders the settings cache's background writes and stops them at sign-out.
    versions_writer: list_store::Writer,
    /// The messages not yet at the server ([`outbox`]).
    outbox: Arc<outbox::Outbox>,
    /// The composer drafts ([`draft_store`]).
    drafts: draft_store::Store,
    /// Orders the writes of [`writing_store`].
    writing_writer: list_store::Writer,
    /// The server list versions of this sign-in (`extra_ver`), unknown when stale.
    server_versions: zalo_client::versions::ServerVersions,
    /// Orders the cache's background writes and stops them at sign-out.
    list_writer: list_store::Writer,
    /// The daily group version check ([`group_cache`]).
    group_timer: group_cache::Timer,
    recent: Mutex<VecDeque<GroupMsg>>,
    voice_text: voice_text::Requests,
    /// Addresses the user pressed to follow off Zalo ([`files::follows`]).
    redirects: Mutex<std::collections::HashSet<String>>,
    receipts: UnboundedSender<(ThreadKind, GroupMsg)>,
    /// Per 1-1 peer: the newest message id a read receipt already covered.
    seen_sent: Mutex<std::collections::HashMap<String, u64>>,
    /// Messages handed to the model, for reactions and pins ([`known`]).
    known: Mutex<social::KnownMessages>,
    /// Pin boards and seen reactions ([`social`]).
    social: Mutex<social::Social>,
    /// One group `board/pin/list` at a time ([`social::group_pinned_topics`]).
    pin_fetch: tokio::sync::Mutex<()>,
    /// Downloads in progress, so that one URL is not fetched twice ([`files`], [`autodl`]).
    in_flight: files::InFlight,
    /// Closed when this sign-in ends, so its tasks write nothing of the account afterwards.
    fence: files::Fence,
    /// Photo and file uploads in flight ([`attach`]).
    attachments: attach::Attachments,
    /// Reminders watched for the local "due" notice.
    tools: group_tools::Tools,
    /// End-to-end encrypted chats ([`e2ee`]).
    e2ee: Arc<e2ee::E2ee>,
    /// The call task, for the group call lines ([`group_cards`]).
    call_task: group_cards::CallTask,
    /// People found by phone number ([`group_invite`]): invitations say so.
    phone_found: Mutex<std::collections::HashSet<String>>,
    /// The disappearing-message time of each conversation ([`vanish`]).
    vanish: vanish::Ttls,
    /// Numbers the searches of the stored history: only the latest one is run.
    history_searches: std::sync::atomic::AtomicU64,
    name_queue: chat::name_queue::NameQueue,
    /// Numbers the searches of everything on this device, likewise.
    global_searches: std::sync::atomic::AtomicU64,
    /// Reads the hidden chats again while that fails ([`chat_list::retry_hidden`]).
    hidden_retry: Mutex<Option<tokio::task::AbortHandle>>,
}

impl<T: Transport + 'static> Live<T> {}

/// A finished QR login, handed from its task to the runner.
struct LoggedIn {
    session: Box<Session>,
    device: DeviceId,
}

/// The backend's main loop and the state it owns.
struct Runner<P: Platform> {
    platform: Arc<P>,
    events: EventSink,
    logged_in_tx: UnboundedSender<LoggedIn>,
    logged_in_rx: UnboundedReceiver<LoggedIn>,
    /// Calls that failed with an expired session, tagged with the sign-in that made them
    /// ([`Self::session_gen`]), so a late one from an older sign-in is ignored.
    expired_tx: UnboundedSender<u64>,
    expired_rx: UnboundedReceiver<u64>,
    session_gen: u64,
    /// The account of the latest sign-in, kept when its session expires so that a sign-out
    /// still knows whose files to remove.
    account: Option<String>,
    /// The signed-in account as the list of accounts shows it.
    profile: Option<zalo_client::roster::Remembered>,
    /// Other accounts are remembered ([`session::switch`]).
    has_others: bool,
    /// Closes the event sink of the current sign-in's tasks.
    gate: Option<zalor_ui::EventGate>,
    /// Another account took over and the model has not said so yet: what is asked for
    /// meanwhile was meant for the one before ([`session::switch`]).
    stale: bool,
    /// The fences and background writers of the sign-ins that ended, for the next sign-out.
    ended: Vec<(String, files::Fence, [list_store::Writer; 5])>,
    live: Option<Arc<Live<P::Transport>>>,
    receipts_task: Option<JoinHandle<()>>,
    outbox_task: Option<JoinHandle<()>>,
    /// Chat list actions still on their way to Zalo, given a moment when the app quits.
    list_calls: Vec<JoinHandle<()>>,
    /// Waits for a key store that cannot be used yet (`e2ee::watch`).
    store_task: Option<JoinHandle<()>>,
    login_task: Option<JoinHandle<()>>,
    /// Feeds the password login task (held in `login_task`), while its form is open.
    password_login: Option<UnboundedSender<zalor_model::PasswordCommand>>,
    realtime: Option<RealtimeHandle>,
    realtime_events: Option<EventReceiver>,
    connection: ConnectionState,
    /// The realtime config (for restarts) and the resume check ([`connection`]).
    link: Option<connection::Link>,
    /// The running sync's control feed, cancel switch and task.
    sync_controls: Option<UnboundedSender<Sync2Control>>,
    sync_cancel: Option<watch::Sender<bool>>,
    sync_task: Option<JoinHandle<()>>,
    /// The latest one-time `temp_key` from a `transfer_msg` control, for the next sync.
    temp_key: Option<String>,
    /// The signed-in account's call task ([`call::CallDriver`]).
    calls: Option<UnboundedSender<call::CallInput>>,
    /// That task, waited for on the way out so that a hang-up leaves.
    call_task: Option<tokio::task::JoinHandle<()>>,
    /// Where the pictures of video calls go.
    video: zalor_model::VideoFeed,
}

impl<P: Platform> Runner<P> {}
