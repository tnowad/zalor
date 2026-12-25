//! Cutting a part out of a clip before it is sent: the samples are copied as they are, so it is
//! quick and loses nothing. A video can only start on a key frame, so the start moves back to the
//! one before.

use std::fs::File;
use std::io::{BufWriter, Read as _, Seek, SeekFrom, Write as _};
use std::path::Path;

use mp4::{
    AacConfig, AudioObjectType, AvcConfig, MediaConfig, Mp4Config, Mp4Writer, TrackConfig,
    TrackType,
};

use crate::clip::{Clip, ClipError};

fn failed(e: &impl std::fmt::Display) -> ClipError {
    ClipError::Open(e.to_string())
}

/// Where a cut that was asked to start at `ms` really starts.
pub fn start_of(clip: &Clip, ms: u64) -> u64 {
    let at = clip
        .video_times
        .key_before(ms.saturating_add(clip.video_origin_ms));
    clip.video_times
        .pts_ms
        .get(at)
        .map_or(0, |p| p.saturating_sub(clip.video_origin_ms))
}

/// The sound frames that go with the part from `start` to `end` (the player's clock).
///
/// An encoder puts some sound in front of the first real one, which the source's edit list
/// skips. The new file has none, so the sound is taken that much later: the frame nearest to
/// where the picture starts comes first. An AAC frame is 1024 samples.
fn sound_frames(clip: &Clip, start: u64, end: u64) -> Vec<usize> {
    let (priming, half) = clip.audio.as_ref().map_or((0, 0), |a| {
        let track = clip.reader_ref().tracks().get(&a.track_id);
        track.map_or((0, 0), |t| {
            let scale = u64::from(t.timescale().max(1));
            let skipped = t
                .trak
                .edts
                .as_ref()
                .and_then(|e| e.elst.as_ref())
                .and_then(|e| e.entries.iter().find(|e| e.media_time < 1 << 31))
                .map_or(0, |e| e.media_time);
            (skipped * 1000 / scale, 512 * 1000 / scale)
        })
    });
    (0..clip.audio_times.len())
        .filter(|&i| {
            let at = (clip.audio_times.pts_ms[i] + half).checked_sub(priming);
            at.is_some_and(|at| (start..end).contains(&at))
        })
        .collect()
}

