//! A clickable row: an icon or avatar, a title, an optional second line, and a note, badge or
//! buttons at the right.

use egui::text::{LayoutJob, TextWrapping};
use egui::{
    Align2, Color32, CornerRadius, FontId, Id, Pos2, Rect, Response, Role, Sense, Ui, UiBuilder,
    WidgetInfo, vec2,
};

use crate::components::badge::Badge;
use crate::theme;
use crate::tokens::{radius, size, space, text};

/// Horizontal and vertical inset of the selection / hover fill.
const INSET: f32 = 8.0;
const INSET_Y: f32 = 4.0;

/// Where the parts of an avatar row sit, from the row's full rectangle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowGeometry {
    pub fill: Rect,
    pub avatar_center: Pos2,
    pub text_left: f32,
    pub right: f32,
    /// Vertical centre of the title line and of the second line in the chat list.
    pub line1: f32,
    pub line2: f32,
}

/// The chat list's geometry (docs/ui-reference.md) for a row with a [`size::AVATAR`] avatar.
pub fn geometry(rect: Rect) -> RowGeometry {
    let fill = rect.shrink2(vec2(INSET, INSET_Y));
    let avatar_center = Pos2::new(fill.min.x + 8.0 + size::AVATAR / 2.0, fill.center().y);
    RowGeometry {
        fill,
        avatar_center,
        text_left: avatar_center.x + size::AVATAR / 2.0 + 13.0,
        right: fill.max.x - 8.0,
        line1: fill.min.y + 25.0,
        line2: fill.min.y + 50.0,
    }
}

/// Paints the leading picture centred on the point.
pub type AvatarPaint<'a> = &'a dyn Fn(&Ui, Pos2);

enum Leading<'a> {
    None,
    Icon(&'a str),
    Avatar(f32, AvatarPaint<'a>),
}

#[must_use = "a row does nothing until shown"]
pub struct ListRow<'a> {
    id: Id,
    title: &'a str,
    subtitle: Option<&'a str>,
    note: Option<&'a str>,
    leading: Leading<'a>,
    badge: Option<Badge>,
    tint: Option<Color32>,
    selected: bool,
}

impl<'a> ListRow<'a> {
    /// `id` must be stable and unique on screen (built from a user or conversation id).
    pub fn new(id: Id, title: &'a str) -> Self {
        Self {
            id,
            title,
            subtitle: None,
            note: None,
            leading: Leading::None,
            badge: None,
            tint: None,
            selected: false,
        }
    }

    pub fn subtitle(mut self, subtitle: &'a str) -> Self {
        self.subtitle = Some(subtitle);
        self
    }

    /// A short grey text at the right (a count, a time).
    pub fn note(mut self, note: Option<&'a str>) -> Self {
        self.note = note;
        self
    }

    pub fn icon(mut self, icon: &'a str) -> Self {
        self.leading = Leading::Icon(icon);
        self
    }

    /// A [`size::AVATAR`] picture painted by the caller.
    pub fn avatar(mut self, paint: AvatarPaint<'a>) -> Self {
        self.leading = Leading::Avatar(size::AVATAR, paint);
        self
    }

    /// A picture `side` points across, in a row only as tall as it needs.
    pub fn avatar_sized(mut self, side: f32, paint: AvatarPaint<'a>) -> Self {
        self.leading = Leading::Avatar(side, paint);
        self
    }

    pub fn badge(mut self, badge: Badge) -> Self {
        self.badge = Some(badge);
        self
    }

