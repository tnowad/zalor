//! The microphone as a [`Capture`] source (feature `cpal`). On Linux cpal goes through `ALSA`,
//! which `PipeWire` serves, as the calls do.

use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, FromSample, SampleFormat, SizedSample, Stream};

use crate::record::{Capture, RecordError, Recorder, Source, classify_device_error};

const OPEN_TIMEOUT: Duration = Duration::from_secs(2);

fn dev_err(e: impl std::fmt::Display) -> RecordError {
    classify_device_error(&e.to_string())
}

fn name(d: &Device) -> Option<String> {
    d.description().ok().map(|x| x.name().to_owned())
}

/// Names of the input devices of the default host (for a microphone picker).
pub(crate) fn input_devices() -> Vec<String> {
    cpal::default_host()
        .input_devices()
        .map(|d| d.filter_map(|d| name(&d)).collect())
        .unwrap_or_default()
}

/// Opens the input device called `device` (`None`: the default one) with its default
/// configuration and starts capturing.
pub(crate) fn start(device: Option<&str>) -> Result<Recorder, RecordError> {
    let host = cpal::default_host();
    // A device that is no longer plugged in falls back to the default one.
    let picked = device.and_then(|want| {
        host.input_devices()
            .ok()?
            .find(|d| name(d).as_deref() == Some(want))
    });
    let kind = if picked.is_some() {
        "picked input"
    } else {
        "default input"
    };
    let dev = picked
        .or_else(|| host.default_input_device())
        .ok_or(RecordError::NoDevice)?;
    let cfg = dev.default_input_config().map_err(dev_err)?;
    let channels = usize::from(cfg.channels());
    let capture = Capture::new(cfg.sample_rate()).from_source(Source {
        kind,
        format: match cfg.sample_format() {
            SampleFormat::F32 => "f32",
            SampleFormat::I16 => "i16",
            SampleFormat::I32 => "i32",
            SampleFormat::U16 => "u16",
            _ => "other",
        },
        channels,
    });
    let stream = match cfg.sample_format() {
        SampleFormat::F32 => build::<f32>(&dev, &cfg.config(), channels, &capture),
        SampleFormat::I16 => build::<i16>(&dev, &cfg.config(), channels, &capture),
        SampleFormat::I32 => build::<i32>(&dev, &cfg.config(), channels, &capture),
        SampleFormat::U16 => build::<u16>(&dev, &cfg.config(), channels, &capture),
        f => Err(RecordError::Device(format!("unsupported input format {f}"))),
    }?;
    stream.play().map_err(dev_err)?;
    Ok(Recorder::new(capture, Box::new(stream)))
}

fn build<T>(
    device: &Device,
    cfg: &cpal::StreamConfig,
    channels: usize,
    capture: &Capture,
) -> Result<Stream, RecordError>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let (data, failed) = (capture.clone(), capture.clone());
    let mut scratch: Vec<f32> = Vec::new();
    device
        .build_input_stream::<T, _, _>(
            *cfg,
            move |buf: &[T], _| {
                scratch.clear();
                scratch.extend(buf.iter().map(|s| s.to_sample::<f32>()));
                data.push(&scratch, channels);
            },
            move |e| failed.fail(e.to_string()),
            Some(OPEN_TIMEOUT),
        )
        .map_err(dev_err)
}