/// Writes the part of the video at `source` from `start_ms` (moved back to a key frame) to
/// `end_ms` into a new file at `target`.
pub fn trim(source: &Path, target: &Path, start_ms: u64, end_ms: u64) -> Result<(), ClipError> {
    let mut clip = Clip::open(source)?;
    let start = start_of(&clip, start_ms);
    let origin = clip.video_origin_ms;
    let first = clip.video_times.key_before(start + origin);
    // The last picture to show before the end, and everything decoded before it.
    let last = (first..clip.video_times.len())
        .rev()
        .find(|&i| clip.video_times.pts_ms[i] < end_ms + origin)
        .ok_or(ClipError::Damaged("nothing to keep"))?;
    let audio = sound_frames(&clip, start, end_ms);

    // A sound track zalor cannot read would be left out without a word.
    let has_sound = clip
        .reader()
        .tracks()
        .values()
        .any(|t| matches!(t.track_type(), Ok(TrackType::Audio)));
    if has_sound && clip.audio.is_none() {
        return Err(ClipError::Damaged("the sound of this video cannot be kept"));
    }
    if clip.video.sps.len() < 4 {
        return Err(ClipError::Damaged("no H.264 parameter sets"));
    }
    let video_id = clip.video.track_id;
    let audio_id = clip.audio.as_ref().map(|a| a.track_id);
    let video = AvcConfig {
        width: u16::try_from(clip.coded.0).map_err(|e| failed(&e))?,
        height: u16::try_from(clip.coded.1).map_err(|e| failed(&e))?,
        seq_param_set: clip.video.sps.clone(),
        pic_param_set: clip.video.pps.clone(),
    };
    let track = |clip: &mut Clip, id: u32| {
        clip.reader()
            .tracks()
            .get(&id)
            .ok_or(ClipError::Damaged("a track is missing"))
            .map(|t| {
                let sound = t.sample_freq_index().and_then(|f| {
                    Ok(AacConfig {
                        bitrate: t.bitrate(),
                        profile: AudioObjectType::AacLowComplexity,
                        freq_index: f,
                        chan_conf: t.channel_config()?,
                    })
                });
                (t.timescale(), sound, t.trak.tkhd.matrix.clone())
            })
    };
    let (video_scale, _, matrix) = track(&mut clip, video_id)?;

    let out = BufWriter::new(File::create(target).map_err(|e| failed(&e))?);
    let mut writer = Mp4Writer::write_start(out, &config()?).map_err(|e| failed(&e))?;
    let add = |writer: &mut Mp4Writer<_>, track_type, timescale, media_conf| {
        writer
            .add_track(&TrackConfig {
                track_type,
                timescale,
                language: "und".into(),
                media_conf,
            })
            .map_err(|e| failed(&e))
    };
    add(
        &mut writer,
        TrackType::Video,
        video_scale,
        MediaConfig::AvcConfig(video),
    )?;
    let nal_length = Some(clip.video.nal_length);
    copy(
        &mut clip,
        &mut writer,
        video_id,
        1,
        first..=last,
        nal_length,
    )?;
    if let (Some(id), Some(&from), Some(&to)) = (audio_id, audio.first(), audio.last()) {
        let (scale, sound, _) = track(&mut clip, id)?;
        let sound = sound.map_err(|e| failed(&e))?;
        add(
            &mut writer,
            TrackType::Audio,
            scale,
            MediaConfig::AacConfig(sound),
        )?;
        copy(&mut clip, &mut writer, id, 2, from..=to, None)?;
    }
    writer.write_end().map_err(|e| failed(&e))?;
    let mut out = writer.into_writer();
    out.flush().map_err(|e| failed(&e))?;
    drop(out);
    // A phone's portrait video is stored sideways with a turn in its header, which the writer
    // does not carry over.
    let turn = [
        matrix.a, matrix.b, matrix.u, matrix.c, matrix.d, matrix.v, matrix.x, matrix.y, matrix.w,
    ];
    finish_header(target, turn).map_err(|e| failed(&e))
}

/// The header of the new file.
fn config() -> Result<Mp4Config, ClipError> {
    Ok(Mp4Config {
        major_brand: "isom".parse().map_err(|e| failed(&e))?,
        minor_version: 512,
        compatible_brands: ["isom", "iso2", "avc1", "mp41"]
            .iter()
            .filter_map(|b| b.parse().ok())
            .collect(),
        timescale: 1000,
    })
}

fn copy<W: std::io::Write + Seek>(
    clip: &mut Clip,
    writer: &mut Mp4Writer<W>,
    from: u32,
    to: u32,
    samples: std::ops::RangeInclusive<usize>,
    nal_length: Option<usize>,
) -> Result<(), ClipError> {
    let mut base = None;
    // The new file has no edit list, so the first picture's composition delay is taken off
    // every picture: otherwise the picture would lag behind the sound.
    let mut shift = None;
    for index in samples {
        let id = u32::try_from(index + 1).map_err(|e| failed(&e))?;
        let mut sample = clip
            .read(from, id)
            .map_err(|()| ClipError::Damaged("cannot read a sample"))?
            .ok_or(ClipError::Damaged("missing sample"))?;
        let base = *base.get_or_insert(sample.start_time);
        sample.start_time = sample.start_time.saturating_sub(base);
        let shift = *shift.get_or_insert(sample.rendering_offset);
        sample.rendering_offset = sample.rendering_offset.saturating_sub(shift);
        // The new header says that each NAL unit has a four byte length in front.
        if let Some(n) = nal_length.filter(|n| *n != 4) {
            sample.bytes = four_byte_lengths(&sample.bytes, n).into();
        }
        writer.write_sample(to, &sample).map_err(|e| failed(&e))?;
    }
    Ok(())
}

