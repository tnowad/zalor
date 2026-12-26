//! A bad network between two made-up instances on the loopback address: the driver of a call on
//! one side, the fake relay on the other, and in between a link that loses, delays, reorders and
//! narrows, breaks for a while, or shows the relay a new address. What happens to each packet
//! follows from the seed.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use zalor_model::CallLink;

use super::*;

/// How bad the link is, each way.
#[derive(Clone, Copy, Debug, Default)]
struct Profile {
    /// Packets lost, of 100.
    loss: u64,
    delay_ms: u64,
    /// Up to this much more delay, so packets pass each other.
    jitter_ms: u64,
    /// Bandwidth; 0: no limit.
    kbps: u64,
}

#[derive(Default)]
struct State {
    profile: Profile,
    /// Nothing passes before this.
    broken_until: Option<Instant>,
}

struct Way {
    rng: u64,
    free_at: Instant,
}

impl Way {
    fn new(seed: u64) -> Self {
        Self {
            rng: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
            free_at: Instant::now(),
        }
    }

    fn roll(&mut self, of: u64) -> u64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        self.rng % of.max(1)
    }

    /// When a packet of `bytes` arrives; `None`: lost.
    fn carry(&mut self, state: &State, bytes: usize) -> Option<Instant> {
        let now = Instant::now();
        let p = state.profile;
        if state.broken_until.is_some_and(|t| now < t) || self.roll(100) < p.loss {
            return None;
        }
        let mut at = now;
        if let Some(took) = (bytes as u64 * 8 * 1000).checked_div(p.kbps) {
            at = self.free_at.max(now);
            if at - now > Duration::from_millis(600) {
                return None;
            }
            at += Duration::from_micros(took);
            self.free_at = at;
        }
        Some(at + Duration::from_millis(p.delay_ms + self.roll(p.jitter_ms + 1)))
    }
}

pub(super) struct BadLink {
    /// What the driver takes for the relay.
    pub(super) addr: SocketAddr,
    state: Arc<Mutex<State>>,
    rebind: mpsc::UnboundedSender<()>,
}

impl BadLink {
    pub(super) async fn new(relay: SocketAddr, seed: u64) -> Self {
        let front = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let addr = front.local_addr().unwrap();
        let state = Arc::new(Mutex::new(State::default()));
        let (rebind, mut rebound) = mpsc::unbounded_channel::<()>();
        let shared = state.clone();
        tokio::spawn(async move {
            let new_back = async || {
                let s = UdpSocket::bind("127.0.0.1:0").await.unwrap();
                s.connect(relay).await.unwrap();
                Arc::new(s)
            };
            let mut back = new_back().await;
            let (mut up, mut down) = (Way::new(seed), Way::new(seed + 1));
            let mut client = None;
            let (mut a, mut b) = (vec![0u8; 2048], vec![0u8; 2048]);
            loop {
                tokio::select! {
                    Some((n, from)) = next_datagram(&front, &mut a) => {
                        client = Some(from);
                        let at = up.carry(&shared.lock().unwrap_or_else(PoisonError::into_inner), n);
                        if let Some(at) = at {
                            let (to, data) = (back.clone(), a[..n].to_vec());
                            tokio::spawn(async move {
                                tokio::time::sleep_until(at.into()).await;
                                let _ = to.send(&data).await;
                            });
                        }
                    }
                    Some((n, _)) = next_datagram(&back, &mut b) => {
                        let at = down.carry(&shared.lock().unwrap_or_else(PoisonError::into_inner), n);
                        if let (Some(at), Some(client)) = (at, client) {
                            let (to, data) = (front.clone(), b[..n].to_vec());
                            tokio::spawn(async move {
                                tokio::time::sleep_until(at.into()).await;
                                let _ = to.send_to(&data, client).await;
                            });
                        }
                    }
                    Some(()) = rebound.recv() => back = new_back().await,
                    else => return,
                }
            }
        });
        Self {
            addr,
            state,
            rebind,
        }
    }

