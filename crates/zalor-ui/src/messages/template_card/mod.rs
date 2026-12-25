//! Template messages as cards (docs/re/oa-templates.md), after the official client:
//!
//! - Official Account lists (`card--oa`): a banner picture (360 x 232 at most, cover-fit,
//!   rounded), the title and the text under it; then rows with a divider above, a 50 px square
//!   thumbnail on the left and the title beside it.
//! - E-cards: the background picture with a round avatar on it, the title and text, buttons.
//! - Widgets: the widget's own fallback text and its action buttons.
//! - Anything else: the generic card, picture, title, text, the link's host and buttons.
//!
//! Every part with a web link opens it on click, and known `action.*` parts run in the app
//! ([`crate::card_actions`]); the rest are drawn but do nothing. Layout happens once per row width ([`layout`]), painting from it.

use crate::input_mode;
use crate::tokens::{radius, text};
use std::sync::Arc;

use egui::text::LayoutJob;
use egui::{Color32, CornerRadius, Galley, Painter, Pos2, Rect, Stroke, Ui, Vec2, vec2};
use zalor_model::{CardAction, State, Template, TemplateKind};

use crate::theme::{self, Palette};
use crate::{avatar, icons, media};

/// Widest card (the official `card--oa` is 360 px).
pub(crate) const MAX_WIDTH: f32 = 360.0;
const BANNER_MAX: f32 = 232.0;
const ROW_THUMB: f32 = 50.0;
const BUTTON_H: f32 = 32.0;
const GAP: f32 = 6.0;
const AVATAR: f32 = 64.0;

/// One drawn piece, in card coordinates.
#[derive(Clone)]
enum Part {
    Picture { rect: Rect, url: String },
    Avatar { center: Pos2, url: String },
    Text { pos: Pos2, galley: Arc<Galley> },
    Divider { y: f32 },
    Button { rect: Rect, galley: Arc<Galley> },
}

zalo_redact::redacted_debug!(
    enum Part {
        Picture,
        Avatar,
        Text,
        Divider,
        Button,
    }
);

/// What a click on a part of a card does.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    Url(String),
    Action(CardAction),
}

fn target(url: Option<&String>, action: Option<&CardAction>) -> Option<Target> {
    url.map(|u| Target::Url(u.clone()))
        .or_else(|| action.map(|a| Target::Action(a.clone())))
}

/// A measured template card.
#[derive(Clone, Debug)]
pub(crate) struct TemplateLayout {
    pub size: Vec2,
    parts: Vec<Part>,
    /// Click targets, in card coordinates.
    links: Vec<(Rect, Target)>,
    /// A widget's downloaded layout ([`crate::widget_card`]), drawn at the card's top.
    widget: Option<crate::widget_card::Laid>,
}

fn text(
    painter: &Painter,
    text: &str,
    font: egui::FontId,
    color: Color32,
    width: f32,
    rows: usize,
) -> Option<Arc<Galley>> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    let mut job = LayoutJob::default();
    crate::emoji_art::append(&mut job, t, 0.0, &egui::TextFormat::simple(font, color));
    job.wrap.max_width = width;
    job.wrap.max_rows = rows;
    Some(painter.layout_job(job))
}

fn host(url: &str) -> String {
    url.split("://")
        .nth(1)
        .and_then(|rest| rest.split(['/', '?', '#']).next())
        .map(|h| h.trim_start_matches("www.").to_owned())
        .unwrap_or_default()
}

/// The width of a template card in a bubble whose content may be `max_width` wide.
pub(crate) fn width(max_width: f32) -> f32 {
    max_width.clamp(180.0, MAX_WIDTH)
}

struct Builder<'a> {
    painter: &'a Painter,
    p: &'a Palette,
    w: f32,
    y: f32,
    parts: Vec<Part>,
    links: Vec<(Rect, Target)>,
    widget: Option<crate::widget_card::Laid>,
}

