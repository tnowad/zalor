//! The sound card as an [`Output`] (feature `cpal`).

use std::sync::Arc;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, FromSample, SampleFormat, SizedSample, Stream, SupportedStreamConfig};

use crate::player::{Feed, Output, OutputError};

const OPEN_TIMEOUT: Duration = Duration::from_secs(2);

fn dev_err(e: impl std::fmt::Display) -> OutputError {
    OutputError::Device(e.to_string())
}

/// Plays through the default output device with its default configuration.
#[derive(Default)]
pub struct CpalOutput {
    stream: Option<Stream>,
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
        let stream = match cfg.sample_format() {
            SampleFormat::F32 => build::<f32>(&device, &cfg, feed),
            SampleFormat::I16 => build::<i16>(&device, &cfg, feed),
            SampleFormat::I32 => build::<i32>(&device, &cfg, feed),
            SampleFormat::U16 => build::<u16>(&device, &cfg, feed),
            f => Err(OutputError::Device(format!(
                "unsupported output format {f}"
            ))),
        }?;
        stream.play().map_err(dev_err)?;
        self.stream = Some(stream);
        Ok(())
    }

    fn close(&mut self) {
        self.stream = None;
    }
}

fn build<T>(
    device: &Device,
    cfg: &SupportedStreamConfig,
    feed: Arc<Feed>,
) -> Result<Stream, OutputError>
where
    T: SizedSample + FromSample<f32>,
{
    let rate = cfg.sample_rate();
    let channels = usize::from(cfg.channels());
    let mut scratch: Vec<f32> = Vec::new();
    let failed = Arc::clone(&feed);
    device
        .build_output_stream::<T, _, _>(
            cfg.config(),
            move |data: &mut [T], _| {
                scratch.resize(data.len(), 0.0);
                feed.fill(&mut scratch, rate, channels);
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
