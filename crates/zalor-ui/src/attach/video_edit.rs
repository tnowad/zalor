//! A video before it is sent: which part of it, and which picture is its cover. The part is
//! copied out without encoding it again, so it starts on the key frame at or before the chosen
//! start.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use egui::{
    ColorImage, Context, CornerRadius, Key, Rect, Sense, TextureHandle, TextureOptions, Ui, Vec2,
    pos2, vec2,
};
use zalor_model::PickedVideo;
use zalor_model::{ConvId, format_duration};
use zalor_video::{Clip, Opening, VideoPlayer};

use crate::components::button::Button;
use crate::components::dialog::{Choice, Footer};
use crate::i18n::{t, tf};
use crate::tokens::{pad, radius, space};
use crate::{input_mode, modal};

/// The shortest part that can be kept.
const SHORTEST_MS: u64 = 1_000;
/// How far an arrow key moves.
const STEP_MS: u64 = 1_000;

/// What the user asked for.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Open,
    Cancel,
    Failed(String),
    /// `file` is the video itself, or the trimmed copy of it.
    Send {
        file: PathBuf,
        video: PickedVideo,
        cover_ms: u32,
    },
}

/// The file to send, what it is and where its cover is.
type Written = Result<(PathBuf, PickedVideo, u32), String>;

/// The part to keep and the cover, in milliseconds of the video.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Part {
    start: u64,
    end: u64,
    cover: u64,
    total: u64,
}

impl Part {
    fn whole(total: u64) -> Self {
        Self {
            start: 0,
            end: total,
            cover: 0,
            total,
        }
    }

    fn set_start(&mut self, ms: u64) {
        self.start = ms.min(self.end.saturating_sub(SHORTEST_MS));
        self.cover = self.cover.clamp(self.start, self.end);
    }

    /// Moves a chosen start back to the key frame the sent file really starts at, so that what
    /// is shown as cut away is not sent after all.
    fn snap_start(&mut self, keys: &[u64]) {
        if !keys.is_empty() {
            self.start = keys
                .iter()
                .copied()
                .filter(|k| *k <= self.start)
                .max()
                .unwrap_or(0);
        }
    }

    fn set_end(&mut self, ms: u64) {
        self.end = ms.max(self.start + SHORTEST_MS).min(self.total);
        self.cover = self.cover.clamp(self.start, self.end);
    }

    fn set_cover(&mut self, ms: u64) {
        self.cover = ms.clamp(self.start, self.end);
    }

    fn trimmed(&self) -> bool {
        self.start > 0 || self.end < self.total
    }
}

/// The times of the key frames of `clip`, on the player's clock.
fn key_times(clip: &Clip) -> Vec<u64> {
    let times = &clip.video_times;
    times
        .pts_ms
        .iter()
        .zip(&times.sync)
        .filter(|(_, key)| **key)
        .map(|(ms, _)| ms.saturating_sub(clip.video_origin_ms))
        .collect()
}

/// What a drag on the range bar moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Grab {
    Start,
    End,
    Playhead,
}

/// What a press at `x` takes hold of: a handle within `reach`, the nearer one, else the
/// playhead.
fn grab_at(x: f32, start_x: f32, end_x: f32, reach: f32) -> Grab {
    let (to_start, to_end) = ((x - start_x).abs(), (x - end_x).abs());
    if to_start.min(to_end) > reach {
        Grab::Playhead
    } else if to_start <= to_end {
        Grab::Start
    } else {
        Grab::End
    }
}

/// A copy that was written and never picked up goes with the dialog.
impl Drop for VideoEdit {
    fn drop(&mut self) {
        self.discard_written();
    }
}

/// The open video and what has been chosen about it.
struct Preview {
    player: VideoPlayer,
    part: Part,
    /// Where the video can start: its key frames.
    keys: Vec<u64>,
    texture: Option<TextureHandle>,
    shown: u64,
    grab: Option<Grab>,
}

pub(crate) struct VideoEdit {
    pub(crate) conv: ConvId,
    path: PathBuf,
    queue: VecDeque<PathBuf>,
    /// The video's header being read, before the preview.
    opening: Option<Opening>,
    preview: Option<Preview>,
    /// The trimmed copy being written.
    writing: Option<Receiver<Written>>,
    error: Option<String>,
}