impl Builder<'_> {
    fn picture(&mut self, url: &str, height: f32) {
        let rect = Rect::from_min_size(Pos2::new(0.0, self.y), vec2(self.w, height));
        self.parts.push(Part::Picture {
            rect,
            url: url.to_owned(),
        });
        self.y += height + GAP;
    }

    fn line(&mut self, x: f32, g: Option<Arc<Galley>>) -> Option<Rect> {
        let g = g?;
        let rect = Rect::from_min_size(Pos2::new(x, self.y), g.size());
        self.y += g.size().y + 2.0;
        self.parts.push(Part::Text {
            pos: rect.min,
            galley: g,
        });
        Some(rect)
    }

    fn title(&mut self, t: &str, rows: usize) -> Option<Rect> {
        let g = text(
            self.painter,
            t,
            theme::semibold(text::BODY),
            self.p.text,
            self.w,
            rows,
        );
        self.line(0.0, g)
    }

    fn body(&mut self, t: &str, rows: usize) -> Option<Rect> {
        let g = text(
            self.painter,
            t,
            theme::regular(text::SMALL),
            self.p.text_secondary,
            self.w,
            rows,
        );
        self.line(0.0, g)
    }

    fn buttons(&mut self, t: &Template) {
        let height = input_mode::target(self.painter.ctx(), BUTTON_H);
        for b in &t.buttons {
            self.y += 4.0;
            let target = target(b.url.as_ref(), b.action.as_ref());
            let color = if target.is_some() {
                self.p.primary
            } else {
                self.p.text
            };
            let Some(g) = text(
                self.painter,
                &b.label,
                theme::semibold(text::SMALL),
                color,
                self.w - 16.0,
                1,
            ) else {
                continue;
            };
            let rect = Rect::from_min_size(Pos2::new(0.0, self.y), vec2(self.w, height));
            if let Some(target) = target {
                self.links.push((rect, target));
            }
            self.parts.push(Part::Button { rect, galley: g });
            self.y += height;
        }
    }

    fn load_button(&mut self, url: &str) {
        let height = input_mode::target(self.painter.ctx(), BUTTON_H);
        let host = crate::widget_card::shown_host(url);
        let words = if crate::widget_card::failed(url) {
            "widget.load_failed"
        } else {
            "widget.load_from"
        };
        let label = crate::i18n::tf(words, &[("host", &host)]);
        self.y += 4.0;
        let Some(galley) = text(
            self.painter,
            &label,
            theme::semibold(text::SMALL),
            self.p.primary,
            self.w - 16.0,
            2,
        ) else {
            return;
        };
        let rect = Rect::from_min_size(Pos2::new(0.0, self.y), vec2(self.w, height));
        self.links
            .push((rect, Target::Url(format!("{LOAD_URL}{url}"))));
        self.parts.push(Part::Button { rect, galley });
        self.y += height;
    }

    fn finish(mut self) -> TemplateLayout {
        // Drop the gap after the last part.
        self.y = (self.y - 2.0).max(1.0);
        TemplateLayout {
            size: vec2(self.w, self.y),
            parts: self.parts,
            links: self.links,
            widget: self.widget,
        }
    }
}

/// Measures `t` for a card `width` wide.
#[expect(
    clippy::too_many_lines,
    clippy::many_single_char_names,
    reason = "one arm per template kind, over short geometry names"
)]
pub(crate) fn layout(painter: &Painter, p: &Palette, t: &Template, width: f32) -> TemplateLayout {
    let mut b = Builder {
        painter,
        p,
        w: width,
        y: 0.0,
        parts: Vec::new(),
        links: Vec::new(),
        widget: None,
    };
    let header = t.header.as_ref();
    match t.kind {
        TemplateKind::OaList | TemplateKind::Generic => {
            if let Some(h) = header {
                let start = b.y;
                if let Some(url) = &h.thumb_url {
                    let ratio = if t.kind == TemplateKind::OaList {
                        BANNER_MAX / MAX_WIDTH
                    } else {
                        0.52
                    };
                    b.picture(url, (width * ratio).min(BANNER_MAX).round());
                }
                b.title(&h.title, 3);
                b.body(&h.description, 8);
                if t.kind == TemplateKind::Generic
                    && let Some(url) = &h.url
                {
                    let g = text(
                        painter,
                        &host(url),
                        theme::regular(text::CAPTION),
                        p.text_secondary,
                        width,
                        1,
                    );
                    b.line(0.0, g);
                }
                if let Some(target) = target(h.url.as_ref(), h.action.as_ref()) {
                    let rect = Rect::from_min_max(Pos2::new(0.0, start), Pos2::new(width, b.y));
                    b.links.push((rect, target));
                }
            }
            for row in &t.rows {
                b.y += 4.0;
                b.parts.push(Part::Divider { y: b.y });
                b.y += 6.0;
                let start = b.y;
                let x = if row.thumb_url.is_some() {
                    ROW_THUMB + 10.0
                } else {
                    0.0
                };
                let title = text(
                    painter,
                    &row.title,
                    theme::regular(text::BODY),
                    p.text,
                    width - x,
                    2,
                );
                let th = title.as_ref().map_or(0.0, |g| g.size().y);
                let h = if row.thumb_url.is_some() {
                    ROW_THUMB.max(th)
                } else {
                    th
                };
                if let Some(url) = &row.thumb_url {
                    b.parts.push(Part::Picture {
                        rect: Rect::from_min_size(Pos2::new(0.0, start), Vec2::splat(ROW_THUMB)),
                        url: url.clone(),
                    });
                }
                if let Some(g) = title {
                    b.parts.push(Part::Text {
                        pos: Pos2::new(x, start + (h - th) / 2.0),
                        galley: g,
                    });
                }
                b.y = start + h + 2.0;
                if let Some(target) = target(row.url.as_ref(), row.action.as_ref()) {
                    let rect = Rect::from_min_max(Pos2::new(0.0, start), Pos2::new(width, b.y));
                    b.links.push((rect, target));
                }
            }
        }
        TemplateKind::Ecard => {
            if let Some(h) = header {
                let banner = (width * 0.56).round();
                if let Some(url) = &h.thumb_url {
                    b.picture(url, banner);
                }
                if let Some(url) = &t.avatar_url {
                    let cy = if h.thumb_url.is_some() {
                        banner / 2.0
                    } else {
                        b.y += AVATAR + GAP;
                        AVATAR / 2.0
                    };
                    b.parts.push(Part::Avatar {
                        center: Pos2::new(width / 2.0, cy),
                        url: url.clone(),
                    });
                }
                b.title(&h.title, 2);
                b.body(&h.description, 4);
            }
        }
        TemplateKind::Widget => {
            let doc = t.data_url.as_deref().and_then(crate::widget_card::lookup);
            if let Some(doc) = doc {
                // The downloaded card, as the official client draws it.
                let laid = crate::widget_card::layout(painter, &doc, width);
                b.y = laid.size.y + GAP;
                b.w = b.w.max(laid.size.x);
                b.widget = Some(laid);
            } else if let Some(h) = header {
                b.title(&h.title, 2);
                b.body(&h.description, 10);
            }
        }
    }
    b.buttons(t);
    // A card from outside Zalo is loaded when the user asks for it.
    if t.kind == TemplateKind::Widget
        && let Some(url) = &t.data_url
        && crate::widget_card::waits_for_user(url)
    {
        b.load_button(url);
    }
    b.finish()
}

