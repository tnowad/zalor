//! Audio from somebody else: damaged and lying files must be refused, never crash the app or
//! run away with memory. Every four bytes of the fixtures are replaced by edge values, then
//! seeded random damage follows.

const M4A: &[u8] = include_bytes!("fixtures/tone.m4a");
const AAC: &[u8] = include_bytes!("fixtures/tone.aac");

fn each_mutation(name: &str, seed: &[u8], f: impl Fn(&[u8])) {
    let size = u32::try_from(seed.len()).unwrap();
    let probe = std::env::var_os("ZALOR_FUZZ_TRACE").is_some();
    for at in (0..seed.len().saturating_sub(3)).step_by(2) {
        for v in [0, 1, size, 0x7fff_ffff, u32::MAX] {
            let mut data = seed.to_vec();
            data[at..at + 4].copy_from_slice(&v.to_be_bytes());
            if probe {
                eprintln!("{name} at {at} = {v:#x}");
            }
            f(&data);
        }
    }
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move |n: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        usize::try_from(x % n as u64).unwrap()
    };
    for round in 0..1000 {
        let mut data = seed.to_vec();
        for _ in 0..=next(6) {
            let at = next(data.len());
            data[at] = next(256) as u8;
        }
        if round % 3 == 0 {
            data.truncate(next(data.len()) + 1);
        }
        if probe {
            eprintln!("{name} random round {round}");
        }
        f(&data);
    }
}

fn wav() -> Vec<u8> {
    let mut b = b"RIFF\x64\0\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0".to_vec();
    b.extend_from_slice(b"\x40\x1f\0\0\0\x7d\0\0\x04\0\x10\0data\x40\0\0\0");
    b.extend_from_slice(&[7; 64]);
    b
}

fn ogg_opus() -> Vec<u8> {
    use ogg::{PacketWriteEndInfo, PacketWriter};
    let mut out = Vec::new();
    {
        let mut w = PacketWriter::new(&mut out);
        let head = b"OpusHead\x01\x01\x38\x01\x80\xbb\0\0\0\0\0".to_vec();
        w.write_packet(head, 7, PacketWriteEndInfo::EndPage, 0)
            .unwrap();
        w.write_packet(
            b"OpusTags\0\0\0\0\0\0\0\0".to_vec(),
            7,
            PacketWriteEndInfo::EndPage,
            0,
        )
        .unwrap();
        // 20 ms packets of silence.
        for i in 1..=4u64 {
            w.write_packet(
                vec![0xf8, 0xff, 0xfe],
                7,
                PacketWriteEndInfo::EndPage,
                i * 960,
            )
            .unwrap();
        }
    }
    out
}

fn mp3() -> Vec<u8> {
    let mut b = Vec::new();
    for _ in 0..4 {
        b.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
        b.extend_from_slice(&[0; 413]);
    }
    b
}

#[test]
fn damaged_wav_ogg_and_mp3() {
    for (name, seed) in [("wav", wav()), ("ogg", ogg_opus()), ("mp3", mp3())] {
        assert!(zalor_audio::decode(&seed).is_ok(), "{name}");
        each_mutation(name, &seed, |data| {
            let _ = zalor_audio::decode(data);
        });
    }
}

/// Days of audio in a few megabytes are refused instead of being decoded into memory.
#[test]
fn a_very_long_recording_is_not_decoded_into_memory() {
    // MPEG-2.5 layer III at 8 kbps and 8 kHz: 72 bytes are 576 samples.
    let mut frame = vec![0xFF, 0xE3, 0x18, 0xC0];
    frame.resize(72, 0);
    let long = frame.repeat(180_000);
    assert!(matches!(
        zalor_audio::decode(&long),
        Err(zalor_audio::DecodeError::Unsupported(_))
    ));
}

#[test]
fn damaged_m4a_and_aac() {
    for (name, seed) in [("m4a", M4A), ("aac", AAC)] {
        each_mutation(name, seed, |data| {
            let _ = zalor_audio::decode(data);
        });
    }
}
