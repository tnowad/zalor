//! Opus at the call format: 16 kHz, mono, 20 ms.

use opus_pure::{Application, MAX_PACKET_BYTES, OpusDecoder, OpusEncoder};

/// The call's sample rate (`opus/16000/1`).
pub const SAMPLE_RATE: u32 = 16_000;
pub const CHANNELS: usize = 1;
pub const FRAME_MS: u32 = 20;
/// Samples in one 20 ms frame (the RTP timestamp step).
pub const FRAME_SAMPLES: usize = 320;
/// Largest decode: 120 ms, the longest Opus packet.
const MAX_DECODE_SAMPLES: usize = 1920;

/// One 20 ms frame of 16 kHz mono PCM.
pub type Frame = [i16; FRAME_SAMPLES];

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AudioError {
    #[error("opus: {0}")]
    Codec(String),
    #[error("audio device: {0}")]
    Device(String),
    #[error("no {0} device")]
    NoDevice(&'static str),
}

impl From<opus_pure::Error> for AudioError {
    fn from(e: opus_pure::Error) -> Self {
        Self::Codec(e.to_string())
    }
}

/// Encoder settings. The defaults are the native engine's 1-1 settings
/// (`audio-io.py`: 32 kb/s, complexity 10, in-band FEC for 5 % loss).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncoderConfig {
    pub bitrate_bps: i32,
    pub complexity: i32,
    /// In-band FEC (`zrtc_config.audioFecInband`).
    pub fec: bool,
    /// Expected loss, which sizes the FEC.
    pub loss_percent: i32,
}

impl Default for EncoderConfig {
    fn default() -> Self {
        Self {
            bitrate_bps: 32_000,
            complexity: 10,
            fec: true,
            loss_percent: 5,
        }
    }
}

/// Opus encoder for 20 ms frames.
pub struct Encoder {
    inner: OpusEncoder,
    buf: Vec<u8>,
}

impl std::fmt::Debug for Encoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Encoder { .. }")
    }
}

impl Encoder {
    pub fn new(cfg: EncoderConfig) -> Result<Self, AudioError> {
        let mut inner = OpusEncoder::new(SAMPLE_RATE.cast_signed(), CHANNELS, Application::Voip)?;
        inner.bitrate_bps = cfg.bitrate_bps;
        inner.complexity = cfg.complexity;
        inner.use_inband_fec = cfg.fec;
        inner.packet_loss_perc = if cfg.fec { cfg.loss_percent } else { 0 };
        Ok(Self {
            inner,
            buf: vec![0; MAX_PACKET_BYTES],
        })
    }

    /// Changes bitrate and FEC without starting the codec over.
    pub fn reconfigure(&mut self, cfg: EncoderConfig) {
        self.inner.bitrate_bps = cfg.bitrate_bps;
        self.inner.complexity = cfg.complexity;
        self.inner.use_inband_fec = cfg.fec;
        self.inner.packet_loss_perc = if cfg.fec { cfg.loss_percent } else { 0 };
    }

    /// Encode one frame into one Opus packet.
    pub fn encode(&mut self, pcm: &Frame) -> Result<Vec<u8>, AudioError> {
        let n = self.inner.encode_s16(pcm, FRAME_SAMPLES, &mut self.buf)?;
        Ok(self.buf[..n].to_vec())
    }
}

/// Opus decoder producing 16 kHz mono.
pub struct Decoder {
    inner: OpusDecoder,
    buf: Vec<i16>,
}

impl std::fmt::Debug for Decoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Decoder { .. }")
    }
}

impl Decoder {
    pub fn new() -> Result<Self, AudioError> {
        Ok(Self {
            inner: OpusDecoder::new(SAMPLE_RATE.cast_signed(), CHANNELS)?,
            buf: vec![0; MAX_DECODE_SAMPLES],
        })
    }

    /// Decode a packet (it may hold more than 20 ms).
    pub fn decode(&mut self, packet: &[u8]) -> Result<&[i16], AudioError> {
        let n = self
            .inner
            .decode_s16(packet, MAX_DECODE_SAMPLES, &mut self.buf)?;
        Ok(&self.buf[..n])
    }

    /// Recover the lost frame before `next` from `next`'s in-band FEC
    /// (concealment when it carries none).
    pub fn decode_fec(&mut self, next: &[u8]) -> Result<&[i16], AudioError> {
        let n = self
            .inner
            .decode_fec_s16(next, FRAME_SAMPLES, &mut self.buf)?;
        Ok(&self.buf[..n])
    }

    /// Packet-loss concealment for one frame.
    pub fn conceal(&mut self) -> Result<&[i16], AudioError> {
        let n = self.inner.decode_s16(&[], FRAME_SAMPLES, &mut self.buf)?;
        Ok(&self.buf[..n])
    }
}
