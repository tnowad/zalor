//! The sound devices of a call.

use zalo_call_media::adapt::AudioAdapter;

use super::output_watch::{Output, OutputKind, OutputProbe, OutputWatch, left_private};
use super::{
    ApmConfig, Audio, AudioProcessor, AudioReceiver, AudioSender, CallProblem, Duration,
    EncoderConfig, Instant, JitterConfig, NoiseWatch, PcmQueue, UnboundedSender,
};

/// Keeps the sound card open while alive.
pub trait AudioGuard: Send {}

impl<T: Send> AudioGuard for T {}

/// The encoder following the loss on the way.
#[derive(Default)]
pub(super) struct Follow {
    adapter: AudioAdapter,
    /// Frames received and frames that never came, as of the last look.
    seen: (u64, u64),
}

impl Follow {
    /// The share of frames missing since the last call, from the jitter buffer's counts
    /// (`played`, `lost`); `None` with too few to say.
    pub(super) fn missing(&mut self, played: u64, lost: u64) -> Option<f32> {
        let (p, l) = (
            played.saturating_sub(self.seen.0),
            lost.saturating_sub(self.seen.1),
        );
        self.seen = (played, lost);
        #[expect(clippy::cast_precision_loss, reason = "a second of frames")]
        (p + l >= 20).then(|| l as f32 / (p + l) as f32)
    }

    pub(super) fn apply(&mut self, loss: f32, sender: &mut AudioSender) {
        if let Some(cfg) = self.adapter.sample(loss) {
            log::info!(
                "call audio: {} kb/s, FEC for {}% loss",
                cfg.bitrate_bps / 1000,
                cfg.loss_percent
            );
            sender.reconfigure(cfg);
        }
    }
}

/// Opens capture and playback on the 16 kHz mono queues. Device errors go to `errors`.
pub trait AudioIo: Send + 'static {
    fn start(
        &mut self,
        mic: PcmQueue,
        speaker: PcmQueue,
        errors: UnboundedSender<String>,
        ask: bool,
    ) -> Box<dyn AudioGuard>;

    /// What the desktop does while the call's audio runs (stay awake, pause other players).
    /// Dropped with the call's audio, whichever way the call ends. Test devices have none.
    fn call_media(&mut self) -> Option<crate::call_media::CallMedia> {
        None
    }

    /// The speakers and headsets there are now; empty when the system does not list them.
    fn outputs(&self) -> Vec<String> {
        Vec::new()
    }

    /// Tells which output the sound comes out of, where the system can be asked. `None`:
    /// nothing to watch (test devices; Android routes and watches by itself).
    fn output_probe(&self) -> Option<OutputProbe> {
        None
    }

    /// A missing microphone or speaker, checked before we place a call.
    fn missing(&self) -> Option<CallProblem> {
        None
    }
}

/// The default input and output through cpal, on a thread of their own.
pub struct CpalIo;

#[cfg(not(feature = "call-audio"))]
impl AudioIo for CpalIo {
    /// Android builds without cpal and still has a side of a call to run (a foreground service).
    #[cfg(target_os = "android")]
    fn call_media(&mut self) -> Option<crate::call_media::CallMedia> {
        Some(crate::call_media::CallMedia::start(
            zalor_model::media_hub::hub().pause_in_calls(),
        ))
    }

    /// Lean dev build (`cargo dev`): no cpal; only the platform's own audio, if it has one.
    fn start(
        &mut self,
        mic: PcmQueue,
        speaker: PcmQueue,
        errors: UnboundedSender<String>,
        ask: bool,
    ) -> Box<dyn AudioGuard> {
        if let Some(open) = crate::platform_media::audio() {
            return open_platform_audio(open, mic, speaker, errors, ask);
        }
        let _ = ask;
        let _ = errors.send("this build has no audio support (feature call-audio)".to_owned());
        Box::new(())
    }
}

#[cfg(feature = "call-audio")]
impl AudioIo for CpalIo {
    fn output_probe(&self) -> Option<OutputProbe> {
        if crate::platform_media::audio().is_some() {
            return None;
        }
        super::output_watch::system_probe()
    }

    fn outputs(&self) -> Vec<String> {
        zalor_audio::devices::output_devices()
    }

    fn missing(&self) -> Option<CallProblem> {
        missing_devices(
            !zalor_audio::input_devices().is_empty(),
            !zalor_audio::devices::output_devices().is_empty(),
        )
    }