/// Where trimmed copies go.
static TEMP: OnceLock<fn() -> PathBuf> = OnceLock::new();

/// Gives the video editor the app's own folder for passing files: private, emptied at sign-out
/// and after a crash. Called once by the app.
pub fn set_temp_dir(dir: fn() -> PathBuf) {
    let _ = TEMP.set(dir);
}

/// Creates `dir`, for this user only. It must not exist yet: in a shared folder, anyone can
/// have made it.
fn create_private(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

/// Where the next trimmed copy of `source` goes: its own folder, so that it keeps its name.
fn copy_path(source: &Path) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let name = source.file_stem().map_or_else(
        || "video.mp4".to_owned(),
        |s| format!("{}.mp4", s.to_string_lossy()),
    );
    let nanos = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_nanos());
    TEMP.get()
        .map_or_else(std::env::temp_dir, |dir| dir())
        .join(format!("zalor-trim-{}-{n}-{nanos:x}", std::process::id()))
        .join(name)
}

/// Deletes a trimmed copy and its folder.
pub(crate) fn remove_copy(file: &Path) {
    let _ = std::fs::remove_file(file);
    if let Some(dir) = file.parent() {
        let _ = std::fs::remove_dir(dir);
    }
}

/// Writes the part of `source` to keep, and says where the cover is in the new file.
fn write_part(source: &Path, part: Part) -> Result<(PathBuf, u32), String> {
    let cover_in = |start: u64| u32::try_from(part.cover.saturating_sub(start)).unwrap_or(u32::MAX);
    if !part.trimmed() {
        return Ok((source.to_path_buf(), cover_in(0)));
    }
    let start =
        zalor_video::trim::start_of(&Clip::open(source).map_err(|e| e.to_string())?, part.start);
    let target = copy_path(source);
    if let Some(dir) = target.parent() {
        if let Some(base) = dir.parent() {
            std::fs::create_dir_all(base).map_err(|e| e.to_string())?;
        }
        create_private(dir).map_err(|e| e.to_string())?;
    }
    if let Err(e) = zalor_video::trim::trim(source, &target, part.start, part.end) {
        remove_copy(&target);
        return Err(e.to_string());
    }
    Ok((target, cover_in(start)))
}

/// What `file` is as a video message, once its location and device details can be removed.
fn sendable(file: &Path) -> Result<PickedVideo, String> {
    if !zalor_video::scrub::can_clean(file) {
        return Err(t("err.video_unclean").to_owned());
    }
    crate::attach::pick::video_from_path(file).ok_or_else(|| "not a video".to_owned())
}

impl VideoEdit {
    pub(super) fn conv(&self) -> &ConvId {
        &self.conv
    }

    /// The picked videos not yet sent or given up.
    pub(super) fn files(&self) -> Vec<PathBuf> {
        std::iter::once(&self.path)
            .chain(&self.queue)
            .cloned()
            .collect()
    }

    /// Edits `videos` one after another for `conv`; there is at least one.
    pub(crate) fn new(conv: &ConvId, videos: Vec<PathBuf>) -> Self {
        let mut queue = VecDeque::from(videos);
        Self {
            conv: conv.clone(),
            path: queue.pop_front().unwrap_or_default(),
            queue,
            opening: None,
            preview: None,
            writing: None,
            error: None,
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Goes on to the next video; `false` when none is left.
    pub(crate) fn next(&mut self) -> bool {
        self.discard_written();
        self.opening = None;
        self.preview = None;
        self.writing = None;
        self.error = None;
        match self.queue.pop_front() {
            Some(path) => {
                self.path = path;
                true
            }
            None => false,
        }
    }

    fn discard_written(&mut self) {
        if let Some(Ok(Ok((file, _, _)))) = self.writing.take().map(|rx| rx.try_recv())
            && file != self.path
        {
            remove_copy(&file);
        }
    }

    fn open(&mut self, ctx: &Context) {
        if self.preview.is_some() || self.error.is_some() {
            return;
        }
        let wake = {
            let ctx = ctx.clone();
            Arc::new(move || ctx.request_repaint())
        };
        let opening = self
            .opening
            .get_or_insert_with(|| Opening::start(&self.path, wake.clone()));
        let Some(clip) = opening.take() else {
            ctx.request_repaint_after(Duration::from_millis(30));
            return;
        };
        self.opening = None;
        let opened = clip.and_then(|clip| {
            let keys = key_times(&clip);
            VideoPlayer::from_clip_silent(clip, wake).map(|player| (player, keys))
        });
        match opened {
            Ok((player, keys)) => {
                let part = Part::whole(player.duration_ms());
                self.preview = Some(Preview {
                    player,
                    part,
                    keys,
                    texture: None,
                    shown: 0,
                    grab: None,
                });
            }
            Err(e) => self.error = Some(e.to_string()),
        }
    }

    /// The copy being written, once it is there.
    fn written(&mut self, ctx: &Context) -> Option<Outcome> {
        // Once received the channel is empty, so dropping the dialog leaves the file alone.
        match self.writing.as_ref()?.try_recv() {
            Ok(Ok((file, video, cover_ms))) => Some(Outcome::Send {
                file,
                video,
                cover_ms,
            }),
            Ok(Err(e)) => Some(Outcome::Failed(e)),
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(50));
                None
            }
            Err(TryRecvError::Disconnected) => Some(Outcome::Failed("stopped".to_owned())),
        }
    }

