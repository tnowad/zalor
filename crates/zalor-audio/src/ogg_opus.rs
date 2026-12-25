//! Opus in Ogg (`.opus`, `.ogg`): the `ogg` crate (BSD-3-Clause) splits the pages into packets
//! and `opus-pure` (BSD-3-Clause, the call codec) decodes them at 48 kHz.

use std::io::Cursor;

use opus_pure::OpusDecoder;

use crate::decode::{DecodeError, MAX_PCM_SAMPLES, Pcm};
use crate::format::Format;

/// Opus always decodes at 48 kHz here.
const RATE: u32 = 48_000;
/// The longest Opus packet: 120 ms.
const MAX_FRAME: usize = 5760;

/// What `OpusHead` says.
struct Head {
    channels: usize,
    /// Samples (at 48 kHz) to drop from the start.
    pre_skip: usize,
    /// Output gain in Q7.8 dB.
    gain_q8: i16,
}

fn head(packet: &[u8]) -> Result<Head, DecodeError> {
    if packet.len() < 19 || &packet[..8] != b"OpusHead" {
        // Ogg Vorbis and others.
        return Err(DecodeError::Unsupported(Format::Ogg));
    }
    let channels = usize::from(packet[9]);
    // Mapping family 0 is mono or stereo; anything else is surround.
    if !(1..=2).contains(&channels) || packet[18] != 0 {
        return Err(DecodeError::Unsupported(Format::Ogg));
    }
    Ok(Head {
        channels,
        pre_skip: usize::from(u16::from_le_bytes([packet[10], packet[11]])),
        gain_q8: i16::from_le_bytes([packet[16], packet[17]]),
    })
}

pub fn decode(bytes: &[u8]) -> Result<Pcm, DecodeError> {
    let mut reader = ogg::PacketReader::new(Cursor::new(bytes));
    let first = reader
        .read_packet()
        .map_err(|_| DecodeError::Damaged("bad Ogg page"))?
        .ok_or(DecodeError::Damaged("empty Ogg file"))?;
    let head = head(&first.data)?;
    let mut decoder = OpusDecoder::new(RATE.cast_signed(), head.channels)
        .map_err(|_| DecodeError::Damaged("bad Opus header"))?;
    let mut pcm = vec![0_i16; MAX_FRAME * head.channels];
    let mut samples: Vec<f32> = Vec::new();
    let mut packet_no = 1;
    while let Ok(Some(packet)) = reader.read_packet() {
        packet_no += 1;
        // The second packet is OpusTags.
        if packet_no == 2 && packet.data.starts_with(b"OpusTags") {
            continue;
        }
        let Ok(n) = decoder.decode_s16(&packet.data, MAX_FRAME, &mut pcm) else {
            continue;
        };
        samples.extend(
            pcm[..n * head.channels]
                .iter()
                .map(|s| f32::from(*s) / 32768.0),
        );
        if samples.len() > MAX_PCM_SAMPLES {
            return Err(DecodeError::Unsupported(Format::Ogg));
        }
    }
    let skip = (head.pre_skip * head.channels).min(samples.len());
    samples.drain(..skip);
    if head.gain_q8 != 0 {
        let gain = 10_f32.powf(f32::from(head.gain_q8) / 256.0 / 20.0);
        for s in &mut samples {
            *s = (*s * gain).clamp(-1.0, 1.0);
        }
    }
    if samples.is_empty() {
        return Err(DecodeError::Damaged("no Opus packets"));
    }
    Ok(Pcm {
        rate: RATE,
        channels: u16::try_from(head.channels).unwrap_or(1),
        samples,
    })
}
