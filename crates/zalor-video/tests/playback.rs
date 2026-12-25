//! Demux, decode, sync and the player thread, on a tiny clip built in memory (`OpenH264` encoder +
//! mp4 writer) and on an x264 clip with B-frames. No window, no network, no sound card
//! (`FakeOutput` stands in for the device and its callback).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use zalor_audio::FakeOutput;
use zalor_video::pipeline::{AudioStream, VideoStream};
use zalor_video::testing::{
    BFRAMES_MP4, HEIGHT, TempClip, WIDTH, luma_of, picture_number, sample_clip,
};
use zalor_video::{Clip, ClipError, VideoPlayer};

/// How long to wait for what should happen: only spent when a test fails.
const PATIENCE: Duration = Duration::from_secs(30);

fn clip(frames: u32, gop: u32, audio: bool) -> TempClip {
    TempClip::new(&sample_clip(frames, 20, gop, audio))
}

fn wake() -> Arc<dyn Fn() + Send + Sync> {
    Arc::new(|| {})
}

#[test]
fn the_clip_reports_what_is_in_it() {
    let file = clip(10, 5, true);
    let clip = Clip::open(file.path()).unwrap();
    assert_eq!((clip.info.width, clip.info.height), (WIDTH, HEIGHT));
    assert!(clip.info.has_audio);
    assert!((clip.info.fps - 20.0).abs() < 0.5, "{}", clip.info.fps);
    assert!(
        (480..=620).contains(&clip.info.duration_ms),
        "{}",
        clip.info.duration_ms
    );
    assert_eq!(clip.video_times.len(), 10);
    assert_eq!(
        clip.video_times.pts_ms,
        (0..10).map(|n| n * 50).collect::<Vec<_>>()
    );
    // Key frames at 0 and 5; a seek lands on the one before the target.
    assert!(clip.video_times.sync[0] && clip.video_times.sync[5]);
    assert_eq!(clip.video_times.key_before(0), 0);
    assert_eq!(clip.video_times.key_before(240), 0);
    assert_eq!(clip.video_times.key_before(250), 5);
    assert_eq!(clip.video_times.key_before(9999), 5);
    let silent = clip_no_audio();
    assert!(!Clip::open(silent.path()).unwrap().info.has_audio);
}

fn clip_no_audio() -> TempClip {
    clip(6, 3, false)
}

#[test]
fn pictures_decode_in_order_and_show_the_right_frame() {
    let file = clip(10, 5, true);
    let mut clip = Clip::open(file.path()).unwrap();
    let mut video = VideoStream::new().unwrap();
    video.seek(&clip, 0).unwrap();
    let mut n = 0;
    while let Some(f) = video.next_frame(&mut clip).unwrap() {
        assert_eq!(f.pts_ms, u64::from(n) * 50);
        let luma = f.image.y()[0];
        assert!(
            luma.abs_diff(luma_of(n)) <= 4,
            "picture {n}: luma {luma}, want {}",
            luma_of(n)
        );
        n += 1;
    }
    assert_eq!(n, 10);
}

#[test]
fn seeking_restarts_at_the_key_frame_before_the_target() {
    let file = clip(10, 5, true);
    let mut clip = Clip::open(file.path()).unwrap();
    let mut video = VideoStream::new().unwrap();
    video.seek(&clip, 330).unwrap();
    // The key frame at 250 ms comes first; the caller skips what is before 330.
    let first = video.next_frame(&mut clip).unwrap().unwrap();
    assert_eq!(first.pts_ms, 250);
    assert_eq!(picture_number(first.image.y()[0]), 5);
    let rest: Vec<u64> = std::iter::from_fn(|| video.next_frame(&mut clip).unwrap())
        .map(|f| f.pts_ms)
        .collect();
    assert_eq!(rest, vec![300, 350, 400, 450]);
}

#[test]
fn b_frames_come_out_in_presentation_order() {
    let file = TempClip::new(BFRAMES_MP4);
    let mut clip = Clip::open(file.path()).unwrap();
    assert_eq!((clip.info.width, clip.info.height), (64, 48));
    assert!(clip.info.has_audio);
    // Decode order differs from presentation order in this file.
    let decode_order = clip.video_times.pts_ms.clone();
    let mut sorted = decode_order.clone();
    sorted.sort_unstable();
    assert_ne!(decode_order, sorted, "the fixture has no B-frames");
    let mut video = VideoStream::new().unwrap();
    video.seek(&clip, 0).unwrap();
    let frames: Vec<_> = std::iter::from_fn(|| video.next_frame(&mut clip).unwrap()).collect();
    assert_eq!(frames.len(), 16, "no picture may be lost at the end");
    for pair in frames.windows(2) {
        assert!(pair[0].pts_ms < pair[1].pts_ms, "pts not ascending");
        // Picture n has luma 16 + 12 n: brightness rises with presentation time.
        assert!(
            pair[0].image.y()[0] < pair[1].image.y()[0],
            "pictures out of order"
        );
    }
    assert_eq!(frames[0].pts_ms, 0);
    // The picture shown at 150 ms is the 4th (luma 16 + 12 * 3).
    let at_150 = frames.iter().find(|f| f.pts_ms == 150).unwrap();
    assert!(
        at_150.image.y()[0].abs_diff(52) <= 6,
        "{}",
        at_150.image.y()[0]
    );
}