    /// Starts writing what is to be sent, off the UI thread.
    fn send(&mut self) {
        let Some(preview) = &mut self.preview else {
            return;
        };
        preview.player.pause();
        let part = preview.part;
        let (tx, rx) = mpsc::channel();
        let source = self.path.clone();
        let write = move || {
            let result =
                write_part(&source, part).and_then(|(file, cover_ms)| match sendable(&file) {
                    Ok(video) => Ok((file, video, cover_ms)),
                    Err(e) => {
                        if file != source {
                            remove_copy(&file);
                        }
                        Err(e)
                    }
                });
            // The dialog was closed meanwhile: nobody will send or remove the copy.
            if let Err(mpsc::SendError(Ok((file, _, _)))) = tx.send(result)
                && file != source
            {
                remove_copy(&file);
            }
        };
        match std::thread::Builder::new()
            .name("zalor-video-trim".into())
            .spawn(write)
        {
            Ok(_) => self.writing = Some(rx),
            Err(e) => self.error = Some(e.to_string()),
        }
    }

    pub(crate) fn show(&mut self, ctx: &Context) -> Outcome {
        self.open(ctx);
        if let Some(done) = self.written(ctx) {
            return done;
        }
        let screen = ctx.content_rect().size();
        let width = modal::fit_width((screen.x * 0.9).clamp(320.0, 900.0), screen.x);
        let inner = (width - 32.0).max(64.0);
        let busy = self.writing.is_some();
        let ready = self.preview.is_some() && !busy;
        let mut choice = None;
        let ((), closed) = modal::show_pinned(
            ctx,
            "zalor-video-editor",
            t("video_edit.title"),
            width,
            true,
            |ui, room| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(pad::XL, 0))
                    .show(ui, |ui| {
                        ui.set_width(inner);
                        ui.add_space(space::M);
                        if let Some(e) = &self.error {
                            ui.label(tf("video_edit.failed", &[("e", e.as_str())]));
                        } else if let Some(preview) = &mut self.preview {
                            preview.ui(ui, inner, room);
                        }
                        if busy {
                            ui.label(t("video_edit.preparing"));
                        }
                        ui.add_space(space::M);
                    });
            },
            |ui| choice = Footer::new(t("common.send")).enabled(ready).show(ui),
        );
        match choice {
            Some(Choice::Confirm) => self.send(),
            Some(Choice::Cancel) => return Outcome::Cancel,
            None => {}
        }
        if closed {
            return Outcome::Cancel;
        }
        Outcome::Open
    }
}

fn clock(ms: u64) -> String {
    format_duration(u32::try_from(ms / 1000).unwrap_or(u32::MAX))
}

impl Preview {
    fn upload(&mut self, ctx: &Context) {
        self.player.poll();
        if self.player.generation() != self.shown
            && let Some(frame) = self.player.frame()
        {
            self.shown = frame.generation;
            let image = ColorImage::from_rgba_unmultiplied(
                [frame.width as usize, frame.height as usize],
                &frame.rgba,
            );
            match &mut self.texture {
                Some(h) if h.size() == image.size => h.set(image, TextureOptions::LINEAR),
                _ => {
                    self.texture = crate::texture::load(
                        ctx,
                        "video-edit-frame",
                        image,
                        TextureOptions::LINEAR,
                    );
                }
            }
        }
        if self.player.is_playing() {
            // Only the chosen part plays, over and over.
            if self.player.position_ms() >= self.part.end {
                self.player.seek_ms(self.part.start);
            }
            ctx.request_repaint_after(Duration::from_millis(33));
        }
    }