    fn set(&self, profile: Profile) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .profile = profile;
    }

    /// Nothing passes, either way, for `ms`.
    pub(super) fn break_for_ms(&self, ms: u64) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .broken_until = Some(Instant::now() + Duration::from_millis(ms));
    }

    /// The relay sees us on another address from now on, as after Wi-Fi to mobile.
    pub(super) fn change_address(&self) {
        let _ = self.rebind.send(());
    }
}

/// Plays until the tone is heard again, at most for `secs`.
async fn heard_within(rig: &mut Rig, secs: u64) {
    let until = Instant::now() + Duration::from_secs(secs);
    loop {
        let rms = rig.speaker_rms(600).await;
        if rms > 0.05 {
            return;
        }
        assert!(
            Instant::now() < until,
            "still silent ({rms}) after {secs} s"
        );
    }
}

fn links(rig: &Rig) -> Vec<CallLink> {
    rig.events
        .try_iter()
        .filter_map(|e| match e {
            ClientEvent::CallEnded { .. } => panic!("the call ended"),
            ClientEvent::CallUpdate(CallUpdate::Link { link, .. }) => Some(link),
            _ => None,
        })
        .collect()
}

/// What `change_address` can do to the fake relay: a reply to a socket that has just closed.
/// Only Windows tells an unconnected socket of it, so elsewhere this passes either way.
#[tokio::test]
async fn the_fake_relay_outlives_a_reply_to_a_closed_socket() {
    let relay = fake_relay().await;
    let init = ControlHeader::new(command::INIT_CALL_CALLER).build();
    let gone = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    gone.send_to(&init, relay).await.unwrap();
    // Closed before the relay, on this same thread, has read a thing.
    drop(gone);
    let here = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    // Time for the report to arrive between the two packets.
    tokio::time::sleep(Duration::from_millis(100)).await;
    here.send_to(&init, relay).await.unwrap();
    let mut buf = [0u8; 2048];
    tokio::time::timeout(Duration::from_secs(10), here.recv_from(&mut buf))
        .await
        .expect("the relay answers no more")
        .unwrap();
}

#[tokio::test]
async fn a_call_goes_on_over_a_bad_link_after_breaks_and_on_a_new_address() {
    let relay = fake_relay().await;
    let link = BadLink::new(relay, 7).await;
    let mut rig = Rig::over(link.addr).await;
    rig.inputs
        .send(CallInput::Dial {
            conv: conv_for("42"),
            peer: UserId::new("42"),
            video: false,
        })
        .unwrap();
    rig.until(phase_is(CallPhase::Connected)).await;
    heard_within(&mut rig, 20).await;

    link.set(Profile {
        loss: 5,
        delay_ms: 80,
        jitter_ms: 60,
        kbps: 200,
    });
    heard_within(&mut rig, 20).await;
    let _ = links(&rig);
    link.set(Profile::default());

    // The session's own test (`zalo-call-media/tests/dead_minute.rs`) loses a whole minute on a
    // made-up clock. Here the driver is shown to say so and recover; the 20 s break, which adds
    // only waiting, is for the long run.
    let long = std::env::var_os("ZALOR_SOAK_ROUNDS").is_some();
    for secs in if long { &[1, 5, 20][..] } else { &[1, 5] }.iter().copied() {
        link.break_for_ms(secs * 1000);
        rig.speaker_rms(secs * 1000).await;
        heard_within(&mut rig, 20).await;
        if secs > 1 {
            // Never silent without saying so, and said over when it is.
            let mut seen = links(&rig);
            let until = Instant::now() + Duration::from_secs(20);
            while seen.last() != Some(&CallLink::Good) {
                assert!(Instant::now() < until, "{secs} s: {seen:?}");
                rig.speaker_rms(500).await;
                seen.extend(links(&rig));
            }
            assert!(seen.contains(&CallLink::Reconnecting), "{secs} s: {seen:?}");
        }
    }

    link.change_address();
    heard_within(&mut rig, 20).await;
    let _ = links(&rig);
    rig.inputs.send(CallInput::HangUp).unwrap();
    rig.until(is_ended).await;
}
