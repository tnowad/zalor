//! The stage's parts: control buttons, video textures and tile layouts.
#![allow(clippy::wildcard_imports, reason = "one module kept in several files")]

use super::*;

/// A button of the control row or of its overflow menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Control {
    Camera,
    Mute,
    /// The loudspeaker, an icon-only toggle (platforms with [`call_controls`]).
    Speaker,
    /// The other camera (the same platforms).
    Flip,
    Hold,
    Share,
    Add,
    Leave,
    Chats,
    /// The small always-on-top window (desktop).
    PopOut,
    Fullscreen,
    View,
    Snapshot,
    /// The "Sound and notes" panel.
    Tools,
}

impl Control {
    /// Which buttons stay in the row when not all fit: the lowest first.
    pub(super) fn rank(self) -> u8 {
        match self {
            Self::Leave => 0,
            Self::Mute => 1,
            Self::Speaker => 2,
            Self::Camera => 3,
            Self::Tools => 7,
            Self::Chats | Self::PopOut => 4,
            Self::Hold => 5,
            Self::Share => 6,
            Self::Add => 7,
            Self::Fullscreen => 8,
            Self::View => 9,
            Self::Snapshot => 10,
            Self::Flip => 11,
        }
    }
}

/// Which of the buttons `(rank, width)` stay in a row `room` wide with `gap` between them; the
/// rest go into a menu behind a button `more` wide. All `true` when everything fits.
pub(super) fn inline(buttons: &[(u8, f32)], room: f32, gap: f32, more: f32) -> Vec<bool> {
    let widths: f32 = buttons.iter().map(|b| b.1 + gap).sum();
    if widths - gap <= room {
        return vec![true; buttons.len()];
    }
    let mut order: Vec<usize> = (0..buttons.len()).collect();
    order.sort_by_key(|&i| buttons[i].0);
    let mut kept = vec![false; buttons.len()];
    let mut used = more;
    for i in order {
        used += buttons[i].1 + gap;
        if used > room {
            break;
        }
        kept[i] = true;
    }
    kept
}

/// A button in the control row; the loudspeaker is an icon, `label` its name.
pub(super) fn control_button(
    ui: &mut Ui,
    control: Control,
    label: &str,
    fill: Color32,
    size: Vec2,
) -> egui::Response {
    if control != Control::Speaker {
        return ui.add(filled(label, fill).min_size(size));
    }
    let on = call_controls().is_some_and(|c| (c.speaker_on)());
    ui.add(
        IconButton::new(icons::SPEAKER_HIGH, label)
            .size(32.0)
            .overlay()
            .round()
            .active(on),
    )
}

/// The button behind which the controls with no room in the row wait; returns the one clicked.
pub(super) fn overflow_menu(ui: &mut Ui, rest: &[(Control, &str)], height: f32) -> Option<Control> {
    let mut clicked = None;
    let more = ui
        .add(
            filled(icons::DOTS_THREE, crate::tokens::overlay::FILL_STRONG)
                .min_size(vec2(height, height)),
        )
        .on_hover_text(t("viewer.more"));
    // The menu scrolls where the window is too short for it.
    let above = more.rect.top() - ui.ctx().content_rect().top() - 24.0;
    egui::Popup::menu(&more)
        .align(egui::RectAlign::TOP_END)
        .show(|ui| {
            ui.set_min_width(160.0);
            let scrolled = egui::ScrollArea::vertical()
                .max_height(above.max(height))
                .show(ui, |ui| {
                    crate::components::touch_rows(ui);
                    for &(control, label) in rest {
                        if ui.button(label).clicked() {
                            clicked = Some(control);
                        }
                    }
                });
            finger_scroll(ui, &scrolled);
        });
    clicked
}

/// The platform's own switches: nothing for the call engine to do.
pub(super) fn platform_switch(control: Control) {
    let Some(c) = call_controls() else { return };
    if control == Control::Speaker {
        (c.set_speaker)(!(c.speaker_on)());
    } else {
        (c.flip_camera)();
    }
}