#[test]
fn the_sound_track_decodes() {
    let file = clip(10, 5, true);
    let mut clip = Clip::open(file.path()).unwrap();
    let mut audio = AudioStream::new(&clip).unwrap();
    assert_eq!((audio.rate(), audio.channels()), (16_000, 1));
    let mut pcm = Vec::new();
    while audio.next_chunk(&mut clip, &mut pcm) {}
    // About half a second of tone.
    assert!((7_000..=10_000).contains(&pcm.len()), "{}", pcm.len());
    assert!(pcm.iter().any(|s| s.abs() > 0.05));
    // Seeking restarts mid-way: roughly half as much is left.
    let start = audio.seek(&clip, 250);
    assert!((250..=300).contains(&start), "{start}");
    let mut rest = Vec::new();
    while audio.next_chunk(&mut clip, &mut rest) {}
    assert!(rest.len() < pcm.len() * 6 / 10 && rest.len() > pcm.len() / 4);
}

#[test]
fn what_is_not_an_h264_mp4_is_refused() {
    let junk = TempClip::new(b"not a video at all, just text that is long enough to read");
    assert!(matches!(
        Clip::open(junk.path()),
        Err(ClipError::Damaged(_) | ClipError::NoVideo)
    ));
    assert!(matches!(
        Clip::open(std::path::Path::new("/nonexistent/clip.mp4")),
        Err(ClipError::Open(_))
    ));
}