    fn call_media(&mut self) -> Option<crate::call_media::CallMedia> {
        Some(crate::call_media::CallMedia::start(
            zalor_model::media_hub::hub().pause_in_calls(),
        ))
    }

    fn start(
        &mut self,
        mic: PcmQueue,
        speaker: PcmQueue,
        errors: UnboundedSender<String>,
        ask: bool,
    ) -> Box<dyn AudioGuard> {
        if let Some(open) = crate::platform_media::audio() {
            return open_platform_audio(open, mic, speaker, errors, ask);
        }
        // A desktop asks nobody.
        let _ = ask;
        let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
        let spawned = std::thread::Builder::new()
            .name("zalor-audio".into())
            .spawn(move || {
                let err = errors.clone();
                // The devices picked in Settings > Calls; a missing one means the default.
                let picked = zalor_audio::devices::current();
                let choice = zalo_call_media::cpal_io::DeviceChoice {
                    input: picked.input,
                    output: picked.output,
                };
                let opened =
                    zalo_call_media::cpal_io::CpalAudio::start(mic, speaker, &choice, move |e| {
                        let _ = err.send(e.to_string());
                    });
                match opened {
                    Ok(audio) => {
                        log::info!("call audio: default input and output opened");
                        // Until the guard (the sender) is dropped.
                        let _ = stop_rx.recv();
                        drop(audio);
                        log::info!("call audio: devices closed");
                    }
                    Err(e) => {
                        let _ = errors.send(format!("{AUDIO_OPEN_FAILED}: {e}"));
                    }
                }
            });
        if let Err(e) = spawned {
            log::warn!("call audio: cannot start the audio thread: {e}");
        }
        Box::new(stop_tx)
    }
}

/// The platform's own capture and playback (`platform_media`), as an [`AudioGuard`].
pub(super) fn open_platform_audio(
    open: crate::platform_media::AudioOpener,
    mic: PcmQueue,
    speaker: PcmQueue,
    errors: UnboundedSender<String>,
    ask: bool,
) -> Box<dyn AudioGuard> {
    Box::new(open(
        mic,
        speaker,
        Box::new(move |e| {
            let _ = errors.send(e);
        }),
        ask,
    ))
}

/// How long after a device broke it is opened again.
const REOPEN_AFTER: Duration = Duration::from_secs(1);
/// Openings in a row that may fail before the call gives up and says so.
const REOPEN_TRIES: u8 = 5;
/// A stream that ran this long was fine: the next failure starts the count again.
const REOPEN_HEALTHY: Duration = Duration::from_secs(30);

/// Which devices a call's audio runs on, and the repair of a stream that broke.
#[derive(Default)]
pub(super) struct Devices {
    /// Microphone and speaker as picked when they were opened.
    opened: (Option<String>, Option<String>),
    retry_at: Option<Instant>,
    reopened_at: Option<Instant>,
    tries: u8,
    /// The system refused the microphone in this call: reopening does not ask again.
    mic_refused: bool,
    /// Newly picked devices that are opening; the old ones play until they do.
    pub(super) pending: Option<Pending>,
    /// The speakers there were when last looked.
    outputs: Vec<String>,
    watch: Option<OutputWatch>,
    /// Where the sound went when last looked: at first, where the call started.
    route: Option<Output>,
    /// The system cannot say where the sound goes.
    blind: bool,
    /// The system said it moved the sound, and where to is not known yet.
    pub(super) moving: bool,
}

/// What [`Audio::follow_devices`] found out.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct DeviceNews {
    /// A private output went away: nothing may play until the user says so.
    pub(super) lost: bool,
    /// It turned out that such a thing cannot be seen on this system.
    pub(super) blind: bool,
}

/// Devices opening beside the running ones, on queues of their own.
pub(super) struct Pending {
    guard: Box<dyn AudioGuard>,
    mic: PcmQueue,
    speaker: PcmQueue,
    since: Instant,
}

/// What [`Devices::due`] asks for.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Due {
    No,
    /// Other devices were picked: the running ones still work.
    Changed,
    /// The stream broke.
    Repair,
}

/// How long new devices have to give their first sound before the old ones are let go.
const SWAP_WITHIN: Duration = Duration::from_millis(1500);
/// A broken stream (headphones pulled out) is opened again this soon, the first time.
const FIRST_REOPEN: Duration = Duration::from_millis(100);