/// A picture uploaded as a texture, and the feed generation it shows.
#[derive(Default)]
pub(super) struct Tex {
    generation: u64,
    pub(super) handle: Option<TextureHandle>,
}

impl Tex {
    pub(super) fn update(
        &mut self,
        ctx: &egui::Context,
        name: &str,
        feed: &VideoFeed,
        source: VideoSource,
    ) {
        let (generation, image) = feed.latest(source);
        if generation == self.generation {
            return;
        }
        self.generation = generation;
        let Some(image) = image else {
            self.handle = None;
            return;
        };
        if image.width == 0
            || image.height == 0
            || image.rgba.len() != image.width as usize * image.height as usize * 4
        {
            log::warn!("ignoring an empty video frame");
            self.handle = None;
            return;
        }
        let color = ColorImage::from_rgba_unmultiplied(
            [image.width as usize, image.height as usize],
            &image.rgba,
        );
        match &mut self.handle {
            Some(h) if h.size() == color.size => h.set(color, TextureOptions::LINEAR),
            _ => self.handle = crate::texture::load(ctx, name, color, TextureOptions::LINEAR),
        }
    }

    pub(super) fn size(&self) -> Option<Vec2> {
        self.handle.as_ref().map(TextureHandle::size_vec2)
    }
}

/// Where things go on the stage.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StageLayout {
    /// The peer's picture, fitted (letterboxed) into the area above the controls.
    pub remote: Option<Rect>,
    /// Our picture in the bottom-right corner, above the controls.
    pub pip: Option<Rect>,
    /// The control row.
    pub controls: Rect,
}

/// Lays out a stage of `stage` for a peer picture of `remote` pixels and ours of `local`.
pub fn layout(stage: Rect, remote: Option<Vec2>, local: Option<Vec2>) -> StageLayout {
    let controls = Rect::from_min_max(
        pos2(
            stage.min.x,
            (stage.max.y - CONTROLS_HEIGHT).max(stage.min.y),
        ),
        stage.max,
    );
    let area = Rect::from_min_max(stage.min, pos2(stage.max.x, controls.min.y));
    let fit = |size: Vec2, into: Rect| -> Rect {
        if size.x <= 0.0 || size.y <= 0.0 || into.width() <= 0.0 || into.height() <= 0.0 {
            return Rect::from_center_size(into.center(), Vec2::ZERO);
        }
        let k = (into.width() / size.x).min(into.height() / size.y);
        Rect::from_center_size(into.center(), size * k)
    };
    let remote = remote.map(|s| fit(s, area));
    let pip = local.map(|s| {
        let aspect = if s.x > 0.0 && s.y > 0.0 {
            s.x / s.y
        } else {
            16.0 / 9.0
        };
        let mut w = (area.width() * 0.25).clamp(PIP_MIN, PIP_MAX);
        let mut h = w / aspect;
        // A tall window: keep the preview under half the height.
        let max_h = (area.height() * 0.4).max(1.0);
        if h > max_h {
            h = max_h;
            w = h * aspect;
        }
        let max = pos2(area.max.x - MARGIN, area.max.y - MARGIN);
        Rect::from_min_max(pos2(max.x - w, max.y - h), max)
    });
    StageLayout {
        remote,
        pip,
        controls,
    }
}

