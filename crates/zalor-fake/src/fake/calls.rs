//! Scripted calls.

use super::{Shared, catalog, now};
use crate::rt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;
#[cfg(feature = "calls")]
use tokio::sync::mpsc::{self, UnboundedSender};
#[cfg(feature = "calls")]
use zalor_model::CallPhase;
use zalor_model::{CallOutcome, ClientEvent, Command, ConvId, UserId};

// ---- calls -----------------------------------------------------------------------------------

#[cfg(feature = "calls")]
pub(super) type CallSlot = std::sync::Mutex<Option<UnboundedSender<Command>>>;

/// Whether a simulated call runs.
#[cfg(feature = "calls")]
pub(super) fn call_busy(slot: &CallSlot) -> bool {
    slot.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .is_some_and(|c| !c.is_closed())
}

/// The scripted incoming call (`ZALOR_FAKE_INCOMING_CALL`), if the script has one.
#[cfg(feature = "calls")]
pub(super) fn scripted_incoming_call(
    shared: &Arc<Shared>,
    slot: &Arc<CallSlot>,
) -> Option<rt::Task> {
    let after = shared.script.incoming_call_after?;
    let shared = shared.clone();
    let slot = slot.clone();
    Some(rt::spawn(async move {
        rt::sleep(after).await;
        if call_busy(&slot) {
            log::info!("fake: in a call; the scripted incoming call is off");
            return;
        }
        let (tx, rx) = mpsc::unbounded_channel();
        *slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(tx);
        let mut call = FakeCall::new(&shared, "lan", false);
        call.video = shared.script.incoming_call_video;
        call_flow(shared, call, rx).await;
    }))
}

/// Starts a simulated outgoing call, or hands a command to the running one.
#[cfg(feature = "calls")]
pub(super) fn fake_call_command(shared: &Arc<Shared>, slot: &CallSlot, command: Command) {
    if let Command::StartCall { conv, peer, video } = command {
        if call_busy(slot) {
            shared.emit(ClientEvent::CallEnded {
                call_id: None,
                conv,
                peer,
                outgoing: true,
                video,
                outcome: CallOutcome::Failed("already in a call".into()),
                duration_s: 0,
                ts: now(),
            });
            return;
        }
        let (tx, rx) = mpsc::unbounded_channel();
        *slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(tx);
        let mut fake = FakeCall::new(shared, peer.as_str(), true);
        fake.conv = conv;
        fake.video = video;
        rt::spawn(call_flow(shared.clone(), fake, rx));
        return;
    }
    let sent = slot
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .is_some_and(|tx| tx.send(command).is_ok());
    if !sent {
        log::info!("fake: no call running");
    }
}

/// A simulated 1-1 call.
#[cfg(feature = "calls")]
pub(super) struct FakeCall {
    call_id: u32,
    conv: ConvId,
    peer: UserId,
    peer_name: String,
    outgoing: bool,
    video: bool,
}

#[cfg(feature = "calls")]
impl FakeCall {
    pub(super) fn new(_shared: &Shared, peer: &str, outgoing: bool) -> Self {
        let entry = catalog()
            .into_iter()
            .find(|c| c.direct_peer() == Some(peer));
        Self {
            call_id: u32::try_from(NEXT_CALL.fetch_add(1, Ordering::Relaxed)).unwrap_or(1),
            conv: ConvId::new(entry.as_ref().map_or(peer, |c| c.id)),
            peer: UserId::new(peer),
            peer_name: entry.map_or_else(|| peer.to_owned(), |c| c.name.to_owned()),
            outgoing,
            video: false,
        }
    }
}

#[cfg(feature = "calls")]
pub(super) static NEXT_CALL: AtomicU64 = AtomicU64::new(1_000_000_001);

/// Waits `d` for a call command. `None`: the time ran out (or nobody can send any more).
#[cfg(feature = "calls")]
pub(super) async fn next_call_command(
    rx: &mut UnboundedReceiver<Command>,
    d: Duration,
) -> Option<Option<Command>> {
    use futures_util::future::{Either, select};
    use futures_util::pin_mut;

    let sleep = rt::sleep(d);
    let recv = rx.recv();
    pin_mut!(sleep);
    pin_mut!(recv);
    match select(sleep, recv).await {
        Either::Left(((), _)) => None,
        Either::Right((c, _)) => Some(c),
    }
}

