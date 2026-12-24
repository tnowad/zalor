//! A clip laid out as an iPhone writes it (Apple, "`QuickTime` File Format"): `qt` brand, `wide`
//! before `mdat`, a version 1 sound description with `esds` inside `wave`, a timed metadata
//! track saying where it is, `udta` closed by a zero word, and `meta` without version and flags
//! holding `mdta` keys. The pictures and sound are `ffmpeg`'s; every name and place is made up.
#![cfg(feature = "testing")]

use zalor_video::Clip;
use zalor_video::poster::frame_at;
use zalor_video::scrub::{can_clean, scrub};
use zalor_video::testing::TempClip;
use zalor_video::trim::trim;

const IPHONE: &[u8] = include_bytes!("fixtures/iphone.mov");

fn holds(data: &[u8], what: &[u8]) -> bool {
    data.windows(what.len()).any(|w| w == what)
}

#[test]
fn an_iphone_clip_opens_plays_upright_and_can_be_trimmed() {
    let file = TempClip::new(IPHONE);
    let mut clip = Clip::open(file.path()).unwrap();
    assert_eq!((clip.info.width, clip.info.height), (48, 64));
    assert!(clip.info.has_audio);
    assert_eq!(clip.video_times.len(), 10);
    assert_eq!(frame_at(&mut clip, 0).unwrap().0, 48);
    assert!(clip.audio_sample(0).is_ok());
    let target = TempClip::new(b"");
    trim(file.path(), target.path(), 500, 1_000).unwrap();
    let after = Clip::open(target.path()).unwrap();
    assert_eq!(after.video_times.len(), 5);
    assert!(after.info.has_audio);
    // The file read is not the file changed.
    assert_eq!(std::fs::read(file.path()).unwrap(), IPHONE);
    let cut = std::fs::read(target.path()).unwrap();
    assert!(!holds(&cut, b"21.0278") && !holds(&cut, b"SecretPhone"));
}

#[test]
fn cleaning_takes_the_place_from_every_part_that_says_it() {
    let file = TempClip::new(IPHONE);
    assert!(can_clean(file.path()));
    let mut data = IPHONE.to_vec();
    scrub(&mut data).unwrap();
    for secret in [
        &b"21.0278"[..],
        b"SecretPhone",
        b"ISO6709",
        b"2026-01-02",
        b"Core Media",
    ] {
        assert!(!holds(&data, secret), "{secret:?}");
    }
    let cleaned = TempClip::new(&data);
    let clip = Clip::open(cleaned.path()).unwrap();
    assert_eq!(clip.video_times.len(), 10);
    assert!(clip.info.has_audio);
}