/// Lays out `n` equal tiles (16:9) in `area`: as many columns as the square root rounded up,
/// centred, with `GAP` between them. Empty for `n == 0`.
#[allow(clippy::cast_precision_loss)] // a handful of tiles
pub fn grid_layout(area: Rect, n: usize) -> Vec<Rect> {
    if n == 0 || area.width() <= 0.0 || area.height() <= 0.0 {
        return Vec::new();
    }
    // The column count that gives the biggest 16:9 tiles.
    let mut best = (1usize, 0.0f32);
    for cols in 1..=n {
        let rows = n.div_ceil(cols);
        let w = (area.width() - GAP * (cols as f32 - 1.0)) / cols as f32;
        let h = (area.height() - GAP * (rows as f32 - 1.0)) / rows as f32;
        let tile_w = w.min(h * 16.0 / 9.0).max(0.0);
        if tile_w > best.1 {
            best = (cols, tile_w);
        }
    }
    let (cols, tile_w) = best;
    let rows = n.div_ceil(cols);
    let tile = vec2(tile_w, tile_w * 9.0 / 16.0);
    let total_h = tile.y * rows as f32 + GAP * (rows as f32 - 1.0);
    let top = area.center().y - total_h / 2.0;
    (0..n)
        .map(|i| {
            let (r, c) = (i / cols, i % cols);
            let in_row = if r + 1 == rows { n - r * cols } else { cols };
            let row_w = tile.x * in_row as f32 + GAP * (in_row as f32 - 1.0);
            let left = area.center().x - row_w / 2.0;
            Rect::from_min_size(
                pos2(
                    left + c as f32 * (tile.x + GAP),
                    top + r as f32 * (tile.y + GAP),
                ),
                tile,
            )
        })
        .collect()
}

/// One big tile (the second of the `n`, the speaker) above a strip of the others, us first.
#[allow(clippy::cast_precision_loss)] // a handful of tiles
pub fn speaker_layout(area: Rect, n: usize) -> Vec<Rect> {
    if n < 3 {
        return grid_layout(area, n);
    }
    let strip_h = (area.height() * 0.25).min(140.0);
    let main = Rect::from_min_max(area.min, pos2(area.max.x, area.max.y - strip_h - GAP));
    let strip = Rect::from_min_max(pos2(area.min.x, area.max.y - strip_h), area.max);
    let small = grid_row(strip, n - 1);
    let big = grid_layout(main, 1);
    let mut out = Vec::with_capacity(n);
    out.extend(small.first());
    out.extend(big);
    out.extend(small.iter().skip(1));
    out
}

/// `n` 16:9 tiles in one row, centred in `area`.
#[allow(clippy::cast_precision_loss)] // a handful of tiles
fn grid_row(area: Rect, n: usize) -> Vec<Rect> {
    let count = n.max(1) as f32;
    let w = ((area.width() - GAP * (count - 1.0)) / count).min(area.height() * 16.0 / 9.0);
    let total = w * count + GAP * (count - 1.0);
    (0..n)
        .map(|i| {
            Rect::from_min_size(
                pos2(
                    area.center().x - total / 2.0 + i as f32 * (w + GAP),
                    area.center().y - w * 9.0 / 32.0,
                ),
                vec2(w, w * 9.0 / 16.0),
            )
        })
        .collect()
}

/// The monitors and windows the screen share picker offers.
#[cfg(all(
    feature = "screenshot",
    not(any(target_arch = "wasm32", target_os = "android"))
))]
pub fn screen_sources() -> Vec<ScreenSource> {
    let mut out = Vec::new();
    if let Ok(monitors) = xcap::Monitor::all() {
        for (i, m) in monitors.iter().enumerate() {
            let Ok(id) = m.id() else { continue };
            let name = m
                .friendly_name()
                .or_else(|_| m.name())
                .unwrap_or_else(|_| tf("call.screen_n", &[("n", &(i + 1).to_string())]));
            out.push(ScreenSource::Monitor { id, name });
        }
    }
    if let Ok(windows) = xcap::Window::all() {
        for w in windows {
            if w.is_minimized().unwrap_or(false) {
                continue;
            }
            let (Ok(id), Ok(title)) = (w.id(), w.title()) else {
                continue;
            };
            if !title.trim().is_empty() {
                out.push(ScreenSource::Window { id, title });
            }
        }
    }
    out
}

/// No screen capture in this build: nothing to share.
#[cfg(not(all(
    feature = "screenshot",
    not(any(target_arch = "wasm32", target_os = "android"))
)))]
pub fn screen_sources() -> Vec<ScreenSource> {
    Vec::new()
}
