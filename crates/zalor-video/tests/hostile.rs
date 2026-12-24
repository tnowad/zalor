//! Videos from somebody else: damaged and lying files must be refused, never crash the app or
//! run away with memory. Numbers of the fixture are replaced by edge values, then seeded random
//! damage follows.

use zalor_video::Clip;
use zalor_video::testing::{BFRAMES_MP4, TempClip};

fn play(data: &[u8]) {
    let file = TempClip::new(data);
    let Ok(mut clip) = Clip::open(file.path()) else {
        return;
    };
    for i in 0..clip.video_times.len().min(4) {
        let _ = clip.video_sample(i, true);
        let _ = clip.audio_sample(i);
    }
    let _ = clip.video_times.key_before(clip.info.duration_ms);
    let _ = clip.video_times.reorder_depth();
}

#[test]
fn damaged_videos() {
    let seed = BFRAMES_MP4;
    assert!(Clip::open(TempClip::new(seed).path()).is_ok());
    let trace = std::env::var_os("ZALOR_FUZZ_TRACE").is_some();
    // Only the tables matter, not the pictures: every second byte outside the media data.
    let moov = seed.windows(4).position(|w| w == b"moov").unwrap() - 4;
    for at in (moov..seed.len() - 3).step_by(2) {
        for v in [0, 1, 0x7fff_ffff, u32::MAX] {
            let mut data = seed.to_vec();
            data[at..at + 4].copy_from_slice(&v.to_be_bytes());
            if trace {
                eprintln!("at {at} = {v:#x}");
            }
            play(&data);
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
            let at = moov + next(data.len() - moov);
            data[at] = next(256) as u8;
        }
        if round % 3 == 0 {
            data.truncate(next(data.len()) + 1);
        }
        if trace {
            eprintln!("random round {round}");
        }
        play(&data);
    }
}