/// The NAL units of `data`, each behind an `n` byte length, put behind four byte ones.
fn four_byte_lengths(data: &[u8], n: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 16);
    let mut at = 0;
    while at + n <= data.len() {
        let len = data[at..at + n]
            .iter()
            .fold(0usize, |acc, b| (acc << 8) | usize::from(*b));
        at += n;
        let end = at.saturating_add(len).min(data.len());
        out.extend_from_slice(&u32::try_from(end - at).unwrap_or(0).to_be_bytes());
        out.extend_from_slice(&data[at..end]);
        at = end;
    }
    out
}

/// The position after the header of the first box called `name` among those from `from` to `end`,
/// and where that box ends.
fn find(
    file: &mut File,
    from: u64,
    end: u64,
    name: [u8; 4],
) -> std::io::Result<Option<(u64, u64)>> {
    let mut at = from;
    while at + 8 <= end {
        let mut head = [0; 8];
        file.seek(SeekFrom::Start(at))?;
        file.read_exact(&mut head)?;
        let mut size = u64::from(u32::from_be_bytes([head[0], head[1], head[2], head[3]]));
        let mut body = at + 8;
        if size == 1 {
            let mut long = [0; 8];
            file.read_exact(&mut long)?;
            size = u64::from_be_bytes(long);
            body += 8;
        }
        if size < body - at {
            break;
        }
        if head[4..] == name {
            return Ok(Some((body, at.saturating_add(size))));
        }
        at = at.saturating_add(size);
    }
    Ok(None)
}

