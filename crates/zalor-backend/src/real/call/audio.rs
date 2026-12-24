//! The sound devices of a call.

use super::{
    ApmConfig, Audio, AudioProcessor, AudioReceiver, AudioSender, CallProblem, Duration,
    EncoderConfig, JitterConfig, PcmQueue, UnboundedSender,
};

/// Keeps the sound card open while alive.
pub trait AudioGuard: Send {}

impl<T: Send> AudioGuard for T {}

/// Opens capture and playback on the 16 kHz mono queues. Device errors go to `errors`.
pub trait AudioIo: Send + 'static {
    fn start(
        &mut self,
        mic: PcmQueue,
        speaker: PcmQueue,
        errors: UnboundedSender<String>,
    ) -> Box<dyn AudioGuard>;

    /// What the desktop does while the call's audio runs (stay awake, pause other players).
    /// Dropped with the call's audio, whichever way the call ends. Test devices have none.
    fn call_media(&mut self) -> Option<crate::call_media::CallMedia> {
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
    ) -> Box<dyn AudioGuard> {
        if let Some(open) = crate::platform_media::audio() {
            return open_platform_audio(open, mic, speaker, errors);
        }
        let _ = errors.send("this build has no audio support (feature call-audio)".to_owned());
        Box::new(())
    }
}

#[cfg(feature = "call-audio")]
impl AudioIo for CpalIo {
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
    ) -> Box<dyn AudioGuard> {
        if let Some(open) = crate::platform_media::audio() {
            return open_platform_audio(open, mic, speaker, errors);
        }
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
) -> Box<dyn AudioGuard> {
    Box::new(open(
        mic,
        speaker,
        Box::new(move |e| {
            let _ = errors.send(e);
        }),
    ))
}

/// How the errors of a sound card or camera that does not open begin; those get a dialog, the
/// others (stream errors during the call) a toast.
pub(super) const AUDIO_OPEN_FAILED: &str = "cannot open the audio devices";

pub(super) const CAMERA_OPEN_FAILED: &str = "cannot open the camera";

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
    let device = io.start(mic.clone(), speaker.clone(), errors.clone());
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
    })
}