fn picked() -> (Option<String>, Option<String>) {
    let d = zalor_audio::devices::current();
    (d.input, d.output)
}

impl Devices {
    pub(super) fn now_open() -> Self {
        Self {
            opened: picked(),
            ..Self::default()
        }
    }

    /// The device says the microphone is refused. Returns whether that is known already.
    pub(super) fn refuse_microphone(&mut self) -> bool {
        std::mem::replace(&mut self.mic_refused, true)
    }

    pub(super) fn allow_microphone(&mut self) {
        self.mic_refused = false;
    }

    /// A device error while the call runs. `true`: it will be opened again, say nothing.
    /// `opening` errors count only while reopening: the first opening's failure is reported.
    pub(super) fn failed(&mut self, opening: bool, now: Instant) -> bool {
        if opening && self.tries == 0 {
            // New picks that do not open: the old devices stay, and the user is told.
            self.pending = None;
            return false;
        }
        if self
            .reopened_at
            .is_some_and(|t| now.saturating_duration_since(t) >= REOPEN_HEALTHY)
        {
            self.tries = 0;
        }
        if self.tries >= REOPEN_TRIES {
            return false;
        }
        let wait = if self.tries == 0 {
            FIRST_REOPEN
        } else {
            REOPEN_AFTER
        };
        self.retry_at.get_or_insert(now + wait);
        true
    }

    /// Whether a speaker or headset that was there is gone, given those there are now.
    pub(super) fn lost_output(&mut self, now: Vec<String>) -> bool {
        // An empty list says nothing: listing failed, or the system does not list.
        if now.is_empty() {
            return false;
        }
        let lost = self.outputs.iter().any(|o| !now.contains(o));
        self.outputs = now;
        lost
    }

    /// The system moved the sound to another output by itself (macOS says so): silence
    /// until it is known to be a private one, unless it was a loudspeaker anyway.
    pub(super) fn output_moved(&mut self) {
        let Some(watch) = &self.watch else { return };
        self.moving = self
            .route
            .as_ref()
            .is_none_or(|r| r.kind != OutputKind::Speaker);
        let _ = watch.nudge.send(());
    }

    /// Takes what the watch saw.
    fn watch_output(&mut self) -> DeviceNews {
        let mut news = DeviceNews::default();
        let Some(watch) = &self.watch else {
            return news;
        };
        while let Ok(seen) = watch.seen.try_recv() {
            match seen {
                Some(now) => {
                    self.blind = false;
                    self.moving = false;
                    news.lost |= self
                        .route
                        .as_ref()
                        .is_some_and(|was| left_private(was, &now));
                    self.route = Some(now);
                }
                None => {
                    // Moved, and no telling where to: as good as gone.
                    news.lost |= std::mem::take(&mut self.moving);
                    if self.route.is_none() && !self.blind {
                        self.blind = true;
                        news.blind = true;
                    }
                }
            }
        }
        news
    }

    /// Whether the devices have to be opened now: a broken stream is due, or the user picked
    /// other ones in Settings.
    pub(super) fn due(&mut self, now: Instant) -> Due {
        let want = picked();
        if want != self.opened {
            self.opened = want;
            // The user's own choice: wherever it goes is where the sound belongs.
            self.route = None;
            self.moving = false;
            self.retry_at = None;
            self.tries = 0;
            return Due::Changed;
        }
        if self.retry_at.is_some_and(|t| now >= t) {
            self.retry_at = None;
            self.tries += 1;
            self.reopened_at = Some(now);
            return Due::Repair;
        }
        Due::No
    }
}

