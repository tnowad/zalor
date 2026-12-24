//! The photo editor and the screenshot tool at every size, with a mouse and under a finger: the
//! buttons stay on screen and never cover the picture, and a drag on the picture draws or
//! selects instead of scrolling.

use egui::accesskit::Role;
use egui::{Context, Event, Pos2, Rect, Vec2};
use image::{Rgba, RgbaImage};

use super::dialogs::{CropDialog, CropOutcome};
use super::editor::{EditOutcome, EditorDialog};
use crate::i18n::t;
use crate::input_mode::{self, InputMode};

/// A wide capture, a tall phone photo and a tiny picture.
const PICTURES: [(u32, u32); 3] = [(1920, 1080), (1080, 2400), (40, 20)];

fn context(mode: InputMode) -> Context {
    let ctx = Context::default();
    ctx.enable_accesskit();
    crate::fonts::install(&ctx);
    crate::theme::apply(&ctx);
    input_mode::set(&ctx, mode);
    ctx
}

fn run(
    ctx: &Context,
    size: Vec2,
    events: Vec<Event>,
    mut draw: impl FnMut(&Context),
) -> egui::FullOutput {
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
        events,
        max_texture_side: Some(8192),
        ..Default::default()
    };
    let mut out = ctx.run_ui(input, |ui| draw(ui.ctx()));
    out.textures_delta.clear();
    out
}

/// The picture: the largest mesh, whole and as far as its clip shows it.
fn picture(out: &egui::FullOutput) -> (Rect, Rect) {
    fn walk(shape: &egui::Shape, clip: Rect, best: &mut (Rect, Rect)) {
        match shape {
            egui::Shape::Mesh(mesh) => {
                let bounds = mesh.calc_bounds();
                if best.0 == Rect::NOTHING || bounds.area() > best.0.area() {
                    *best = (bounds, bounds.intersect(clip));
                }
            }
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, clip, best)),
            _ => {}
        }
    }
    let mut best = (Rect::NOTHING, Rect::NOTHING);
    for shape in &out.shapes {
        walk(&shape.shape, shape.clip_rect, &mut best);
    }
    best
}

fn button(out: &egui::FullOutput, label: &str) -> Rect {
    let update = out.platform_output.accesskit_update.as_ref().unwrap();
    let bounds = update
        .nodes
        .iter()
        .filter(|(_, node)| node.role() == Role::Button && node.label() == Some(label))
        .find_map(|(_, node)| node.bounds())
        .unwrap_or_else(|| panic!("no button {label:?}"));
    Rect::from_min_max(
        Pos2::new(bounds.x0 as f32, bounds.y0 as f32),
        Pos2::new(bounds.x1 as f32, bounds.y1 as f32),
    )
}

/// A press at `from`, a move to `to` and the release, as a mouse or as a finger sends them.
fn drag(mode: InputMode, from: Pos2, to: Pos2) -> Vec<Vec<Event>> {
    let pointer = |pos, pressed| Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let touch = |phase, pos| {
        (mode == InputMode::Touch).then_some(Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(1),
            phase,
            pos,
            force: None,
        })
    };
    let mid = from + (to - from) / 2.0;
    let frame = |a: Option<Event>, rest: Vec<Event>| a.into_iter().chain(rest).collect();
    vec![
        frame(
            touch(egui::TouchPhase::Start, from),
            vec![Event::PointerMoved(from), pointer(from, true)],
        ),
        frame(
            touch(egui::TouchPhase::Move, mid),
            vec![Event::PointerMoved(mid)],
        ),
        frame(
            touch(egui::TouchPhase::Move, to),
            vec![Event::PointerMoved(to)],
        ),
        frame(touch(egui::TouchPhase::End, to), vec![pointer(to, false)]),
        Vec::new(),
    ]
}

fn click(mode: InputMode, at: Pos2) -> Vec<Vec<Event>> {
    drag(mode, at, at)
}

/// The buttons are on screen and clear of what shows of the picture.
#[track_caller]
fn assert_clear(out: &egui::FullOutput, size: Vec2, labels: &[&str], what: &str) {
    let screen = Rect::from_min_size(Pos2::ZERO, size);
    let (whole, seen) = picture(out);
    assert!(
        seen.width() >= 30.0 && seen.height() >= 30.0,
        "{what}: the picture shows as {seen:?} of {whole:?}"
    );
    for label in labels {
        let at = button(out, label);
        assert!(screen.contains_rect(at), "{what}: {label:?} at {at:?}");
        assert!(
            !at.shrink(0.5).intersects(seen),
            "{what}: {label:?} at {at:?} covers the picture at {seen:?}"
        );
    }
}

/// How much of the picture's height shows without scrolling.
fn shown(out: &egui::FullOutput) -> f32 {
    let (whole, seen) = picture(out);
    seen.height().max(0.0) / whole.height()
}

