//! The empty state of the main window: the welcome carousel the official client shows while no
//! conversation is open (docs/ui-reference.md §2 S2). A title and intro, a rotating feature
//! card with a generic illustration drawn from shapes (zalor has no artwork of the official
//! client), a "Learn more" button, a row of dots and a chevron on each side. The card turns by
//! itself every few seconds; the dots, the chevrons and a sideways swipe turn it by hand. In a
//! narrow area the columns narrow with it, and a short one scrolls.

use crate::tokens::radius;
use egui::text::{LayoutJob, TextFormat};
use egui::{Align, Color32, CornerRadius, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2, vec2};

use crate::components::button::Button;
use crate::components::icon_button::IconButton;
use crate::components::scroll::finger_scroll;
use crate::i18n::t;
use crate::theme::{self, Palette};
use crate::tokens::{space, text};
use crate::{icons, input_mode};

/// The pages of the carousel: (title key, text key). The illustration follows the page number.
const PAGES: [(&str, &str); 6] = [
    ("welcome.p1_title", "welcome.p1_text"),
    ("welcome.p2_title", "welcome.p2_text"),
    ("welcome.p3_title", "welcome.p3_text"),
    ("welcome.p4_title", "welcome.p4_text"),
    ("welcome.p5_title", "welcome.p5_text"),
    ("welcome.p6_title", "welcome.p6_text"),
];

/// How long a page stays before the carousel turns it.
const TURN_AFTER: f64 = 6.0;

/// Offsets from the vertical centre of the area, in points (the reference's 931 px window).
const TITLE_Y: f32 = -299.0;
const INTRO_Y: f32 = -255.0;
const ART_TOP: f32 = -116.0;
const CARD_TITLE_Y: f32 = 129.0;
const CARD_TEXT_Y: f32 = 162.0;
const BUTTON_Y: f32 = 184.0;
const DOTS_Y: f32 = 299.0;
const ARROW_Y: f32 = 72.0;
/// How far the chevrons sit from the left and right edge of the area.
const ARROW_INSET: f32 = 66.0;
/// The same in an area narrower than [`NARROW`].
const ARROW_INSET_NARROW: f32 = 24.0;
const NARROW: f32 = 600.0;
/// The least height the offsets above fit in; a shorter area scrolls.
const HEIGHT: f32 = 660.0;
/// The illustration is this wide; a narrower area leaves it out.
const ART_WIDTH: f32 = 340.0;
/// How far a drag has to go sideways to turn the page.
const SWIPE: f32 = 40.0;

/// Where the carousel is: the page shown and when it was shown.
#[derive(Clone, Copy)]
struct Turn {
    page: usize,
    since: f64,
}

/// Text with `**bold**` parts, centred in `width`, as a galley.
fn rich(
    ui: &Ui,
    text: &str,
    size: f32,
    color: Color32,
    width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = LayoutJob::default();
    for (i, part) in text.split("**").enumerate() {
        let font = if i % 2 == 1 {
            theme::semibold(size)
        } else {
            theme::regular(size)
        };
        job.append(
            part,
            0.0,
            TextFormat {
                font_id: font,
                color,
                line_height: Some(size * 1.5),
                ..TextFormat::default()
            },
        );
    }
    job.wrap.max_width = width;
    job.halign = Align::Center;
    ui.painter().layout_job(job)
}

/// Paints `galley` with its top edge at `top`, centred on `cx`.
fn centered(ui: &Ui, galley: std::sync::Arc<egui::Galley>, cx: f32, top: f32) {
    ui.painter().galley(
        Pos2::new(cx - galley.rect.center().x, top),
        galley,
        Color32::PLACEHOLDER,
    );
}

/// Draws the carousel into the whole of `ui`.
pub fn show(ui: &mut Ui) {
    let scrolled = egui::ScrollArea::vertical()
        .id_salt("zalor-welcome")
        .auto_shrink(false)
        .show(ui, |ui| {
            let size = vec2(
                ui.available_width(),
                ui.available_height().max(theme::scaled(HEIGHT)),
            );
            let (area, _) = ui.allocate_exact_size(size, Sense::hover());
            carousel(ui, area);
        });
    finger_scroll(ui, &scrolled);
}