impl Audio {
    /// Swaps the sound card under a running call: the codec and the echo canceller stay. New
    /// picks open beside the old devices, which play until the new ones are heard, so that
    /// there is no gap; a broken stream is simply opened again.
    #[expect(
        clippy::used_underscore_binding,
        reason = "`_device` is only held, and here replaced"
    )]
    pub(super) fn follow_devices(
        &mut self,
        now: Instant,
        io: &mut impl AudioIo,
        errors: &UnboundedSender<String>,
    ) -> DeviceNews {
        let mut news = self.devices.watch_output();
        let ready = self.devices.pending.as_ref().is_some_and(|p| {
            !p.mic.is_empty() || now.saturating_duration_since(p.since) >= SWAP_WITHIN
        });
        if ready && let Some(p) = self.devices.pending.take() {
            self._device = p.guard;
            self.mic = p.mic;
            self.speaker = p.speaker;
            log::info!("call audio: now on the new devices");
        }
        let due = self.devices.due(now);
        if due == Due::No {
            return news;
        }
        // Before anything plays again: did a speaker or headset go away?
        // Where the sound server cannot be asked, a vanished device is all there is to go by.
        news.lost |= due == Due::Repair
            && self.devices.route.is_none()
            && self.devices.lost_output(io.outputs());
        log::info!("call audio: opening the devices again");
        let ask = !self.devices.mic_refused;
        if due == Due::Changed {
            let (mic, speaker) = (PcmQueue::new(10), PcmQueue::new(10));
            let guard = io.start(mic.clone(), speaker.clone(), errors.clone(), ask);
            self.devices.pending = Some(Pending {
                guard,
                mic,
                speaker,
                since: now,
            });
        } else {
            // The old stream first: the new one may be the same device.
            self.devices.pending = None;
            self._device = Box::new(());
            self._device = io.start(self.mic.clone(), self.speaker.clone(), errors.clone(), ask);
        }
        news
    }
}

/// How the errors of a sound card or camera that does not open begin; those get a dialog, the
/// others (stream errors during the call) a toast.
pub(super) const AUDIO_OPEN_FAILED: &str = "cannot open the audio devices";

pub(super) use crate::video::CAMERA_OPEN_FAILED;

/// The dialog for an audio error, if it gets one.
pub(super) fn audio_problem(error: &str) -> Option<CallProblem> {
    if error == crate::platform_media::MICROPHONE_DENIED {
        return Some(CallProblem::MicrophoneDenied);
    }
    let why = error.strip_prefix(AUDIO_OPEN_FAILED)?;
    Some(if why.contains("no input device") {
        CallProblem::NoMicrophone
    } else if why.contains("no output device") {
        CallProblem::NoSpeaker
    } else {
        CallProblem::DeviceFailed
    })
}

#[cfg_attr(not(feature = "call-audio"), allow(dead_code))]
pub(super) fn missing_devices(mic: bool, speaker: bool) -> Option<CallProblem> {
    match (mic, speaker) {
        (true, true) => None,
        (false, true) => Some(CallProblem::NoMicrophone),
        (true, false) => Some(CallProblem::NoSpeaker),
        (false, false) => Some(CallProblem::NoMicrophoneNorSpeaker),
    }
}