/// The editor keeps its buttons off the picture and draws under both pointers.
fn editor_at(size: Vec2) {
    let mut report = Vec::new();
    for mode in [InputMode::Mouse, InputMode::Touch] {
        for (w, h) in PICTURES {
            let what = format!("editor {mode:?} {size:?} {w}x{h}");
            let ctx = context(mode);
            let original = RgbaImage::from_pixel(w, h, Rgba([20, 20, 20, 255]));
            let mut editor = EditorDialog::new(original);
            let mut draw = |ctx: &Context| {
                assert!(matches!(editor.show(ctx, "Send"), EditOutcome::Open));
            };
            let mut out = run(&ctx, size, Vec::new(), &mut draw);
            for _ in 0..5 {
                out = run(&ctx, size, Vec::new(), &mut draw);
            }
            assert_clear(&out, size, &["Send", t("common.cancel")], &what);
            let (whole, seen) = picture(&out);
            report.push(format!(
                "{what}: picture {:?} shown {:.2}",
                whole.size(),
                shown(&out)
            ));
            let before = editor.image().clone();
            let from = seen.min + seen.size() * 0.3;
            let to = seen.min + seen.size() * 0.7;
            let mut draw = |ctx: &Context| {
                let _ = editor.show(ctx, "Send");
            };
            let mut after = out;
            // A tap before it, as the one that opened the dialog.
            for events in click(mode, Pos2::new(2.0, 2.0)) {
                after = run(&ctx, size, events, &mut draw);
            }
            for events in drag(mode, from, to) {
                after = run(&ctx, size, events, &mut draw);
            }
            assert_eq!(
                picture(&after).0.min,
                whole.min,
                "{what}: the drag scrolled"
            );
            assert_ne!(editor.image(), &before, "{what}: nothing was drawn");
        }
    }
    println!("{}", report.join("\n"));
}

/// The crop tool keeps its buttons off the picture and selects under both pointers.
fn crop_tool_at(size: Vec2) {
    let mut report = Vec::new();
    for mode in [InputMode::Mouse, InputMode::Touch] {
        for (w, h) in PICTURES {
            let what = format!("crop {mode:?} {size:?} {w}x{h}");
            let ctx = context(mode);
            let image = RgbaImage::from_pixel(w, h, Rgba([20, 20, 20, 255]));
            let mut dialog = CropDialog::new(image);
            let mut hide = false;
            let mut outcome = None;
            let mut draw = |ctx: &Context| {
                if let CropOutcome::Send(_, got) = dialog.show(ctx, &mut hide) {
                    outcome = Some(got);
                }
            };
            let mut out = run(&ctx, size, Vec::new(), &mut draw);
            for _ in 0..5 {
                out = run(&ctx, size, Vec::new(), &mut draw);
            }
            let labels = [
                t("attach.send_selection"),
                t("attach.send_whole"),
                t("attach.retake"),
            ];
            assert_clear(&out, size, &labels, &what);
            let (whole, seen) = picture(&out);
            report.push(format!(
                "{what}: picture {:?} shown {:.2}",
                whole.size(),
                shown(&out)
            ));
            let from = seen.min + seen.size() * 0.2;
            let to = seen.min + seen.size() * 0.8;
            let mut after = out;
            // A tap before it, as the one that opened the dialog.
            for events in click(mode, Pos2::new(2.0, 2.0)) {
                after = run(&ctx, size, events, &mut draw);
            }
            for events in drag(mode, from, to) {
                after = run(&ctx, size, events, &mut draw);
            }
            assert_eq!(
                picture(&after).0.min,
                whole.min,
                "{what}: the drag scrolled"
            );
            let send = button(&after, t("attach.send_selection")).center();
            for events in click(mode, send) {
                run(&ctx, size, events, &mut draw);
            }
            let got = outcome.unwrap_or_else(|| panic!("{what}: no selection was sent"));
            assert!(got.0 < w && got.1 <= h, "{what}: sent {got:?}");
        }
    }
    println!("{}", report.join("\n"));
}

/// A test of each tool at each size, so that they run side by side: drawing on the large
/// pictures takes a debug build a while.
macro_rules! at_sizes {
    ($($name:ident: $width:literal x $height:literal,)*) => {$(
        mod $name {
            use egui::vec2;

            #[test]
            fn editor() {
                super::editor_at(vec2($width, $height));
            }

            #[test]
            fn crop_tool() {
                super::crop_tool_at(vec2($width, $height));
            }
        }
    )*};
}

at_sizes! {
    wide_568_320: 568.0 x 320.0,
    tall_320_568: 320.0 x 568.0,
    tall_360_800: 360.0 x 800.0,
    wide_800_360: 800.0 x 360.0,
    tall_768_1024: 768.0 x 1024.0,
    wide_1280_800: 1280.0 x 800.0,
}
