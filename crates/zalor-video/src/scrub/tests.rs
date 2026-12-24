use super::*;
use crate::clip::Clip;
use crate::testing::{TempClip, sample_clip};

fn atom(kind: [u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = u32::try_from(body.len() + 8)
        .unwrap()
        .to_be_bytes()
        .to_vec();
    out.extend_from_slice(&kind);
    out.extend_from_slice(body);
    out
}

fn find(data: &[u8], name: &[u8]) -> Option<usize> {
    data.windows(name.len()).position(|w| w == name)
}

/// `clip` with `extra` added at the end of its `moov`, which the writer puts last.
fn in_moov(clip: &[u8], extra: &[u8]) -> Vec<u8> {
    let at = find(clip, b"moov").unwrap() - 4;
    let size = be32(clip, at) as usize;
    assert_eq!(at + size, clip.len(), "moov is last");
    let mut out = clip.to_vec();
    out.extend_from_slice(extra);
    out[at..at + 4].copy_from_slice(&u32::try_from(size + extra.len()).unwrap().to_be_bytes());
    out
}

fn samples(data: &[u8]) -> Vec<Vec<u8>> {
    let file = TempClip::new(data);
    let mut clip = Clip::open(file.path()).unwrap();
    let pictures = 0..clip.video_times.len();
    let mut out: Vec<Vec<u8>> = pictures
        .map(|i| clip.video_sample(i, false).unwrap())
        .collect();
    out.extend((0..clip.audio_times.len()).map(|i| clip.audio_sample(i).unwrap()));
    out
}

/// A phone's clip: place in `udta` and `meta`, a `uuid` packet after it, and stray bytes.
fn tagged() -> Vec<u8> {
    let udta = atom(*b"udta", &atom(*b"\xa9xyz", b"+21.0278+105.8342/"));
    let meta = atom(
        *b"meta",
        &atom(
            *b"keys",
            b"com.apple.quicktime.location.ISO6709 SecretPhone",
        ),
    );
    let mut out = in_moov(&sample_clip(10, 10, 5, true), &[udta, meta].concat());
    out.extend(atom(
        *b"uuid",
        b"<x:xmpmeta>21.0278 SecretPhone</x:xmpmeta>",
    ));
    out.extend(b"SEFT+21.0278");
    out
}

#[test]
fn places_and_device_names_go_and_the_picture_and_sound_stay_as_they_were() {
    let before = tagged();
    let mut after = before.clone();
    scrub(&mut after).unwrap();
    assert_eq!(after.len(), before.len(), "nothing moves");
    for secret in [
        &b"21.0278"[..],
        b"SecretPhone",
        b"xyz",
        b"location",
        b"VideoHandler",
    ] {
        assert_eq!(find(&after, secret), None, "{secret:?}");
    }
    assert_eq!(samples(&after), samples(&sample_clip(10, 10, 5, true)));
    let file = TempClip::new(&before);
    assert!(can_clean(file.path()));
}

#[test]
fn a_track_that_is_neither_picture_nor_sound_goes_with_its_samples() {
    let mut data = sample_clip(10, 10, 5, true);
    let sound = find(&data, b"soun").unwrap();
    let recorded = samples(&data).split_off(10);
    data[sound..sound + 4].copy_from_slice(b"meta");
    scrub(&mut data).unwrap();
    for sample in &recorded {
        assert_eq!(find(&data, sample), None);
    }
    let file = TempClip::new(&data);
    let clip = Clip::open(file.path()).unwrap();
    assert_eq!(clip.video_times.len(), 10);
    assert!(!clip.info.has_audio);
}

#[test]
fn a_file_whose_details_cannot_all_be_found_is_refused() {
    let clip = sample_clip(4, 10, 2, true);
    let mut compressed = in_moov(&clip, &atom(*b"cmov", b"zzzz"));
    let mut fragment = clip.clone();
    let sound = find(&fragment, b"soun").unwrap();
    fragment[sound..sound + 4].copy_from_slice(b"meta");
    fragment.extend(atom(*b"moof", &atom(*b"mfhd", &[0; 8])));
    let mut broken = in_moov(&clip, &[0, 0, 3, 0, b'u', b'd', b't', b'a']);
    for data in [
        &mut compressed,
        &mut fragment,
        &mut broken,
        &mut b"not a video".to_vec(),
        &mut clip[..clip.len() - 20].to_vec(),
    ] {
        let before = data.clone();
        assert!(scrub(data).is_err());
        assert_eq!(*data, before, "a refused file is not half changed");
    }
}

#[test]
fn hostile_tables_do_not_panic() {
    let mut clip = sample_clip(6, 10, 3, true);
    let sound = find(&clip, b"soun").unwrap();
    clip[sound..sound + 4].copy_from_slice(b"meta");
    for name in [b"stsz", b"stco", b"stsc", b"mdhd", b"tkhd", b"moov"] {
        for at in 0..24 {
            for value in [0u32, 1, 7, u32::MAX] {
                let mut data = clip.clone();
                for found in (0..data.len() - 4).filter(|i| &clip[*i..*i + 4] == name) {
                    let from = found + at;
                    if from + 4 <= data.len() {
                        data[from..from + 4].copy_from_slice(&value.to_be_bytes());
                    }
                }
                let _ = scrub(&mut data);
            }
        }
    }
}