    fn ui(&mut self, ui: &mut Ui, width: f32, room: f32) {
        self.upload(ui.ctx());
        let target = input_mode::target(ui.ctx(), 32.0);
        if modal::is_low(room, width) {
            // On a phone held sideways the picture goes beside the controls.
            ui.horizontal_top(|ui| {
                let side = modal::side_column(width);
                ui.vertical(|ui| {
                    ui.set_width(side);
                    self.controls(ui, side, target);
                });
                let rest = ui.available_width();
                self.picture(ui, vec2(rest, (room - space::XL).max(80.0)));
            });
        } else {
            // Under the picture: the bar, two lines of buttons and two of text.
            let height = (room - 3.0 * target - 100.0).clamp(80.0, 480.0);
            self.picture(ui, vec2(width, height));
            ui.add_space(space::S);
            self.controls(ui, width, target);
        }
    }

    fn picture(&mut self, ui: &mut Ui, size: Vec2) {
        let (area, tap) = ui.allocate_exact_size(size, Sense::CLICK);
        if let Some(texture) = &self.texture {
            let size = texture.size_vec2();
            let scale = (area.width() / size.x).min(area.height() / size.y);
            egui::Image::new(texture)
                .paint_at(ui, Rect::from_center_size(area.center(), size * scale));
        }
        if tap.clicked() {
            self.toggle();
        }
    }

    fn controls(&mut self, ui: &mut Ui, width: f32, target: f32) {
        // The play button names the key.
        if ui.memory(egui::Memory::focused).is_none()
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Space))
        {
            self.toggle();
        }
        self.bar(ui, width, target);
        ui.label(tf(
            "video_edit.kept",
            &[
                ("from", &clock(self.part.start)),
                ("to", &clock(self.part.end)),
            ],
        ));
        ui.label(tf(
            "video_edit.cover_at",
            &[("at", &clock(self.part.cover))],
        ));
        ui.horizontal_wrapped(|ui| {
            let now = self.player.position_ms();
            let play = if self.player.is_playing() {
                t("video.pause")
            } else {
                t("video.play")
            };
            if Button::secondary(play).show(ui).clicked() {
                self.toggle();
            }
            if Button::secondary(t("video_edit.start_here"))
                .show(ui)
                .clicked()
            {
                self.part.set_start(now);
                self.part.snap_start(&self.keys);
            }
            if Button::secondary(t("video_edit.end_here"))
                .show(ui)
                .clicked()
            {
                self.part.set_end(now);
            }
            if Button::secondary(t("video_edit.cover_here"))
                .show(ui)
                .clicked()
            {
                self.part.set_cover(now);
            }
        });
    }

    fn toggle(&mut self) {
        if !self.player.is_playing() {
            let now = self.player.position_ms();
            if now < self.part.start || now >= self.part.end {
                self.player.seek_ms(self.part.start);
            }
        }
        self.player.toggle();
    }

    /// The whole video as a track: the kept part, a handle at each end of it, the cover and
    /// where the preview is.
    fn bar(&mut self, ui: &mut Ui, width: f32, target: f32) {
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(width, target), Sense::click_and_drag());
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Slider, true, t("video_edit.range"))
        });
        let handle = space::M;
        let track = Rect::from_min_max(
            pos2(rect.min.x + handle, rect.center().y - space::XS),
            pos2(rect.max.x - handle, rect.center().y + space::XS),
        );
        let total = self.part.total.max(1);
        #[expect(clippy::cast_precision_loss, reason = "milliseconds of a video")]
        let x_of = |ms: u64| track.min.x + track.width() * (ms as f32 / total as f32);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss,
            reason = "a fraction of the length"
        )]
        let ms_at =
            |x: f32| (((x - track.min.x) / track.width()).clamp(0.0, 1.0) * total as f32) as u64;
        if let Some(at) = response.interact_pointer_pos() {
            if response.drag_started() || response.clicked() {
                let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(at);
                self.grab = Some(grab_at(
                    origin.x,
                    x_of(self.part.start),
                    x_of(self.part.end),
                    target / 2.0,
                ));
                self.player.pause();
            }
            if (response.dragged() || response.clicked() || response.drag_started())
                && let Some(grab) = self.grab
            {
                let ms = ms_at(at.x);
                let show = match grab {
                    Grab::Start => {
                        self.part.set_start(ms);
                        self.part.snap_start(&self.keys);
                        self.part.start
                    }
                    Grab::End => {
                        self.part.set_end(ms);
                        self.part.end
                    }
                    Grab::Playhead => ms,
                };
                self.player.seek_ms(show);
            }
        }
        if response.has_focus() {
            let (left, right) = ui.input(|i| {
                (
                    i.key_pressed(Key::ArrowLeft),
                    i.key_pressed(Key::ArrowRight),
                )
            });
            let now = self.player.position_ms();
            if left {
                self.player.seek_ms(now.saturating_sub(STEP_MS));
            }
            if right {
                self.player.seek_ms((now + STEP_MS).min(total));
            }
        }
        let round = CornerRadius::same(radius::HAIR);
        let visuals = ui.visuals();
        let painter = ui.painter();
        painter.rect_filled(track, round, visuals.widgets.inactive.bg_fill);
        let kept = Rect::from_min_max(
            pos2(x_of(self.part.start), track.min.y),
            pos2(x_of(self.part.end), track.max.y),
        );
        painter.rect_filled(kept, round, visuals.selection.bg_fill);
        let strong = visuals.strong_text_color();
        for ms in [self.part.start, self.part.end] {
            let knob = Rect::from_center_size(
                pos2(x_of(ms), rect.center().y),
                vec2(handle, rect.height() - space::S),
            );
            painter.rect_filled(knob, round, visuals.selection.stroke.color);
        }
        painter.circle_filled(
            pos2(x_of(self.part.cover), rect.min.y + space::XS),
            space::XS,
            strong,
        );
        let now = x_of(self.player.position_ms().min(total));
        painter.vline(now, rect.y_range(), egui::Stroke::new(2.0, strong));
    }
}

