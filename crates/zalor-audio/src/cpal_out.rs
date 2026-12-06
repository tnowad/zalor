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
        let device = cpal::default_host()
            .default_output_device()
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
            |e| log::warn!("voice playback: {e}"),
            Some(OPEN_TIMEOUT),
        )
        .map_err(dev_err)
}