/// Plays `player` the way a sound card would drive it: the test pulls samples every 10 ms.
/// Returns the worst gap between the picture on screen and the audio clock while both ran.
fn drive(player: &mut VideoPlayer, out: &FakeOutput, until_ended: Duration) -> (u64, usize) {
    let start = Instant::now();
    let mut worst = 0u64;
    let mut seen = 0usize;
    let mut last_generation = 0;
    while start.elapsed() < until_ended {
        let _ = out.pull(160, 16_000, 1);
        player.poll();
        if let Some(f) = player.frame() {
            if f.generation != last_generation {
                last_generation = f.generation;
                seen += 1;
            }
            // The position follows the audio clock; the picture is never far from it.
            let pos = player.position_ms();
            if player.is_playing() && pos > 100 {
                worst = worst.max(pos.abs_diff(f.pts_ms));
            }
        }
        if player.ended() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    (worst, seen)
}

#[test]
fn the_player_plays_a_clip_to_the_end_with_sound() {
    let file = clip(10, 5, true);
    let out = FakeOutput::default();
    let woken = Arc::new(AtomicUsize::new(0));
    let w = woken.clone();
    let mut player = VideoPlayer::open(
        file.path(),
        Box::new(out.clone()),
        Arc::new(move || {
            w.fetch_add(1, Ordering::SeqCst);
        }),
    )
    .unwrap();
    // Opened paused at the first picture.
    let deadline = Instant::now() + PATIENCE;
    while player.frame().is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    let first = player.frame().expect("a first picture");
    assert_eq!((first.width, first.height), (WIDTH, HEIGHT));
    assert_eq!(first.rgba.len(), (WIDTH * HEIGHT * 4) as usize);
    assert!(!player.is_playing());
    assert_eq!(player.position_ms(), 0);
    assert_eq!(out.opens(), 0, "the sound card opens on play");

    player.play();
    assert!(player.is_playing());
    assert_eq!(out.opens(), 1);
    let (worst, seen) = drive(&mut player, &out, Duration::from_secs(6));
    assert!(player.ended(), "playback did not reach the end");
    assert!(!player.is_playing());
    assert!(
        seen >= 5,
        "only {seen} pictures were shown (pos {} ended {} worst {worst})",
        player.position_ms(),
        player.ended()
    );
    assert!(worst < 150, "the picture drifted {worst} ms from the sound");
    assert!(woken.load(Ordering::SeqCst) >= seen);
    // The last picture is on screen.
    let last = player.frame().unwrap();
    let n = picture_number(last.rgba[0]);
    assert!(n >= 8, "the last picture shown was number {n}");
    assert!(player.position_ms() >= 450);
    assert!(player.error().is_none());

    // Play again from the start.
    player.play();
    assert!(player.is_playing() && !player.ended());
    let (_, seen) = drive(&mut player, &out, Duration::from_secs(6));
    assert!(player.ended());
    assert!(seen >= 5);
}

#[test]
fn the_picture_waits_for_the_sound_when_the_device_stalls() {
    let file = clip(10, 5, true);
    let out = FakeOutput::default();
    let mut player = VideoPlayer::open(file.path(), Box::new(out.clone()), wake()).unwrap();
    player.play();
    // The "device" never pulls: the audio clock stays at 0, so the picture must not run on.
    std::thread::sleep(Duration::from_millis(400));
    assert!(
        player.position_ms() < 100,
        "the clock ran without sound: {}",
        player.position_ms()
    );
    let f = player.frame().unwrap();
    assert!(f.pts_ms < 100, "a late picture was shown: {}", f.pts_ms);
    assert!(!player.ended());
    // Pull sound and it goes on.
    let (_, _) = drive(&mut player, &out, Duration::from_secs(6));
    assert!(player.ended());
}

#[test]
fn without_a_sound_card_or_a_sound_track_the_wall_clock_drives_it() {
    for (file, out) in [
        (clip(10, 5, true), FakeOutput::failing()),
        (clip(10, 5, false), FakeOutput::default()),
    ] {
        let mut player = VideoPlayer::open(file.path(), Box::new(out.clone()), wake()).unwrap();
        let t0 = Instant::now();
        player.play();
        let deadline = t0 + Duration::from_secs(6);
        while !player.ended() && Instant::now() < deadline {
            player.poll();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(player.ended());
        let took = t0.elapsed();
        assert!(
            took >= Duration::from_millis(350) && took < Duration::from_secs(3),
            "{took:?}"
        );
        assert_eq!(out.opens(), 0);
    }
}

#[test]
fn pause_holds_the_picture_and_seeking_while_paused_shows_the_target() {
    let file = clip(10, 5, false);
    let mut player =
        VideoPlayer::open(file.path(), Box::new(FakeOutput::default()), wake()).unwrap();
    let wait_for = |p: &VideoPlayer, f: &dyn Fn(&VideoPlayer) -> bool| {
        let deadline = Instant::now() + PATIENCE;
        while !f(p) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(f(p), "timed out");
    };
    wait_for(&player, &|p| p.frame().is_some());
    player.play();
    wait_for(&player, &|p| p.position_ms() >= 100);
    player.pause();
    // A loaded machine may still be delivering the last picture: wait until none comes.
    let mut held = player.generation();
    loop {
        std::thread::sleep(Duration::from_millis(100));
        if player.generation() == held {
            break;
        }
        held = player.generation();
    }
    let at = player.position_ms();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(player.generation(), held, "a picture changed while paused");
    assert!(player.position_ms().abs_diff(at) < 30);

    // Seek to 80 %: the picture at/after 400 ms appears although it is paused.
    player.seek_fraction(0.8);
    wait_for(&player, &|p| p.generation() != held);
    let f = player.frame().unwrap();
    assert!(
        (350..=450).contains(&f.pts_ms),
        "showed the picture at {} ms",
        f.pts_ms
    );
    assert!(picture_number(f.rgba[0]) >= 7);
    assert!(!player.is_playing());
    // Back to the start.
    player.seek_ms(0);
    wait_for(&player, &|p| p.frame().is_some_and(|f| f.pts_ms == 0));
    // Playing on from a seek reaches the end.
    player.seek_fraction(0.5);
    player.play();
    wait_for(&player, &|p| p.ended());
}

#[test]
fn volume_goes_to_the_sound() {
    let file = clip(10, 5, true);
    let out = FakeOutput::default();
    let mut player = VideoPlayer::open(file.path(), Box::new(out.clone()), wake()).unwrap();
    assert!((player.volume() - 1.0).abs() < 1e-6);
    player.set_volume(0.0);
    assert!(player.volume().abs() < 1e-6);
    player.play();
    std::thread::sleep(Duration::from_millis(100));
    let heard = out.pull(1600, 16_000, 1);
    assert!(heard.iter().all(|s| s.abs() < 1e-6), "muted but audible");
    player.set_volume(1.0);
    let deadline = Instant::now() + PATIENCE;
    loop {
        std::thread::sleep(Duration::from_millis(50));
        let heard = out.pull(1600, 16_000, 1);
        if heard.iter().any(|s| s.abs() > 0.02) {
            break;
        }
        assert!(Instant::now() < deadline, "unmuted but silent");
    }
}

#[test]
fn dropping_the_player_stops_its_thread() {
    let file = clip(10, 5, true);
    let player = VideoPlayer::open(file.path(), Box::new(FakeOutput::default()), wake()).unwrap();
    let t0 = Instant::now();
    drop(player);
    assert!(t0.elapsed() < Duration::from_secs(20));
}
