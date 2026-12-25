//! The per-frame steps of a call's audio.

use std::collections::VecDeque;
use std::time::Instant;

use crate::codec::{AudioError, Decoder, Encoder, EncoderConfig, FRAME_SAMPLES, Frame};
use crate::jitter::{JitterBuffer, JitterConfig, JitterStats, Playout};

/// Microphone frames -> Opus packets.
#[derive(Debug)]
pub struct AudioSender {
    encoder: Encoder,
    muted: bool,
}

impl AudioSender {
    pub fn new(cfg: EncoderConfig) -> Result<Self, AudioError> {
        Ok(Self {
            encoder: Encoder::new(cfg)?,
            muted: false,
        })
    }

    /// Muted, the sender keeps sending: silence, as the native engine does
    /// (the peer learns the mute from the `conf` signal).
    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
    }

    pub fn is_muted(&self) -> bool {
        self.muted
    }

    /// Bitrate and FEC from the next frame on (the stream goes on).
    pub fn reconfigure(&mut self, cfg: EncoderConfig) {
        self.encoder.reconfigure(cfg);
    }

    /// Encode one 20 ms frame; send the result with
    /// `zalo_call::relay::RelaySession::send_audio`.
    pub fn encode(&mut self, pcm: &Frame) -> Result<Vec<u8>, AudioError> {
        if self.muted {
            return self.encoder.encode(&[0; FRAME_SAMPLES]);
        }
        self.encoder.encode(pcm)
    }
}

/// Received Opus packets -> one 20 ms frame per playout tick.
#[derive(Debug)]
pub struct AudioReceiver {
    jitter: JitterBuffer,
    decoder: Decoder,
    /// Decoded samples past the frame (packets longer than 20 ms).
    carry: VecDeque<i16>,
    speaker_off: bool,
    decode_errors: u64,
}

impl AudioReceiver {
    pub fn new(cfg: JitterConfig) -> Result<Self, AudioError> {
        Ok(Self {
            jitter: JitterBuffer::new(cfg),
            decoder: Decoder::new()?,
            carry: VecDeque::new(),
            speaker_off: false,
            decode_errors: 0,
        })
    }

    /// How long sound is held to smooth out the network.
    pub fn target_ms(&self) -> u32 {
        self.jitter.target_frames() * 20
    }

    pub fn stats(&self) -> JitterStats {
        self.jitter.stats()
    }

    pub fn decode_errors(&self) -> u64 {
        self.decode_errors
    }

    /// Speaker off: keep decoding (so the stream stays in step) but play
    /// silence.
    pub fn set_speaker_off(&mut self, off: bool) {
        self.speaker_off = off;
    }

    /// A packet from `zalo_call::relay::RelayEvent::Audio` (`index`, `payload`).
    pub fn push(&mut self, index: u32, payload: Vec<u8>, now: Instant) {
        self.jitter.push(index, payload, now);
    }

    /// The next 20 ms to play.
    pub fn pull(&mut self) -> Frame {
        let mut frame = [0i16; FRAME_SAMPLES];
        if self.carry.len() < FRAME_SAMPLES {
            let decoded = match self.jitter.pull() {
                Playout::Packet(p) => self.decoder.decode(&p).map(<[i16]>::to_vec),
                Playout::Fec(next) => self.decoder.decode_fec(&next).map(<[i16]>::to_vec),
                Playout::Conceal => self.decoder.conceal().map(<[i16]>::to_vec),
                Playout::Silence => Ok(Vec::new()),
            };
            match decoded {
                Ok(pcm) => self.carry.extend(pcm),
                Err(_) => self.decode_errors += 1,
            }
        }
        let n = self.carry.len().min(FRAME_SAMPLES);
        for (d, s) in frame.iter_mut().zip(self.carry.drain(..n)) {
            *d = s;
        }
        if self.speaker_off {
            frame = [0; FRAME_SAMPLES];
        }
        frame
    }
}
