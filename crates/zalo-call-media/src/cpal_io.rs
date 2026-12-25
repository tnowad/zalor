//! Capture and playback through cpal (feature `cpal`).
//!
//! [`CpalAudio::start`] opens the input and output devices with their default
//! configuration and runs [`CaptureConverter`] / [`PlaybackConverter`] in the
//! callbacks, so the call loop only sees the 16 kHz mono [`PcmQueue`]s.
//! Dropping the [`CpalAudio`] stops both streams. Echo cancellation and noise
//! suppression are not done here.

use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, FromSample, SampleFormat, SizedSample, Stream, SupportedStreamConfig};

use crate::codec::AudioError;
use crate::device::{CaptureConverter, PlaybackConverter};
use crate::queue::PcmQueue;

const OPEN_TIMEOUT: Duration = Duration::from_secs(2);

fn dev_err(e: impl std::fmt::Display) -> AudioError {
    AudioError::Device(e.to_string())
}

/// Whether a stream error ends the stream. Glitches and a route the system moved by itself
/// leave it running, and must not make the call reopen the devices.
fn broke(e: &cpal::Error) -> bool {
    use cpal::ErrorKind as K;
    !matches!(e.kind(), K::Xrun | K::DeviceChanged | K::RealtimeDenied)
}

/// Device names, as cpal describes them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceChoice {
    /// `None`: the default input.
    pub input: Option<String>,
    /// `None`: the default output.
    pub output: Option<String>,
}

fn name(d: &Device) -> Option<String> {
    d.description().ok().map(|x| x.name().to_owned())
}

/// Input and output device names of the default host.
pub fn list_devices() -> Result<(Vec<String>, Vec<String>), AudioError> {
    let host = cpal::default_host();
    let inputs = host
        .input_devices()
        .map_err(dev_err)?
        .filter_map(|d| name(&d))
        .collect();
    let outputs = host
        .output_devices()
        .map_err(dev_err)?
        .filter_map(|d| name(&d))
        .collect();
    Ok((inputs, outputs))
}

/// Running capture and playback streams.
pub struct CpalAudio {
    _input: Stream,
    _output: Stream,
}

impl std::fmt::Debug for CpalAudio {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CpalAudio { .. }")
    }
}

impl CpalAudio {
    /// Open the devices and start. `on_error` gets stream errors (a device
    /// unplugged, ...) from the audio threads.
    pub fn start(
        mic: PcmQueue,
        speaker: PcmQueue,
        choice: &DeviceChoice,
        on_error: impl Fn(AudioError) + Send + Clone + 'static,
    ) -> Result<Self, AudioError> {
        let host = cpal::default_host();
        let input = pick(
            choice.input.as_deref(),
            host.default_input_device(),
            host.input_devices().map_err(dev_err)?,
        )
        .ok_or(AudioError::NoDevice("input"))?;
        let output = pick(
            choice.output.as_deref(),
            host.default_output_device(),
            host.output_devices().map_err(dev_err)?,
        )
        .ok_or(AudioError::NoDevice("output"))?;
        // Playback first: the echo path is primed before the microphone runs.
        let out_cfg = output.default_output_config().map_err(dev_err)?;
        let out_stream = build_output(&output, &out_cfg, speaker, on_error.clone())?;
        out_stream.play().map_err(dev_err)?;
        let in_cfg = input.default_input_config().map_err(dev_err)?;
        let in_stream = build_input(&input, &in_cfg, mic, on_error)?;
        in_stream.play().map_err(dev_err)?;
        Ok(Self {
            _input: in_stream,
            _output: out_stream,
        })
    }
}

fn pick(
    want: Option<&str>,
    default: Option<Device>,
    mut all: impl Iterator<Item = Device>,
) -> Option<Device> {
    // A saved device that is not plugged in any more falls back to the default one.
    want.and_then(|w| all.find(|d| name(d).as_deref() == Some(w)))
        .or(default)
}

fn build_input(
    device: &Device,
    cfg: &SupportedStreamConfig,
    queue: PcmQueue,
    on_error: impl Fn(AudioError) + Send + 'static,
) -> Result<Stream, AudioError> {
    fn typed<T>(
        device: &Device,
        cfg: &SupportedStreamConfig,
        queue: PcmQueue,
        on_error: impl Fn(AudioError) + Send + 'static,
    ) -> Result<Stream, AudioError>
    where
        T: SizedSample,
        f32: FromSample<T>,
    {
        let mut conv = CaptureConverter::new(cfg.sample_rate(), usize::from(cfg.channels()));
        let mut scratch: Vec<f32> = Vec::new();
        device
            .build_input_stream::<T, _, _>(
                cfg.config(),
                move |data: &[T], _| {
                    scratch.clear();
                    scratch.extend(data.iter().map(|s| s.to_sample::<f32>()));
                    conv.process(&scratch, &queue);
                },
                move |e| {
                    if broke(&e) {
                        on_error(dev_err(e));
                    }
                },
                Some(OPEN_TIMEOUT),
            )
            .map_err(dev_err)
    }
    match cfg.sample_format() {
        SampleFormat::F32 => typed::<f32>(device, cfg, queue, on_error),
        SampleFormat::I16 => typed::<i16>(device, cfg, queue, on_error),
        SampleFormat::I32 => typed::<i32>(device, cfg, queue, on_error),
        SampleFormat::U16 => typed::<u16>(device, cfg, queue, on_error),
        f => Err(AudioError::Device(format!("unsupported input format {f}"))),
    }
}

fn build_output(
    device: &Device,
    cfg: &SupportedStreamConfig,
    queue: PcmQueue,
    on_error: impl Fn(AudioError) + Send + 'static,
) -> Result<Stream, AudioError> {
    fn typed<T>(
        device: &Device,
        cfg: &SupportedStreamConfig,
        queue: PcmQueue,
        on_error: impl Fn(AudioError) + Send + 'static,
    ) -> Result<Stream, AudioError>
    where
        T: SizedSample + FromSample<f32>,
    {
        let mut conv = PlaybackConverter::new(cfg.sample_rate(), usize::from(cfg.channels()));
        let mut scratch: Vec<f32> = Vec::new();
        device
            .build_output_stream::<T, _, _>(
                cfg.config(),
                move |data: &mut [T], _| {
                    scratch.clear();
                    scratch.resize(data.len(), 0.0);
                    conv.fill(&mut scratch, &queue);
                    for (d, s) in data.iter_mut().zip(&scratch) {
                        *d = T::from_sample(*s);
                    }
                },
                move |e| {
                    // The system moved the stream to another output (macOS): it runs on,
                    // but the app has to know.
                    if e.kind() == cpal::ErrorKind::DeviceChanged {
                        on_error(AudioError::Device("the output moved".into()));
                    } else if broke(&e) {
                        on_error(dev_err(e));
                    }
                },
                Some(OPEN_TIMEOUT),
            )
            .map_err(dev_err)
    }
    match cfg.sample_format() {
        SampleFormat::F32 => typed::<f32>(device, cfg, queue, on_error),
        SampleFormat::I16 => typed::<i16>(device, cfg, queue, on_error),
        SampleFormat::I32 => typed::<i32>(device, cfg, queue, on_error),
        SampleFormat::U16 => typed::<u16>(device, cfg, queue, on_error),
        f => Err(AudioError::Device(format!("unsupported output format {f}"))),
    }
}