/// The page turns only for somebody to see it: behind another window it rests, and asks for no
/// frames.
fn turn_when_watched(ui: &Ui, now: f64, turn: &mut Turn) {
    let watched = crate::gif_anim::window_shown(ui.ctx())
        && ui.input(|i| i.viewport().focused) != Some(false);
    if !watched {
        return;
    }
    if now - turn.since >= TURN_AFTER {
        *turn = Turn {
            page: (turn.page + 1) % PAGES.len(),
            since: now,
        };
    }
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_secs_f64(TURN_AFTER));
}

#[expect(clippy::too_many_lines, reason = "one page, top to bottom")]
fn carousel(ui: &mut Ui, area: Rect) {
    let p = theme::palette(ui);
    let (cx, cy) = (area.center().x, area.center().y);
    // The offsets grow with the system's text size, as the text between them does.
    let k = theme::scaled(1.0);
    let room = (area.width() - 2.0 * space::XL).max(120.0);
    let now = ui.input(|i| i.time);
    let id = egui::Id::NULL.with("zalor-welcome-carousel");
    let mut turn = ui.ctx().data(|d| d.get_temp::<Turn>(id)).unwrap_or(Turn {
        page: 0,
        since: now,
    });
    turn_when_watched(ui, now, &mut turn);
    // Under the buttons, so they keep their clicks.
    let swipe = ui.interact(area, id.with("swipe"), Sense::DRAG);
    let mut next = swiped(ui, &swipe, id).map(|step| (turn.page + step) % PAGES.len());

    // The title and the intro.
    let (title_key, text_key) = PAGES[turn.page];
    crate::components::say(ui, id.with("said"), area, || {
        ["welcome.title", "welcome.intro", title_key, text_key]
            .map(t)
            .join(". ")
    });
    let title = rich(ui, t("welcome.title"), 23.0, p.text, room.min(560.0));
    centered(ui, title, cx, cy + TITLE_Y * k - 14.0);
    let intro = rich(ui, t("welcome.intro"), text::BODY, p.text, room.min(420.0));
    centered(ui, intro, cx, cy + INTRO_Y * k - 10.0);

    // The illustration, then the page's title, text and button.
    if area.width() >= ART_WIDTH {
        paint_art(ui, p, Pos2::new(cx, cy + ART_TOP * k), turn.page);
    }
    let heading = p.primary;
    let galley = rich(ui, t(title_key), text::HEADLINE, heading, room);
    centered(ui, galley, cx, cy + CARD_TITLE_Y * k - 13.0);
    let blurb = rich(ui, t(text_key), text::BODY, p.text, room.min(760.0));
    let blurb_bottom = cy + CARD_TEXT_Y * k - 11.0 + blurb.size().y;
    centered(ui, blurb, cx, cy + CARD_TEXT_Y * k - 11.0);
    let side = input_mode::target(ui.ctx(), 32.0);
    let button = Rect::from_center_size(
        Pos2::new(
            cx,
            (cy + BUTTON_Y * k + 16.0).max(blurb_bottom + side / 2.0),
        ),
        vec2(116.0, side),
    );
    // Nothing to open yet.
    let button = ui
        .put(button, Button::secondary(t("welcome.learn_more")))
        .rect;

    // The dots, then the chevrons.
    let dot = input_mode::target(ui.ctx(), 22.0);
    let dots_y = (cy + DOTS_Y * k).max(button.max.y + dot / 2.0);
    for (i, (title, _)) in PAGES.iter().enumerate() {
        #[expect(clippy::cast_precision_loss, reason = "six dots")]
        let at = Pos2::new(cx + (i as f32 - 2.5) * dot, dots_y);
        let hit = Rect::from_center_size(at, Vec2::splat(dot));
        let response = ui
            .interact(hit, id.with(("dot", i)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Tab, true, i == turn.page, t(title))
        });
        crate::components::focus_ring(ui, &response, hit, 4.0, p.primary);
        if i == turn.page {
            ui.painter().circle_filled(at, 4.0, p.primary);
        } else {
            ui.painter().circle_filled(at, 3.5, dot_grey(p));
        }
        if response.clicked() {
            next = Some(i);
        }
    }
    let inset = if area.width() < NARROW {
        ARROW_INSET_NARROW
    } else {
        ARROW_INSET
    };
    for (dx, icon, hint, step) in [
        (
            inset - area.width() / 2.0,
            icons::CARET_LEFT,
            "shortcuts.viewer_previous",
            PAGES.len() - 1,
        ),
        (
            area.width() / 2.0 - inset,
            icons::CARET_RIGHT,
            "shortcuts.viewer_next",
            1,
        ),
    ] {
        let at = Pos2::new(cx + dx, cy + ARROW_Y * k);
        let hit = Rect::from_center_size(at, Vec2::splat(input_mode::target(ui.ctx(), 40.0)));
        let arrow = IconButton::new(icon, t(hint))
            .size(40.0)
            .color(Some(p.primary));
        if ui.put(hit, arrow).clicked() {
            next = Some((turn.page + step) % PAGES.len());
        }
    }
    if let Some(page) = next {
        turn = Turn { page, since: now };
    }
    ui.ctx().data_mut(|d| d.insert_temp(id, turn));
}

