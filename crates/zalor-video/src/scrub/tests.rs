use std::io::{Cursor, Read};
use std::sync::Arc;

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

/// A HEIF still: a picture item, its Exif and XMP in `mdat`, and a second XMP in `idat`.
fn heic() -> Vec<u8> {
    let ftyp = atom(*b"ftyp", b"heic\0\0\0\0mif1heic");
    let infe = |id: u16, kind: &[u8], rest: &[u8]| {
        let mut body = vec![2, 0, 0, 0];
        body.extend(id.to_be_bytes());
        body.extend([0, 0]);
        body.extend(kind);
        body.extend(rest);
        atom(*b"infe", &body)
    };
    let iinf = atom(
        *b"iinf",
        &[
            vec![0, 0, 0, 0, 0, 4],
            infe(1, b"hvc1", b"\0"),
            infe(2, b"Exif", b"\0"),
            infe(3, b"mime", b"\0application/rdf+xml\0"),
            infe(4, b"mime", b"\0application/rdf+xml\0"),
        ]
        .concat(),
    );
    let idat = atom(*b"idat", b"<x>GPS 21.0278 in idat</x>");
    let data: [&[u8]; 3] = [
        b"PICTURE-BYTES",
        b"\0\0\0\0MM Exif GPS 21.0278 SecretPhone",
        b"<x:xmpmeta>GPS 21.0278</x:xmpmeta>",
    ];
    // `iloc` version 1: four byte offsets and lengths, no base.
    let iloc = |first: u32| {
        let mut body = vec![1, 0, 0, 0, 0x44, 0x00, 0, 4];
        let mut at = first;
        for (id, part) in (1u16..).zip(data) {
            body.extend(id.to_be_bytes());
            body.extend([0, 0, 0, 0, 0, 1]);
            body.extend(at.to_be_bytes());
            let len = u32::try_from(part.len()).unwrap();
            body.extend(len.to_be_bytes());
            at += len;
        }
        // The fourth is at the start of `idat`.
        body.extend([0, 4, 0, 1, 0, 0, 0, 1]);
        body.extend(0u32.to_be_bytes());
        body.extend(u32::try_from(idat.len() - 8).unwrap().to_be_bytes());
        atom(*b"iloc", &body)
    };
    let meta = |first| {
        let inside = [vec![0; 4], iinf.clone(), iloc(first), idat.clone()].concat();
        atom(*b"meta", &inside)
    };
    let first = u32::try_from(ftyp.len() + meta(0).len() + 8).unwrap();
    [ftyp.clone(), meta(first), atom(*b"mdat", &data.concat())].concat()
}

#[test]
fn a_heif_picture_loses_its_exif_and_xmp_and_keeps_the_picture() {
    let before = heic();
    let mut after = before.clone();
    scrub(&mut after).unwrap();
    assert_eq!(after.len(), before.len());
    assert!(find(&after, b"PICTURE-BYTES").is_some());
    for secret in [&b"21.0278"[..], b"SecretPhone", b"xmpmeta"] {
        assert_eq!(find(&after, secret), None, "{secret:?}");
    }
    assert!(can_clean(TempClip::new(&before).path()));
}

#[test]
fn a_heif_picture_whose_details_share_the_pictures_bytes_is_refused() {
    let mut data = heic();
    // The Exif item's offset now points into the picture.
    let iloc = find(&data, b"iloc").unwrap();
    let picture = data[iloc + 4 + 8 + 8..][..4].to_vec();
    data[iloc + 4 + 8 + 14 + 8..][..4].copy_from_slice(&picture);
    let before = data.clone();
    assert!(scrub(&mut data).is_err());
    assert_eq!(data, before);
    // And nothing hostile panics.
    let whole = heic();
    for at in 0..whole.len() - 4 {
        for value in [0u32, 1, 8, u32::MAX] {
            let mut data = whole.clone();
            data[at..at + 4].copy_from_slice(&value.to_be_bytes());
            let _ = scrub(&mut data);
        }
        let _ = scrub(&mut whole[..at].to_vec());
    }
}