/// What the writer leaves out of the header of the MP4 at `path`: the turn of its first track
/// (`matrix`), and that the picture's composition offsets may be negative (`ctts` version 1;
/// as version 0 they read as huge numbers in a strict player).
fn finish_header(path: &Path, matrix: [i32; 9]) -> std::io::Result<()> {
    let mut file = File::options().read(true).write(true).open(path)?;
    let end = file.metadata()?.len();
    let Some((moov, moov_end)) = find(&mut file, 0, end, *b"moov")? else {
        return Ok(());
    };
    let Some((trak, trak_end)) = find(&mut file, moov, moov_end, *b"trak")? else {
        return Ok(());
    };
    let Some((tkhd, _)) = find(&mut file, trak, trak_end, *b"tkhd")? else {
        return Ok(());
    };
    file.seek(SeekFrom::Start(tkhd))?;
    let mut version = [0];
    file.read_exact(&mut version)?;
    // Version and flags, times, id and length, then eight reserved bytes and four short fields.
    let skip = if version[0] == 1 { 52 } else { 40 };
    file.seek(SeekFrom::Start(tkhd + skip))?;
    let bytes: Vec<u8> = matrix.iter().flat_map(|n| n.to_be_bytes()).collect();
    file.write_all(&bytes)?;
    let mut at = (trak, trak_end);
    for name in [*b"mdia", *b"minf", *b"stbl", *b"ctts"] {
        let Some(inside) = find(&mut file, at.0, at.1, name)? else {
            return Ok(());
        };
        at = inside;
    }
    file.seek(SeekFrom::Start(at.0))?;
    file.write_all(&[1])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clip::upright;
    use crate::poster::frame_at;
    use crate::testing::{TempClip, picture_number_of_rgb, sample_clip};

    fn number(path: &Path, ms: u64) -> u32 {
        let mut clip = Clip::open(path).unwrap();
        picture_number_of_rgb(frame_at(&mut clip, ms).unwrap().2[0])
    }

    #[test]
    fn a_part_is_cut_at_key_frames_with_its_sound() {
        // Two seconds at 10 fps, a key frame each half second.
        let source = TempClip::new(&sample_clip(20, 10, 5, true));
        let target = TempClip::new(b"");
        assert_eq!(start_of(&Clip::open(source.path()).unwrap(), 700), 500);
        trim(source.path(), target.path(), 700, 1_400).unwrap();
        let clip = Clip::open(target.path()).unwrap();
        assert_eq!(clip.video_times.len(), 9, "pictures 5 to 13");
        assert!(clip.info.has_audio);
        assert!((850..1000).contains(&clip.info.duration_ms));
        assert_eq!(number(target.path(), 0), 5);
        assert_eq!(number(target.path(), 800), 13);
        assert!(trim(source.path(), target.path(), 1_900, 1_000).is_err());
    }

    #[test]
    fn a_stream_with_b_frames_starts_with_its_picture_not_after_it() {
        let source = TempClip::new(crate::testing::BFRAMES_MP4);
        let before = Clip::open(source.path()).unwrap();
        assert!(before.video_origin_ms > 0, "the fixture has a delay");
        let target = TempClip::new(b"");
        trim(source.path(), target.path(), 0, before.info.duration_ms).unwrap();
        let after = Clip::open(target.path()).unwrap();
        assert_eq!(after.video_origin_ms, 0);
        // The delay taken off leaves offsets below zero, which only version 1 may hold.
        let bytes = std::fs::read(target.path()).unwrap();
        let ctts = bytes.windows(4).position(|w| w == b"ctts").unwrap();
        assert_eq!(bytes[ctts + 4], 1);
        assert_eq!(after.video_times.len(), before.video_times.len());
        assert!(after.info.has_audio);
        // The one frame the encoder put in front, which the source's edit list skips, is left
        // out: the sound would otherwise come that much after the picture.
        assert_eq!(after.audio_times.len(), before.audio_times.len() - 1);
    }

    #[test]
    fn short_nal_lengths_become_four_bytes() {
        let two = [0, 2, 9, 8, 0, 1, 7];
        assert_eq!(
            four_byte_lengths(&two, 2),
            [0, 0, 0, 2, 9, 8, 0, 0, 0, 1, 7]
        );
    }

    #[test]
    fn the_turn_of_a_portrait_video_is_kept() {
        let source = TempClip::new(&sample_clip(10, 10, 5, false));
        let quarter = [0, 0x10000, 0, -0x10000, 0, 0, 0, 0, 0x4000_0000];
        finish_header(source.path(), quarter).unwrap();
        let target = TempClip::new(b"");
        trim(source.path(), target.path(), 0, 500).unwrap();
        let mut clip = Clip::open(target.path()).unwrap();
        let m = &clip.reader().tracks()[&1].trak.tkhd.matrix;
        assert_eq!((m.a, m.b, m.c, m.d), (0, 0x10000, -0x10000, 0));
    }

    #[test]
    fn a_portrait_video_has_an_upright_size_cover_and_picture() {
        let source = TempClip::new(&sample_clip(10, 10, 5, false));
        let quarter = [0, 0x10000, 0, -0x10000, 0, 0, 0, 0, 0x4000_0000];
        finish_header(source.path(), quarter).unwrap();
        let mut clip = Clip::open(source.path()).unwrap();
        assert_eq!((clip.info.width, clip.info.height), (48, 64));
        let (w, h, _) = frame_at(&mut clip, 0).unwrap();
        assert_eq!((w, h), (48, 64));
        // A trimmed copy stores its pictures as they were, with the same turn.
        let target = TempClip::new(b"");
        trim(source.path(), target.path(), 0, 500).unwrap();
        let after = Clip::open(target.path()).unwrap();
        assert_eq!((after.coded, after.turn), ((64, 48), 1));
        // Two by one, `a b`: turned once it reads downwards, three times upwards.
        let row = vec![1, 1, 1, 1, 2, 2, 2, 2];
        assert_eq!(upright(1, 2, 1, row.clone()), (1, 2, row.clone()));
        let back = vec![2, 2, 2, 2, 1, 1, 1, 1];
        assert_eq!(upright(3, 2, 1, row.clone()), (1, 2, back.clone()));
        assert_eq!(upright(2, 2, 1, row), (2, 1, back));
    }
}