/// How many pages on a finished sideways drag turns: 1 for a swipe to the left, the whole
/// round less one for a swipe to the right.
fn swiped(ui: &Ui, swipe: &egui::Response, id: egui::Id) -> Option<usize> {
    let moved = id.with("moved");
    if swipe.dragged() {
        let dx = swipe.drag_delta().x;
        ui.data_mut(|d| *d.get_temp_mut_or_default::<f32>(moved) += dx);
    }
    if !swipe.drag_stopped() {
        return None;
    }
    let dx: f32 = ui.data_mut(|d| d.remove_temp(moved)).unwrap_or_default();
    (dx.abs() >= SWIPE).then(|| if dx < 0.0 { 1 } else { PAGES.len() - 1 })
}

fn dot_grey(p: &Palette) -> Color32 {
    p.divider
}

/// The generic illustration: a window card with placeholder lines on the left, four coloured
/// badges joined to a pill on the right. The page number turns the colours.
#[expect(clippy::too_many_lines, reason = "one illustration made of shapes")]
fn paint_art(ui: &Ui, p: &Palette, top_center: Pos2, page: usize) {
    let dark = ui.visuals().dark_mode;
    let painter = ui.painter();
    let origin = top_center + vec2(-175.0, 0.0);
    let at = |x: f32, y: f32| origin + vec2(x, y);
    let soft = if dark {
        Color32::from_rgb(0x2a, 0x3a, 0x55)
    } else {
        Color32::from_rgb(0xdc, 0xea, 0xff)
    };
    let line = if dark {
        Color32::from_rgb(0x3b, 0x4a, 0x63)
    } else {
        Color32::from_rgb(0xc9, 0xd8, 0xf0)
    };

    // The window card: an accent strip, a header row with a dot, placeholder lines.
    let card = Rect::from_min_size(at(2.0, 15.0), vec2(141.0, 152.0));
    painter.rect_filled(card, CornerRadius::same(radius::HAIR), soft);
    painter.rect_filled(
        Rect::from_min_size(card.min, vec2(5.0, card.height())),
        CornerRadius::same(radius::HAIR),
        p.primary.gamma_multiply(0.75),
    );
    painter.circle_filled(
        card.min + vec2(24.0, 14.0),
        5.0,
        Color32::from_rgb(0xf0, 0x6a, 0x4d),
    );
    for (i, w) in [44.0, 30.0].into_iter().enumerate() {
        #[expect(clippy::cast_precision_loss, reason = "two lines")]
        let y = card.min.y + 11.0 + i as f32 * 8.0;
        painter.rect_filled(
            Rect::from_min_size(Pos2::new(card.min.x + 34.0, y), vec2(w, 3.0)),
            CornerRadius::same(radius::HAIR),
            line,
        );
    }
    for (i, w) in [96.0, 110.0, 80.0, 104.0].into_iter().enumerate() {
        #[expect(clippy::cast_precision_loss, reason = "four lines")]
        let y = card.min.y + 38.0 + i as f32 * 14.0;
        painter.rect_filled(
            Rect::from_min_size(Pos2::new(card.min.x + 18.0, y), vec2(w, 5.0)),
            CornerRadius::same(radius::HAIR),
            line,
        );
    }

    // A person made of two shapes, in front of the card.
    let skin = Color32::from_rgb(0xf3, 0xc9, 0xa8);
    let coat = Color32::from_rgb(0xf0, 0x6a, 0x4d);
    painter.rect_filled(
        Rect::from_min_size(at(38.0, 120.0), vec2(46.0, 56.0)),
        CornerRadius {
            nw: 22,
            ne: 22,
            sw: 2,
            se: 2,
        },
        coat,
    );
    painter.circle_filled(at(61.0, 108.0), 14.0, skin);
    painter.rect_filled(
        Rect::from_min_size(at(47.0, 92.0), vec2(28.0, 10.0)),
        CornerRadius {
            nw: 12,
            ne: 12,
            sw: 0,
            se: 0,
        },
        Color32::from_rgb(0x3a, 0x2a, 0x2a),
    );

    // The pill and the four badges.
    let hue = |c: Color32| rotate(c, page);
    let pill = Rect::from_center_size(at(151.0, 96.0), vec2(107.0, 26.0));
    let badges = [
        (hue(Color32::from_rgb(0xf5, 0xb8, 0x00)), 224.0, 17.0),
        (hue(Color32::from_rgb(0x2d, 0xc2, 0x6b)), 246.0, 70.0),
        (hue(Color32::from_rgb(0xf0, 0x6a, 0x4d)), 247.0, 127.0),
        (hue(Color32::from_rgb(0x1e, 0x90, 0xff)), 224.0, 174.0),
    ];
    for (i, (color, x, y)) in badges.iter().enumerate() {
        let center = at(*x, *y);
        let dashes = Stroke::new(1.0, line);
        let from = Pos2::new(pill.right(), pill.center().y);
        let mid = Pos2::new(at(206.0, 0.0).x, from.y);
        painter.extend(Shape::dashed_line(
            &[
                from,
                mid,
                Pos2::new(mid.x, center.y),
                Pos2::new(center.x - 16.0, center.y),
            ],
            dashes,
            3.0,
            3.0,
        ));
        painter.circle_filled(center, 16.0, *color);
        painter.rect_filled(
            Rect::from_center_size(center, vec2(12.0, 10.0)),
            CornerRadius::same(radius::HAIR),
            Color32::WHITE,
        );
        let width = [36.0, 52.0, 44.0, 56.0][(i + page) % 4];
        painter.rect_filled(
            Rect::from_min_size(center + vec2(24.0, -3.0), vec2(width, 5.0)),
            CornerRadius::same(radius::HAIR),
            line,
        );
    }
    let fill = theme::palette_in(painter.ctx(), false).primary_fill;
    painter.rect_filled(pill, CornerRadius::same(radius::LARGE), fill);
    painter.rect_filled(
        Rect::from_center_size(pill.center(), vec2(50.0, 5.0)),
        CornerRadius::same(radius::HAIR),
        Color32::from_white_alpha(230),
    );
    painter.rect_stroke(
        card,
        CornerRadius::same(radius::HAIR),
        Stroke::new(1.0, line),
        egui::StrokeKind::Inside,
    );
}

/// `color` with its channels rotated `page` places, so each page has its own palette.
fn rotate(color: Color32, page: usize) -> Color32 {
    let [r, g, b, a] = color.to_array();
    match page % 3 {
        1 => Color32::from_rgba_unmultiplied(g, b, r, a),
        2 => Color32::from_rgba_unmultiplied(b, r, g, a),
        _ => color,
    }
}

#[cfg(test)]
mod accent_tests {
    use crate::look::Accent;

    #[test]
    fn the_button_takes_the_users_accent() {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        crate::theme::use_accent(&ctx, Accent::Rose);
        let want = crate::theme::palette_with(false, Accent::Rose).primary_fill;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            ..egui::RawInput::default()
        };
        let mut out = ctx.run_ui(input, super::show);
        out.textures_delta.clear();
        let filled = out
            .shapes
            .iter()
            .any(|s| matches!(&s.shape, egui::Shape::Rect(r) if r.fill == want));
        assert!(filled);
    }
}