#[test]
fn a_jpeg_xl_box_file_loses_its_metadata_boxes() {
    let mut data = [
        atom(*b"JXL ", b"\r\n\x87\n"),
        atom(*b"ftyp", b"jxl \0\0\0\0jxl "),
        atom(*b"Exif", b"GPS 21.0278"),
        atom(*b"xml ", b"<x>21.0278</x>"),
        atom(*b"brob", b"xml GPS21.0278"),
        atom(*b"jxlc", b"\xff\x0aCODESTREAM"),
    ]
    .concat();
    scrub(&mut data).unwrap();
    assert!(find(&data, b"21.0278").is_none() && find(&data, b"CODESTREAM").is_some());
    let mut bare = b"\xff\x0aCODESTREAM".to_vec();
    scrub(&mut bare).unwrap();
    assert_eq!(bare, b"\xff\x0aCODESTREAM");
}

#[test]
fn a_gif_loses_its_comments_and_xmp_but_keeps_its_frames_and_loop() {
    let frame = [
        &[0x21, 0xf9, 4, 0, 10, 0, 0, 0][..],
        &[0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 0x01, 0],
    ]
    .concat();
    let looped = b"\x21\xff\x0bNETSCAPE2.0\x03\x01\x00\x00\x00";
    let head = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff";
    let clean = [&head[..], looped, &frame, &frame, b"\x3b"].concat();
    let mut data = [
        &head[..],
        looped,
        b"\x21\xfe\x0bGPS 21.0278\x00",
        b"\x21\xff\x0bXMP DataXMP\x07 21.027\x00",
        &frame,
        &frame,
        b"\x3bhidden 21.0278",
    ]
    .concat();
    scrub(&mut data).unwrap();
    assert_eq!(data, clean);
    let image = [&head[..], b"\x2c\x00"].concat();
    let mut cut = image.clone();
    scrub(&mut cut).unwrap();
    assert!(cut.ends_with(b"\x3b"));
    for at in 0..clean.len() {
        let _ = scrub(&mut clean[..at].to_vec());
    }
}

/// Reading a file in pieces of any size gives what cleaning it whole gives.
#[test]
fn cleaning_a_file_as_it_is_read_gives_the_same_bytes() {
    for file in [tagged(), heic(), sample_clip(10, 10, 5, true)] {
        let mut whole = file.clone();
        scrub(&mut whole).unwrap();
        let len = file.len() as u64;
        let plan = Arc::new(plan_file(&mut Cursor::new(&file), len).unwrap().unwrap());
        for piece in [1, 3, 7, 4096, file.len()] {
            let mut read = CleanRead::new(Cursor::new(&file), plan.clone(), len);
            let mut out = Vec::new();
            let mut buf = vec![0; piece];
            loop {
                match read.read(&mut buf).unwrap() {
                    0 => break,
                    n => out.extend_from_slice(&buf[..n]),
                }
            }
            assert!(out == whole, "pieces of {piece}");
        }
    }
    let short = tagged();
    let len = short.len() as u64;
    let plan = Arc::new(plan_file(&mut Cursor::new(&short), len).unwrap().unwrap());
    let mut read = CleanRead::new(Cursor::new(&short[..100]), plan, len);
    assert!(read.read_to_end(&mut Vec::new()).is_err(), "a shorter file");
}

fn segment(marker: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![0xff, marker];
    out.extend(u16::try_from(body.len() + 2).unwrap().to_be_bytes());
    out.extend_from_slice(body);
    out
}

#[test]
fn a_jpeg_keeps_its_picture_and_turn_and_loses_the_rest() {
    let exif = [
        &b"Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0"[..],
        b"GPS-SECRET",
    ]
    .concat();
    let scan = [segment(0xda, &[1, 2]), vec![7, 0xff, 0, 8, 0xff, 0xd0, 9]].concat();
    let file = [
        vec![0xff, 0xd8],
        segment(0xe1, &exif),
        segment(0xe1, b"http://ns.adobe.com/xap/1.0/\0SECRET"),
        segment(0xe2, b"MPF\0SECRET"),
        segment(0xfe, b"SECRET"),
        segment(0xdb, b"tables"),
        scan.clone(),
        vec![0xff, 0xd9],
        b"a second picture, SECRET".to_vec(),
    ]
    .concat();
    let mut out = file;
    scrub(&mut out).unwrap();
    assert!(find(&out, b"SECRET").is_none());
    assert!(find(&out, &scan).is_some() && out.ends_with(&[0xff, 0xd9]));
    let at = find(&out, b"Exif\0\0").unwrap();
    assert_eq!(out[at + 25], 6, "the orientation stays");
    assert!(scrub(&mut vec![0xff, 0xd8, 0xff, 0xe1, 0xff, 0xff]).is_err());
}