    /// Colours the title and icon (the palette's `error` for destructive rows).
    pub fn tint(mut self, tint: Option<Color32>) -> Self {
        self.tint = tint;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// 72 with an avatar or a second line, else 48; both are already finger-sized.
    fn height(&self) -> f32 {
        match self.leading {
            Leading::Avatar(side, _) if side < size::AVATAR => (side + space::XL).max(size::ROW),
            Leading::Avatar(..) => size::ROW_TWO_LINE,
            _ if self.subtitle.is_some() => size::ROW_TWO_LINE,
            _ => size::ROW,
        }
    }

    pub fn show(self, ui: &mut Ui) -> Response {
        self.show_with(ui, |_| {})
    }

    /// [`Self::show`] with widgets at the right edge, laid out right to left. They take their
    /// own clicks; the text gets the room they leave.
    pub fn show_with(self, ui: &mut Ui, trailing: impl FnOnce(&mut Ui)) -> Response {
        let p = theme::palette(ui);
        let height = self.height();
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let response = ui
            .interact(rect, self.id, Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        response.widget_info(|| {
            let name = match self.subtitle {
                Some(subtitle) => format!("{}, {subtitle}", self.title),
                None => self.title.to_owned(),
            };
            let mut info = WidgetInfo::labeled(Role::Button, true, name);
            info.selected = self.selected.then_some(true);
            info
        });
        if !ui.is_rect_visible(rect) {
            return response;
        }
        let g = geometry(rect);
        let fill = if self.selected {
            Some(p.row_selected)
        } else {
            // Not `hovered`: that is lost while the pointer is over a trailing button.
            response.contains_pointer().then_some(p.row_hover)
        };
        if let Some(fill) = fill {
            ui.painter()
                .rect_filled(g.fill, CornerRadius::same(radius::CARD), fill);
        }
        let corner = CornerRadius::same(radius::CARD);
        crate::components::focus_ring(ui, &response, g.fill, corner, p.primary);
        let color = self.tint.unwrap_or(p.text);
        let mid = rect.center().y;
        let left = match self.leading {
            Leading::None => g.fill.min.x + space::M,
            Leading::Icon(icon) => {
                ui.painter().text(
                    Pos2::new(rect.min.x + 29.0, mid),
                    Align2::CENTER_CENTER,
                    icon,
                    FontId::proportional(size::ICON_LARGE),
                    color,
                );
                rect.min.x + 49.0
            }
            Leading::Avatar(side, paint) => {
                let center = Pos2::new(g.fill.min.x + space::M + side / 2.0, mid);
                paint(ui, center);
                center.x + side / 2.0 + 13.0
            }
        };

        let slot = Rect::from_min_max(
            Pos2::new(left, g.fill.min.y),
            Pos2::new(g.right, g.fill.max.y),
        );
        let mut child = ui.new_child(
            UiBuilder::new()
                .id_salt(self.id)
                .max_rect(slot)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        trailing(&mut child);
        let used = child.min_rect();
        let mut right = if used.width() > 0.0 {
            used.min.x - space::M
        } else {
            g.right
        };
        if let Some(badge) = self.badge {
            right = badge.paint(ui.painter(), p, Pos2::new(right, mid)).min.x - space::M;
        }
        if let Some(note) = self.note {
            let at = ui.painter().text(
                Pos2::new(right, mid),
                Align2::RIGHT_CENTER,
                note,
                theme::regular(text::SMALL),
                p.text_secondary,
            );
            right = at.min.x - space::M;
        }

        let width = (right - left).max(20.0);
        let (title_y, font) = if self.subtitle.is_some() {
            (mid - 11.0, theme::regular(text::TITLE))
        } else {
            (mid, theme::regular(text::BODY))
        };
        line(ui, self.title, font, color, Pos2::new(left, title_y), width);
        if let Some(subtitle) = self.subtitle {
            line(
                ui,
                subtitle,
                theme::regular(text::SMALL),
                p.text_secondary,
                Pos2::new(left, mid + 11.0),
                width,
            );
        }
        response
    }
}

/// One line of text cut with an ellipsis to `width`, its left edge and vertical centre at `at`.
fn line(ui: &Ui, value: &str, font: FontId, color: Color32, at: Pos2, width: f32) {
    let mut job = LayoutJob::default();
    let format = egui::TextFormat {
        font_id: font,
        color,
        valign: egui::Align::Center,
        ..Default::default()
    };
    crate::emoji_art::append_text(&mut job, value, 0.0, &format);
    job.wrap = TextWrapping {
        max_width: width,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let galley = ui.painter().layout_job(job);
    let at = Pos2::new(at.x, at.y - galley.size().y / 2.0);
    crate::emoji_art::paint_galley(ui.painter(), at, &galley, color);
}
