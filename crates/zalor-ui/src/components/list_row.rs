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

/// Where the two lines of a chat row sit, as parts of its fill's height.
const LINE1: f32 = 25.0 / (size::ROW_CHAT - 2.0 * INSET_Y);
const LINE2: f32 = 50.0 / (size::ROW_CHAT - 2.0 * INSET_Y);

/// The height of a chat list row: [`size::ROW_CHAT`], more where enlarged text needs it.
pub fn chat_row_height(ui: &Ui) -> f32 {
    let row = |font: FontId| ui.fonts_mut(|f| f.row_height(&font));
    let title = row(theme::semibold(text::TITLE));
    let body = row(theme::regular(text::BODY));
    // The lines clear each other, the first the top and the second the bottom.
    let fill = (f32::midpoint(title, body) / (LINE2 - LINE1))
        .max(title / 2.0 / LINE1)
        .max(body / 2.0 / (1.0 - LINE2));
    size::ROW_CHAT.max((fill + 2.0 * INSET_Y).ceil())
}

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
        line1: fill.min.y + fill.height() * LINE1,
        line2: fill.min.y + fill.height() * LINE2,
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
    passive: bool,
    stack: bool,
}

/// With [`ListRow::stack_trailing`], the least the text keeps before the trailing widgets move
/// to a line of their own.
const MIN_TEXT: f32 = 140.0;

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
            passive: false,
            stack: false,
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

    /// Only shows: no click, hover fill or button role for the row itself (its trailing
    /// widgets still act).
    pub fn passive(mut self) -> Self {
        self.passive = true;
        self
    }

    /// Puts the trailing widgets under the text where beside it they would leave it less than
    /// a readable width (two buttons on a phone).
    pub fn stack_trailing(mut self) -> Self {
        self.stack = true;
        self
    }

    /// 72 with an avatar or a second line, else 48; both are already finger-sized. Taller
    /// where enlarged text needs it.
    fn height(&self, ui: &Ui) -> f32 {
        let (title, second) = line_heights(ui, self.subtitle.is_some());
        let words = match second {
            Some(second) => {
                let (up, down) = apart(title, second);
                up + title / 2.0 + down + second / 2.0 + space::M
            }
            None => title + space::L,
        };
        let usual = match self.leading {
            Leading::Avatar(side, _) if side < size::AVATAR => (side + space::XL).max(size::ROW),
            Leading::Avatar(..) => size::ROW_TWO_LINE,
            _ if self.subtitle.is_some() => size::ROW_TWO_LINE,
            _ => size::ROW,
        };
        usual.max(words)
    }

    pub fn show(self, ui: &mut Ui) -> Response {
        self.show_with(ui, |_| {})
    }

    /// [`Self::show`] with widgets at the right edge, laid out right to left. They take their
    /// own clicks; the text gets the room they leave.
    #[expect(clippy::too_many_lines, reason = "one row, laid out top to bottom")]
    pub fn show_with(self, ui: &mut Ui, trailing: impl FnOnce(&mut Ui)) -> Response {
        let p = theme::palette(ui);
        let base = self.height(ui);
        let key = self.id.with("stacked");
        let stacked = self.stack && ui.data(|d| d.get_temp(key)).unwrap_or(false);
        let strip = if stacked {
            crate::input_mode::target(ui.ctx(), size::BUTTON) + space::M
        } else {
            0.0
        };
        let (rect, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), base + strip), Sense::hover());
        let sense = if self.passive {
            Sense::hover()
        } else {
            Sense::click()
        };
        let mut response = ui.interact(rect, self.id, sense);
        let words = || {
            let mut words = self.title.to_owned();
            for more in [self.subtitle, self.note].into_iter().flatten() {
                words = format!("{words}, {more}");
            }
            words
        };
        if self.passive {
            response.widget_info(|| egui::WidgetInfo::labeled(Role::Label, true, words()));
        } else {
            response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
            response.widget_info(|| {
                let name = words();
                let mut info = WidgetInfo::labeled(Role::Button, true, name);
                info.selected = self.selected.then_some(true);
                info
            });
        }
        if !ui.is_rect_visible(rect) {
            // Reached by Tab while out of view: brought into it.
            crate::components::focus_ring(ui, &response, rect, radius::CARD, p.primary);
            // The trailing widgets' place among the automatic ids, so that what follows keeps
            // its own (and the keyboard) as the row scrolls in and out.
            ui.skip_ahead_auto_ids(1);
            return response;
        }
        // The line the text is on; the whole row unless the trailing widgets are under it.
        let whole = rect;
        let rect = Rect::from_min_size(rect.min, vec2(rect.width(), base));
        let g = geometry(rect);
        let fill_rect = geometry(whole).fill;
        let fill = if self.selected {
            Some(p.row_selected)
        } else if self.passive {
            None
        } else {
            // Not `hovered`: that is lost while the pointer is over a trailing button.
            response.contains_pointer().then_some(p.row_hover)
        };
        if let Some(fill) = fill {
            ui.painter()
                .rect_filled(fill_rect, CornerRadius::same(radius::CARD), fill);
        }
        let corner = CornerRadius::same(radius::CARD);
        crate::components::focus_ring(ui, &response, fill_rect, corner, p.primary);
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

        let slot = if stacked {
            Rect::from_min_max(
                Pos2::new(left, rect.max.y - space::M),
                Pos2::new(g.right, fill_rect.max.y),
            )
        } else {
            Rect::from_min_max(
                Pos2::new(left, g.fill.min.y),
                Pos2::new(g.right, g.fill.max.y),
            )
        };
        let mut child = ui.new_child(
            UiBuilder::new()
                .id_salt(self.id)
                .max_rect(slot)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        trailing(&mut child);
        let used = child.min_rect();
        if self.stack {
            let needed = used.width() > 0.0 && g.right - left - used.width() - space::M < MIN_TEXT;
            if needed != stacked {
                ui.data_mut(|d| d.insert_temp(key, needed));
                ui.ctx().request_discard("list row stacking changed");
            }
        }
        let mut right = if used.width() > 0.0 && !stacked {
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
        let (title, second) = line_heights(ui, self.subtitle.is_some());
        let (up, down) = second.map_or((0.0, 0.0), |second| apart(title, second));
        let (title_y, font) = if self.subtitle.is_some() {
            (mid - up, theme::regular(text::TITLE))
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
                Pos2::new(left, mid + down),
                width,
            );
        }
        response
    }
}

/// The height of a row's title and, with a subtitle, of that line.
fn line_heights(ui: &Ui, two: bool) -> (f32, Option<f32>) {
    let height = |size: f32| {
        let font = theme::regular(size);
        ui.fonts_mut(|f| f.row_height(&font))
    };
    if two {
        (height(text::TITLE), Some(height(text::SMALL)))
    } else {
        (height(text::BODY), None)
    }
}

/// How far above and below the row's middle the centres of two lines sit: 11 points each at
/// the usual text size.
fn apart(title: f32, second: f32) -> (f32, f32) {
    (
        (second / 2.0 + 1.0).max(11.0),
        (title / 2.0 + 1.0).max(11.0),
    )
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
    let value = crate::emoji_art::line_of(value);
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