#[test]
fn a_png_and_a_webp_lose_their_text_and_exif() {
    let chunk = |kind: &[u8], body: &[u8]| {
        let mut out = u32::try_from(body.len()).unwrap().to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        out.extend_from_slice(b"crc!");
        out
    };
    let kept = [chunk(b"IHDR", b"head"), chunk(b"IDAT", b"pixels")].concat();
    let end = chunk(b"IEND", b"");
    let mut png = [
        b"\x89PNG\r\n\x1a\n".to_vec(),
        kept.clone(),
        chunk(b"eXIf", b"SECRET"),
        chunk(b"iTXt", b"SECRET"),
        end.clone(),
        b"SECRET".to_vec(),
    ]
    .concat();
    scrub(&mut png).unwrap();
    assert_eq!(png, [b"\x89PNG\r\n\x1a\n".to_vec(), kept, end].concat());

    let part = |kind: &[u8], body: &[u8]| {
        let mut out = kind.to_vec();
        out.extend(u32::try_from(body.len()).unwrap().to_le_bytes());
        out.extend_from_slice(body);
        out.resize(out.len() + (body.len() & 1), 0);
        out
    };
    let riff = |parts: &[Vec<u8>]| {
        let body = [b"WEBP".to_vec(), parts.concat()].concat();
        let mut out = b"RIFF".to_vec();
        out.extend(u32::try_from(body.len()).unwrap().to_le_bytes());
        out.extend(body);
        out
    };
    let pixels = part(b"VP8 ", b"pixels!");
    let mut webp = riff(&[
        part(b"VP8X", &[0x0c, 0, 0, 0, 1, 0, 0, 1, 0, 0]),
        pixels.clone(),
        part(b"EXIF", b"SECRET"),
        part(b"XMP ", b"SECRET"),
    ]);
    scrub(&mut webp).unwrap();
    assert_eq!(
        webp,
        riff(&[part(b"VP8X", &[0, 0, 0, 0, 1, 0, 0, 1, 0, 0]), pixels])
    );
}

/// What is sent on may be a file somebody else made: every seed above with its numbers
/// replaced by edge values and then random bytes, through the cleaner and the trimmer.
/// Seeded; `ZALOR_FUZZ_ROUNDS` runs it longer.
#[test]
fn damaged_files_do_not_panic_the_cleaner() {
    let gif = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff\x21\xfe\x03abc\x00\x2c\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02\x44\x01\x00\x3b".to_vec();
    let jpeg = [
        vec![0xff, 0xd8],
        segment(
            0xe1,
            b"Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0",
        ),
        segment(0xda, &[1, 2]),
        vec![7, 0xff, 0xd9],
    ]
    .concat();
    let png = b"\x89PNG\r\n\x1a\n\0\0\0\x04eXIfdatacrc!\0\0\0\0IENDcrc!".to_vec();
    let webp = b"RIFF\x1c\0\0\0WEBPVP8X\x04\0\0\0\x0c\0\0\0EXIF\x04\0\0\0abcd".to_vec();
    let jxl = [atom(*b"JXL ", b"\r\n\x87\n"), atom(*b"Exif", b"abc")].concat();
    let seeds = [tagged(), heic(), gif, jpeg, png, webp, jxl];
    let rounds = std::env::var("ZALOR_FUZZ_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(400);
    let mut x = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = move |n: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        usize::try_from(x % n.max(1) as u64).unwrap()
    };
    for round in 0..rounds {
        let seed = &seeds[round % seeds.len()];
        let mut data = seed.clone();
        for _ in 0..=next(5) {
            if data.len() < 5 {
                break;
            }
            let at = next(data.len() - 4);
            match next(3) {
                0 => {
                    let value = [0, 1, 8, 0x7fff_ffff, u32::MAX - 1, u32::MAX][next(6)];
                    data[at..at + 4].copy_from_slice(&value.to_be_bytes());
                }
                1 => data[at] = u8::try_from(next(256)).unwrap(),
                _ => data.truncate(at + 1),
            }
        }
        let len = data.len() as u64;
        let _ = plan_file(&mut Cursor::new(&data), len);
        let file = TempClip::new(&data);
        let _ = can_clean(file.path());
        let out = file.path().with_extension("cut.mp4");
        let _ = crate::trim::trim(file.path(), &out, 0, 500);
        let _ = std::fs::remove_file(out);
        let _ = scrub(&mut data);
    }
}
