//! AAC-LC (symphonia's decoder, MPL-2.0) from ADTS files and MP4/M4A containers (`mp4` crate,
//! MIT), and a decoder for raw AAC frames the video player reuses.
//!
//! Not supported: HE-AAC (SBR), AAC Main/LTP and more than two channels. They come back as
//! [`DecodeError::Unsupported`] so the app opens the file with the system's player.

use std::io::Cursor;

use symphonia_codec_aac::{AacDecoder, AdtsReader};
use symphonia_core::codecs::CodecParameters;
use symphonia_core::codecs::audio::well_known::CODEC_ID_AAC;
use symphonia_core::codecs::audio::{AudioCodecParameters, AudioDecoder, AudioDecoderOptions};
use symphonia_core::formats::prelude::*;
use symphonia_core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia_core::units::{Duration, Timestamp};

use crate::decode::{DecodeError, MAX_PCM_SAMPLES, Pcm};
use crate::format::Format;

/// Frames of one AAC-LC access unit.
const FRAME_SAMPLES: u64 = 1024;

/// An AAC-LC decoder fed one raw frame (no ADTS header) at a time.
pub struct AacFrameDecoder {
    inner: AacDecoder,
    rate: u32,
    channels: u16,
}

impl std::fmt::Debug for AacFrameDecoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AacFrameDecoder")
            .field("rate", &self.rate)
            .field("channels", &self.channels)
            .finish_non_exhaustive()
    }
}

impl AacFrameDecoder {
    /// From an MPEG-4 `AudioSpecificConfig` (the MP4 `esds` decoder-specific info).
    pub fn from_config(asc: &[u8]) -> Result<Self, DecodeError> {
        let mut params = AudioCodecParameters::new();
        params
            .for_codec(CODEC_ID_AAC)
            .with_extra_data(asc.to_vec().into_boxed_slice());
        Self::new(&params)
    }

    fn new(params: &AudioCodecParameters) -> Result<Self, DecodeError> {
        let inner = AacDecoder::try_new(params, &AudioDecoderOptions::default())
            .map_err(|_| DecodeError::Unsupported(Format::Aac))?;
        let out = inner.codec_params();
        let rate = out.sample_rate.unwrap_or(0);
        let channels = out
            .channels
            .as_ref()
            .and_then(|c| u16::try_from(c.count()).ok())
            .unwrap_or(0);
        if rate == 0 || channels == 0 {
            return Err(DecodeError::Unsupported(Format::Aac));
        }
        Ok(Self {
            inner,
            rate,
            channels,
        })
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    pub fn channels(&self) -> u16 {
        self.channels
    }

    /// Decodes one frame and appends its interleaved samples to `out`. A frame that fails to
    /// decode appends nothing (the stream goes on with the next one).
    pub fn decode(&mut self, frame: &[u8], out: &mut Vec<f32>) -> Result<(), DecodeError> {
        let packet = Packet::new(
            0,
            Timestamp::new(0),
            Duration::new(FRAME_SAMPLES),
            frame.to_vec(),
        );
        let buf = self
            .inner
            .decode(&packet)
            .map_err(|_| DecodeError::Damaged("bad AAC frame"))?;
        let mut tmp: Vec<f32> = Vec::new();
        buf.copy_to_vec_interleaved(&mut tmp);
        out.extend_from_slice(&tmp);
        Ok(())
    }
}

/// An AAC file in ADTS frames.
pub fn adts(bytes: &[u8]) -> Result<Pcm, DecodeError> {
    let source = MediaSourceStream::new(
        Box::new(Cursor::new(bytes.to_vec())),
        MediaSourceStreamOptions::default(),
    );
    let mut reader = AdtsReader::try_new(source, FormatOptions::default())
        .map_err(|_| DecodeError::Damaged("bad ADTS header"))?;
    let params = match reader
        .tracks()
        .first()
        .and_then(|t| t.codec_params.as_ref())
    {
        Some(CodecParameters::Audio(p)) => p.clone(),
        _ => return Err(DecodeError::Damaged("no AAC track")),
    };
    let mut decoder = AacFrameDecoder::new(&params)?;
    let mut samples = Vec::new();
    // A damaged frame is skipped; a stream that never decodes is an error below.
    while let Ok(Some(packet)) = reader.next_packet() {
        let _ = decoder.decode(&packet.data, &mut samples);
        if samples.len() > MAX_PCM_SAMPLES {
            return Err(DecodeError::Unsupported(Format::Aac));
        }
    }
    finish(decoder.rate, decoder.channels, samples)
}

fn finish(rate: u32, channels: u16, samples: Vec<f32>) -> Result<Pcm, DecodeError> {
    if samples.is_empty() {
        return Err(DecodeError::Damaged("no AAC frames"));
    }
    Ok(Pcm {
        rate,
        channels,
        samples,
    })
}

/// The `AudioSpecificConfig` of an MP4 AAC track, rebuilt from the `esds` fields the `mp4` crate
/// parses (object type, frequency index and channel configuration; 2 bytes).
pub fn audio_specific_config(track: &mp4::Mp4Track) -> Result<[u8; 2], DecodeError> {
    let profile = track
        .audio_profile()
        .map_err(|_| DecodeError::Damaged("no AAC description in the MP4"))?
        as u8;
    let freq = track
        .sample_freq_index()
        .map_err(|_| DecodeError::Damaged("no AAC description in the MP4"))? as u8;
    let chan = track
        .channel_config()
        .map_err(|_| DecodeError::Damaged("no AAC description in the MP4"))? as u8;
    Ok([
        (profile << 3) | (freq >> 1),
        ((freq & 1) << 7) | (chan << 3),
    ])
}

/// The first AAC audio track of an MP4/M4A file.
pub fn m4a(bytes: &[u8]) -> Result<Pcm, DecodeError> {
    let size = bytes.len() as u64;
    // What the reader trusts is checked first.
    let steps = crate::mp4_guard::check_mp4(&mut Cursor::new(bytes), size)
        .map_err(|_| DecodeError::Damaged("bad MP4 file"))?;
    // Every sample is read here, one after the other.
    if steps > crate::mp4_guard::MAX_STEPS_AT_ONCE {
        return Err(DecodeError::Damaged("sample tables too slow to read"));
    }
    let mut mp4 = mp4::Mp4Reader::read_header(Cursor::new(bytes), size)
        .map_err(|_| DecodeError::Damaged("bad MP4 header"))?;
    let track_id = mp4
        .tracks()
        .values()
        .filter(|t| matches!(t.media_type(), Ok(mp4::MediaType::AAC)))
        .map(mp4::Mp4Track::track_id)
        .min()
        .ok_or(DecodeError::Unsupported(Format::Mp4))?;
    let asc = {
        let track = &mp4.tracks()[&track_id];
        audio_specific_config(track)?
    };
    let mut decoder = AacFrameDecoder::from_config(&asc)?;
    let count = mp4.sample_count(track_id).unwrap_or(0);
    let mut samples = Vec::new();
    for id in 1..=count {
        match mp4.read_sample(track_id, id) {
            Ok(Some(sample)) => {
                let _ = decoder.decode(&sample.bytes, &mut samples);
            }
            Ok(None) => {}
            Err(_) => break,
        }
        if samples.len() > MAX_PCM_SAMPLES {
            return Err(DecodeError::Unsupported(Format::Mp4));
        }
    }
    finish(decoder.rate, decoder.channels, samples)
}