#[cfg(test)]
mod tests {
    use zalor_video::testing::{TempClip, sample_clip};

    use super::*;

    #[test]
    fn the_ends_keep_their_order_and_the_cover_stays_inside() {
        let mut part = Part::whole(10_000);
        assert!(!part.trimmed());
        part.set_start(9_900);
        assert_eq!((part.start, part.cover), (9_000, 9_000));
        part.set_start(2_000);
        part.set_end(100);
        assert_eq!((part.start, part.end, part.cover), (2_000, 3_000, 3_000));
        part.set_end(99_000);
        part.set_cover(0);
        assert_eq!((part.end, part.cover), (10_000, 2_000));
        assert!(part.trimmed());
        assert_eq!(grab_at(12.0, 10.0, 200.0, 20.0), Grab::Start);
        assert_eq!(grab_at(190.0, 10.0, 200.0, 20.0), Grab::End);
        assert_eq!(grab_at(100.0, 10.0, 200.0, 20.0), Grab::Playhead);
    }

    #[test]
    fn the_start_shown_is_where_the_sent_file_starts() {
        // Two seconds, a key frame each half second.
        let source = TempClip::new(&sample_clip(20, 10, 5, false));
        let keys = key_times(&Clip::open(source.path()).unwrap());
        assert_eq!(keys, [0, 500, 1_000, 1_500]);
        let mut part = Part::whole(2_000);
        part.set_start(1_400);
        part.snap_start(&keys);
        assert_eq!(part.start, 1_000);
        let (file, _) = write_part(source.path(), part).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = file
                .parent()
                .unwrap()
                .metadata()
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        remove_copy(&file);
    }

    #[test]
    fn a_copy_nobody_took_goes_with_the_dialog() {
        let source = TempClip::new(&sample_clip(20, 10, 5, false));
        let part = Part {
            start: 500,
            ..Part::whole(2_000)
        };
        let (file, _) = write_part(source.path(), part).unwrap();
        let mut edit = VideoEdit::new(&ConvId::new("u:1"), vec![source.path().to_path_buf()]);
        let (tx, rx) = mpsc::channel();
        let video = sendable(&file).unwrap();
        tx.send(Ok((file.clone(), video, 0))).unwrap();
        edit.writing = Some(rx);
        drop(edit);
        assert!(!file.exists());
    }

