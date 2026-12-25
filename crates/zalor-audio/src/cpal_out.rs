//! The sound card as an [`Output`] (feature `cpal`).

use std::sync::Arc;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, FromSample, SampleFormat, SizedSample, Stream, SupportedStreamConfig};

use crate::player::{DeviceSlot, Feed, IdleTime, Output, OutputError};

const OPEN_TIMEOUT: Duration = Duration::from_secs(2);

fn dev_err(e: impl std::fmt::Display) -> OutputError {
    OutputError::Device(e.to_string())
}

/// Plays through the default output device with its default configuration, which it lets go of
/// after a second with nothing to play.
#[derive(Default)]
pub struct CpalOutput {
    stream: DeviceSlot<Stream>,
}

impl Output for CpalOutput {
    fn open(&mut self, feed: Arc<Feed>) -> Result<(), OutputError> {
        let host = cpal::default_host();
        // The speaker picked in Settings > Calls, or the default one when it is not plugged in.
        let wanted = crate::devices::current().output;
        let device = wanted
            .as_deref()
            .and_then(|w| {
                host.output_devices()
                    .ok()?
                    .find(|d| d.description().is_ok_and(|x| x.name() == w))
            })
            .or_else(|| host.default_output_device())
            .ok_or(OutputError::NoDevice)?;
        let cfg = device.default_output_config().map_err(dev_err)?;
        // The one before goes first: the thread watching it ends with it.
        self.stream.set(None);
        let (idle, told) = mpsc::channel();
        let heard = Arc::clone(&feed);
        let stream = match cfg.sample_format() {
            SampleFormat::F32 => build::<f32>(&device, &cfg, feed, idle),
            SampleFormat::I16 => build::<i16>(&device, &cfg, feed, idle),
            SampleFormat::I32 => build::<i32>(&device, &cfg, feed, idle),
            SampleFormat::U16 => build::<u16>(&device, &cfg, feed, idle),
            f => Err(OutputError::Device(format!(
                "unsupported output format {f}"
            ))),
        }?;
        stream.play().map_err(dev_err)?;
        self.stream.set(Some(stream));
        // The callback cannot drop its own stream. This thread sleeps until it reports that
        // there is nothing to play, and ends when the stream (and with it the sender) is gone.
        let slot = self.stream.clone();
        let spawned = std::thread::Builder::new()
            .name("zalor-audio-idle".into())
            .spawn(move || {
                while told.recv().is_ok() {
                    if slot.release_if_idle(&heard) {
                        break;
                    }
                }
            });
        if let Err(e) = spawned {
            log::warn!("voice playback: the device stays open: {e}");
        }
        Ok(())
    }

    fn close(&mut self) {
        self.stream.set(None);
    }

    fn holds_device(&self) -> bool {
        self.stream.is_held()
    }
}

fn build<T>(
    device: &Device,
    cfg: &SupportedStreamConfig,
    feed: Arc<Feed>,
    idle: Sender<()>,
) -> Result<Stream, OutputError>
where
    T: SizedSample + FromSample<f32>,
{
    let rate = cfg.sample_rate();
    let channels = usize::from(cfg.channels());
    let mut scratch: Vec<f32> = Vec::new();
    let failed = Arc::clone(&feed);
    let mut quiet = IdleTime::default();
    device
        .build_output_stream::<T, _, _>(
            cfg.config(),
            move |data: &mut [T], _| {
                scratch.resize(data.len(), 0.0);
                feed.fill(&mut scratch, rate, channels);
                if quiet.passed(feed.playing(), data.len() / channels.max(1), rate) {
                    idle.send(()).ok();
                }
                for (d, s) in data.iter_mut().zip(&scratch) {
                    *d = T::from_sample(*s);
                }
            },
            move |e| {
                log::warn!("voice playback: {e}");
                // The stream is dead (on Android, any headset plugged or unplugged).
                if matches!(
                    e.kind(),
                    cpal::ErrorKind::DeviceNotAvailable | cpal::ErrorKind::StreamInvalidated
                ) {
                    failed.lose_output();
                }
            },
            Some(OPEN_TIMEOUT),
        )
        .map_err(dev_err)
}

pub(crate) fn default_output() -> Option<(String, bool)> {
    use cpal::{DeviceType as D, InterfaceType as I};
    let about = cpal::default_host()
        .default_output_device()?
        .description()
        .ok()?;
    let private = matches!(
        about.device_type(),
        D::Headphones | D::Headset | D::Earpiece
    ) || about.interface_type() == I::Bluetooth;
    Some((about.name().to_owned(), private))
}

/// Names of the output devices of the default host (for a speaker picker).
pub(crate) fn output_devices() -> Vec<String> {
    cpal::default_host()
        .output_devices()
        .map(|d| {
            d.filter_map(|d| d.description().ok().map(|x| x.name().to_owned()))
                .collect()
        })
        .unwrap_or_default()
}