pub(super) fn start_audio(
    apm: ApmConfig,
    min_delay: Option<Duration>,
    muted: bool,
    io: &mut impl AudioIo,
    errors: &UnboundedSender<String>,
) -> Result<Audio, String> {
    let mut sender = AudioSender::new(EncoderConfig::default()).map_err(|e| e.to_string())?;
    sender.set_muted(muted);
    let mut jitter = JitterConfig::default();
    if let Some(d) = min_delay {
        jitter.min_delay = d;
        jitter.max_delay = jitter.max_delay.max(d);
    }
    let receiver = AudioReceiver::new(jitter).map_err(|e| e.to_string())?;
    // 200 ms each way at most.
    let mic = PcmQueue::new(10);
    let speaker = PcmQueue::new(10);
    let device = io.start(mic.clone(), speaker.clone(), errors.clone(), true);
    let desktop = io.call_media();
    Ok(Audio {
        sender,
        receiver,
        mic,
        speaker,
        _device: device,
        _desktop: desktop,
        encode_errors: 0,
        apm: AudioProcessor::new(apm),
        devices: {
            let mut devices = Devices::now_open();
            devices.outputs = io.outputs();
            devices.watch = io.output_probe().map(OutputWatch::start);
            devices
        },
        noise: NoiseWatch::default(),
        boosted: false,
        follow: Follow::default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_broken_stream_is_opened_again_a_few_times() {
        let t0 = Instant::now();
        let mut d = Devices::now_open();
        assert!(!d.failed(true, t0), "the first opening's failure is told");
        assert_eq!(d.due(t0), Due::No);
        let mut now = t0;
        for _ in 0..REOPEN_TRIES {
            assert!(d.failed(false, now));
            assert_eq!(d.due(now), Due::No, "not at once");
            now += REOPEN_AFTER;
            assert_eq!(d.due(now), Due::Repair);
        }
        assert!(!d.failed(true, now), "gives up and says so");
        // One that ran well for a while starts over.
        assert!(d.failed(false, now + REOPEN_HEALTHY));
    }

    /// Devices that note whether the user may be asked.
    #[derive(Default)]
    struct Asked(Vec<bool>);

    impl AudioIo for Asked {
        fn start(
            &mut self,
            _mic: PcmQueue,
            _speaker: PcmQueue,
            _errors: UnboundedSender<String>,
            ask: bool,
        ) -> Box<dyn AudioGuard> {
            self.0.push(ask);
            Box::new(())
        }
    }

    #[test]
    fn picked_devices_take_over_once_they_are_heard() {
        let (errors, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut io = Asked::default();
        let mut audio =
            start_audio(ApmConfig::default(), None, false, &mut io, &errors).expect("a codec");
        let t0 = Instant::now();
        // As if other devices had been picked since they were opened.
        audio.devices.opened.0 = Some("another".into());
        let old = audio.mic.clone();
        audio.follow_devices(t0, &mut io, &errors);
        assert_eq!(io.0.len(), 2);
        old.push(&[1; 320]);
        assert!(audio.mic.pop_frame().is_some(), "the old ones go on");
        audio
            .devices
            .pending
            .as_ref()
            .expect("opening")
            .mic
            .push(&[2; 320]);
        audio.follow_devices(t0, &mut io, &errors);
        assert_eq!(audio.mic.pop_frame().map(|f| f[0]), Some(2));
        assert!(audio.devices.pending.is_none());
    }

    #[test]
    fn a_speaker_that_goes_away_is_noticed_and_a_new_one_is_not() {
        let list = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
        let mut d = Devices {
            outputs: list(&["speakers", "headset"]),
            ..Devices::default()
        };
        assert!(!d.lost_output(list(&["speakers", "headset", "hdmi"])));
        assert!(!d.lost_output(Vec::new()), "no list says nothing");
        assert!(d.lost_output(list(&["speakers", "hdmi"])));
        assert!(!d.lost_output(list(&["speakers", "hdmi"])), "told once");
    }

    #[test]
    fn a_pulled_headset_is_seen_without_any_stream_error() {
        use super::super::output_watch::OutputKind::{Private, Speaker};
        let (tx, seen) = std::sync::mpsc::channel();
        let (nudge, nudged) = std::sync::mpsc::channel();
        let mut d = Devices {
            watch: Some(OutputWatch { seen, nudge }),
            ..Devices::default()
        };
        let at = |id: &str, kind| {
            Some(Output {
                id: id.into(),
                kind,
            })
        };
        tx.send(at("jack", Private)).unwrap();
        assert!(!d.watch_output().lost, "where the call started");
        // macOS says it moved: silence until the new place is known.
        d.output_moved();
        assert!(d.moving && nudged.try_recv().is_ok());
        tx.send(at("speakers", Speaker)).unwrap();
        assert!(d.watch_output().lost);
        assert!(!d.moving);
        tx.send(at("hdmi", Speaker)).unwrap();
        assert!(!d.watch_output().lost, "one loudspeaker to another");
        d.output_moved();
        assert!(!d.moving);
        // Moved, and then no telling where to: held, with a way to resume.
        d.route = at("jack", Private);
        d.output_moved();
        tx.send(None).unwrap();
        assert!(d.watch_output().lost && !d.moving);
        // A system that cannot be asked is said so, once.
        d.route = None;
        tx.send(None).unwrap();
        tx.send(None).unwrap();
        assert!(d.watch_output().blind);
        tx.send(None).unwrap();
        assert!(!d.watch_output().blind);
    }

    #[test]
    fn a_refused_microphone_is_not_asked_for_when_the_devices_reopen() {
        let (errors, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut io = Asked::default();
        let mut audio =
            start_audio(ApmConfig::default(), None, false, &mut io, &errors).expect("a codec");
        let mut now = Instant::now();
        let mut reopen = |audio: &mut Audio, io: &mut Asked| {
            now += REOPEN_AFTER;
            assert!(audio.devices.failed(false, now));
            now += REOPEN_AFTER;
            audio.follow_devices(now, io, &errors);
        };
        assert!(!audio.devices.refuse_microphone(), "the first time is told");
        reopen(&mut audio, &mut io);
        assert!(audio.devices.refuse_microphone(), "and only the first");
        audio.devices.allow_microphone();
        reopen(&mut audio, &mut io);
        assert_eq!(io.0, [true, false, true]);
    }
}