/// Runs one simulated call: ring, connect, and end on a hang-up, a decline or a timeout.
#[cfg(feature = "calls")]
pub(super) async fn call_flow(
    shared: Arc<Shared>,
    call: FakeCall,
    mut rx: UnboundedReceiver<Command>,
) {
    let id = call.call_id;
    let phase = |phase| ClientEvent::CallPhase {
        call_id: id,
        phase,
        at: now(),
    };
    let end = |outcome, duration_s| ClientEvent::CallEnded {
        call_id: Some(id),
        conv: call.conv.clone(),
        peer: call.peer.clone(),
        outgoing: call.outgoing,
        video: call.video,
        outcome,
        duration_s,
        ts: now(),
    };
    let script = shared.script.clone();
    let mut camera = call.video;
    if call.outgoing {
        shared.emit(ClientEvent::CallStarted {
            call_id: id,
            conv: call.conv.clone(),
            peer: call.peer.clone(),
            video: call.video,
        });
        shared.emit(phase(CallPhase::Dialing));
        if let Some(c) = next_call_command(&mut rx, script.call_ring_after).await {
            log::info!("fake call: {c:?} while dialling");
            return shared.emit(end(CallOutcome::Cancelled, 0));
        }
        if call.peer_name.contains("bận") {
            return shared.emit(end(CallOutcome::Busy, 0));
        }
        shared.emit(phase(CallPhase::Ringing));
        if let Some(c) = next_call_command(&mut rx, script.call_answer_after).await {
            log::info!("fake call: {c:?} while ringing");
            return shared.emit(end(CallOutcome::Cancelled, 0));
        }
    } else {
        shared.emit(ClientEvent::CallIncoming {
            call_id: id,
            conv: call.conv.clone(),
            peer: call.peer.clone(),
            peer_name: call.peer_name.clone(),
            video: call.video,
        });
        shared.emit(phase(CallPhase::Incoming));
        loop {
            match next_call_command(&mut rx, script.call_missed_after).await {
                None | Some(None) => return shared.emit(end(CallOutcome::Missed, 0)),
                Some(Some(Command::AnswerCall)) => break,
                Some(Some(Command::SetCallCamera { on })) => camera = on,
                Some(Some(Command::SetCallMuted { .. })) => {}
                Some(Some(_)) => return shared.emit(end(CallOutcome::Declined, 0)),
            }
        }
        shared.emit(phase(CallPhase::Connecting));
        rt::sleep(script.call_ring_after / 4).await;
    }
    shared.emit(phase(CallPhase::Connected));
    let t0 = std::time::Instant::now();
    let mut video: Option<Box<dyn CallVideo>> = if call.video {
        shared.call_video.as_ref().map(|f| f(&shared.video, camera))
    } else {
        None
    };
    loop {
        match rx.recv().await {
            Some(Command::SetCallMuted { muted }) => {
                log::info!("fake call: muted {muted}");
            }
            Some(Command::Call(zalor_model::CallCommand::Hold { on })) => {
                log::info!("fake call: held {on}");
            }
            Some(Command::SetCallCamera { on }) => {
                log::info!("fake call: camera {on}");
                if let Some(v) = &mut video {
                    v.set_camera(&shared.video, on);
                }
            }
            other => {
                log::info!("fake call: {other:?}, ending");
                drop(video);
                shared.video.clear_all();
                let secs = u32::try_from(t0.elapsed().as_secs()).unwrap_or(u32::MAX);
                return shared.emit(end(CallOutcome::Completed, secs));
            }
        }
    }
}

/// Starts the video side of a simulated call (desktop only; the web build has none).
#[cfg(feature = "calls")]
pub trait CallVideo: Send {
    /// Turn our "camera" on/off, publishing to `feed`.
    fn set_camera(&mut self, feed: &zalor_model::VideoFeed, on: bool);
}

/// Makes a [`CallVideo`] for a call. `bool` is whether the camera starts on.
#[cfg(feature = "calls")]
pub type CallVideoFactory =
    Box<dyn Fn(&zalor_model::VideoFeed, bool) -> Box<dyn CallVideo> + Send + Sync>;