    #[test]
    fn a_part_is_written_as_its_own_file_with_the_cover_moved_along() {
        // Two seconds, a key frame each half second.
        let source = TempClip::new(&sample_clip(20, 10, 5, false));
        let whole = Part::whole(2_000);
        let (file, cover) = write_part(source.path(), whole).unwrap();
        assert_eq!((file.as_path(), cover), (source.path(), 0));
        let part = Part {
            start: 700,
            end: 1_900,
            cover: 1_200,
            total: 2_000,
        };
        let (file, cover) = write_part(source.path(), part).unwrap();
        assert_ne!(file, source.path());
        assert_eq!(cover, 700, "the file starts at the key frame at 500");
        assert!(Clip::open(&file).unwrap().info.duration_ms < 1_600);
        remove_copy(&file);
        assert!(!file.exists() && !file.parent().unwrap().exists());
    }

    #[test]
    fn what_cannot_be_opened_is_said_and_the_queue_goes_on() {
        let mut edit = VideoEdit::new(
            &ConvId::new("u:1"),
            vec!["/nonexistent.mp4".into(), "/b.mp4".into()],
        );
        // The header is read on a thread of its own.
        let ctx = Context::default();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while edit.error.is_none() && std::time::Instant::now() < deadline {
            edit.open(&ctx);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(edit.error.is_some() && edit.preview.is_none());
        assert!(edit.next() && edit.error.is_none());
        assert_eq!(edit.path(), Path::new("/b.mp4"));
        assert!(!edit.next());
    }

    /// The header is read on a thread, which a busy machine may run late.
    fn wait_for_preview(edit: &mut VideoEdit, ctx: &Context) {
        let started = std::time::Instant::now();
        while edit.preview.is_none() {
            assert!(edit.error.is_none(), "{:?}", edit.error);
            assert!(started.elapsed().as_secs() < 30, "the video did not open");
            edit.open(ctx);
            std::thread::yield_now();
        }
    }

    #[test]
    fn the_dialog_draws_at_every_size_and_hands_over_the_trimmed_file() {
        let source = TempClip::new(&sample_clip(20, 10, 5, false));
        for size in [
            vec2(320.0, 568.0),
            vec2(360.0, 800.0),
            vec2(800.0, 360.0),
            vec2(768.0, 1024.0),
            vec2(1280.0, 800.0),
        ] {
            let ctx = Context::default();
            crate::fonts::install(&ctx);
            crate::theme::apply(&ctx);
            let mut edit = VideoEdit::new(&ConvId::new("u:1"), vec![source.path().to_path_buf()]);
            for _ in 0..3 {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| {
                    assert_eq!(edit.show(ui.ctx()), Outcome::Open);
                });
                out.textures_delta.clear();
            }
            wait_for_preview(&mut edit, &ctx);
            let preview = edit.preview.as_mut().expect("the video opened");
            preview.part.set_start(1_000);
            edit.send();
            let file = loop {
                match edit.written(&ctx) {
                    Some(Outcome::Send { file, .. }) => break file,
                    Some(other) => panic!("{other:?}"),
                    None => std::thread::yield_now(),
                }
            };
            assert_ne!(file, source.path());
            remove_copy(&file);
        }
    }

    #[test]
    fn space_plays_and_pauses_as_the_button_says() {
        let source = TempClip::new(&sample_clip(20, 10, 5, false));
        let ctx = Context::default();
        crate::fonts::install(&ctx);
        let mut edit = VideoEdit::new(&ConvId::new("u:1"), vec![source.path().to_path_buf()]);
        wait_for_preview(&mut edit, &ctx);
        for press in [false, false, true] {
            let mut input = egui::RawInput::default();
            if press {
                input.events.push(egui::Event::Key {
                    key: Key::Space,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            let mut out = ctx.run_ui(input, |ui| {
                edit.show(ui.ctx());
            });
            out.textures_delta.clear();
        }
        assert!(edit.preview.as_ref().unwrap().player.is_playing());
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_video_editor_fits() {
        let mut edit = VideoEdit::new(
            &zalor_model::ConvId::new("u:2"),
            vec![std::env::temp_dir().join("zalor-no-such-video.mp4")],
        );
        fits_a_finger("zalor-video-editor", |ui| {
            edit.show(ui.ctx());
        });
    }
}