/// The button that loads a widget's document from outside Zalo; its address follows. No
/// message can name it: theirs are http(s) addresses only.
const LOAD_URL: &str = "zalor:load:";

/// The button of a birthday card: opens the composer's sticker panel instead of a page.
pub const GREET_URL: &str = "zalor:greet";

fn greet_id() -> egui::Id {
    egui::Id::NULL.with("zalor-greet")
}

/// Whether a greet button was clicked since the last call.
pub(crate) fn take_greet(ctx: &egui::Context) -> bool {
    ctx.data_mut(|d| d.remove_temp::<bool>(greet_id()))
        .is_some()
}

/// Paints `l` at `rect` and opens a link when its part is clicked.
pub(crate) fn paint(
    ui: &Ui,
    state: &State,
    l: &TemplateLayout,
    rect: Rect,
    response: &egui::Response,
) {
    let p = theme::palette(ui);
    let painter = ui.painter();
    let origin = rect.min.to_vec2();
    if let Some(widget) = &l.widget {
        crate::widget_card::paint(ui, state, widget, rect.min);
    }
    // A finger is gone in the frame that makes its click: ask where the click was first.
    let at = response
        .interact_pointer_pos()
        .or_else(|| response.hover_pos());
    let hovered = at.and_then(|pos| {
        l.links
            .iter()
            .find(|(r, _)| r.translate(origin).contains(pos))
    });
    for part in &l.parts {
        match part {
            Part::Picture { rect: r, url } => {
                let r = r.translate(origin);
                match media::texture(ui, state, url) {
                    Some(texture) => crate::message_parts::paint_cover(ui, &texture, r, 8.0),
                    None if media::held_tile(ui, url, r, 8) => {}
                    None => crate::message_parts::placeholder(ui, r, icons::IMAGE, 8),
                }
            }
            Part::Avatar { center, url } => {
                let c = *center + origin;
                painter.circle_filled(c, AVATAR / 2.0 + 2.0, crate::tokens::overlay::FG);
                avatar::show(ui, state, c, AVATAR, ("", url), Some(url));
            }
            Part::Text { pos, galley } => {
                let at = *pos + origin;
                painter.galley(at, galley.clone(), Color32::PLACEHOLDER);
                crate::emoji_art::paint(painter, galley, at, p.text);
            }
            Part::Divider { y } => {
                let y = y + rect.min.y;
                painter.hline(rect.x_range(), y, Stroke::new(1.0, p.divider));
            }
            Part::Button { rect: r, galley } => {
                let r = r.translate(origin);
                let hover = hovered.is_some_and(|(h, _)| h.translate(origin) == r);
                let fill = if hover { p.row_hover } else { p.input_bg };
                painter.rect_filled(r, CornerRadius::same(radius::CONTROL), fill);
                painter.galley(
                    r.center() - galley.size() / 2.0,
                    galley.clone(),
                    Color32::PLACEHOLDER,
                );
            }
        }
    }
    if let Some((_, target)) = hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        if response.clicked() {
            match target {
                Target::Url(url) if url == GREET_URL => {
                    ui.ctx().data_mut(|d| d.insert_temp(greet_id(), true));
                    ui.ctx().request_repaint();
                }
                Target::Url(url) if url.starts_with(LOAD_URL) => {
                    crate::widget_card::allow(&url[LOAD_URL.len()..]);
                    ui.ctx().request_repaint();
                }
                Target::Url(url) => ui.ctx().open_url(egui::OpenUrl::new_tab(url)),
                Target::Action(action) => {
                    crate::card_actions::request(ui.ctx(), action.clone());
                    ui.ctx().request_repaint();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
