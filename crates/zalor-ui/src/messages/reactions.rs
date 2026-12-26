//! Message reactions, after Zalo PC (docs/re/reactions-and-pins.md §1):
//!
//! - The react button beside a hovered bubble shows the account's latest icon; before the
//!   account has reacted, the default one, the built-in heart as an outline (zalor's choice, as
//!   in the phone app; PC's default is a like). A click reacts with that icon once more;
//!   hovering opens the palette of six icons, plus an × that takes all the own reactions back
//!   once there are some.
//! - The summary chip on the bubble's corner shows the three most used icons and the total
//!   (999, then 1k, 1k+, … 9k+). Hovering names who reacted; a click opens the dialog.
//! - The "who reacted" dialog has an "All" tab and one tab per icon, most used first; each row
//!   is a person with their icons and count.
//!
//! Zalo counts every tap, so one person can react many times and with several icons.

use crate::i18n::{t, tf};
use crate::tokens::{pad, size, space};
use egui::{
    Align, Color32, CornerRadius, FontId, Id, Layout, Pos2, Rect, RichText, Sense, Stroke, Ui,
    Vec2, vec2,
};
use zalor_model::{ConvId, Reactions, State, UserId};

use crate::components::scroll::finger_scroll;
use crate::tokens::{self, radius, text};
use crate::{avatar, icons, input_mode, modal, theme};

/// The palette, in Zalo's order: haha, angry, cry, like, wow, heart.
pub const PALETTE: [&str; 6] = ["😆", "😡", "😢", "👍", "😮", "❤"];
/// The quick reaction when the account has not reacted yet.
pub const QUICK: &str = "❤";
/// Icons shown in the summary chip.
const CHIP_ICONS: usize = 3;
/// Icons shown per person in the dialog.
const ROW_ICONS: usize = 6;
const CELL: f32 = 34.0;
/// A tab of the dialog with a mouse.
const TAB_HEIGHT: f32 = 28.0;

/// What the user picked on the button or the palette.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pick {
    /// React once more with this icon.
    Icon(String),
    /// Take all the own reactions back.
    Remove,
}

impl Pick {
    /// As the model's `react` argument.
    pub fn icon(&self) -> Option<&str> {
        match self {
            Self::Icon(i) => Some(i),
            Self::Remove => None,
        }
    }
}

/// A count as Zalo shows it: up to 999, then `1k`, `1k+`, …, at most `9k+`.
pub fn count_text(n: u32) -> String {
    match n {
        0..=999 => n.to_string(),
        1000..=9999 if n.is_multiple_of(1000) => format!("{}k", n / 1000),
        1000..=9999 => format!("{}k+", n / 1000),
        _ => "9k+".to_owned(),
    }
}

/// The chip's icons (the three most used) and its count, or `None` without reactions.
pub fn chip_text(r: &Reactions) -> Option<(String, String)> {
    let summary = r.summary();
    if summary.is_empty() {
        return None;
    }
    let icons: String = summary.iter().take(CHIP_ICONS).map(|(e, _)| *e).collect();
    Some((icons, count_text(r.total())))
}

/// The chip's hover text: the names, most reactions first.
pub fn chip_hover(state: &State, r: &Reactions) -> String {
    const NAMES: usize = 5;
    let people = r.people();
    let mut names: Vec<&str> = people
        .iter()
        .take(NAMES)
        .map(|(u, _)| state.display_name(u))
        .collect();
    if people.len() > NAMES {
        let more = tf(
            "common.and_more",
            &[("n", &(people.len() - NAMES).to_string())],
        );
        return format!("{}, {more}", names.join(", "));
    }
    let last = names.pop().unwrap_or_default();
    if names.is_empty() {
        last.to_owned()
    } else {
        tf("react.and", &[("names", &names.join(", ")), ("last", last)])
    }
}

fn emoji_cell(ui: &mut Ui, text: &str, hint: &str) -> egui::Response {
    let side = cell(ui.ctx());
    crate::emoji_art::reaction_button(ui, text, 22.0, side).on_hover_text(hint)
}

/// Columns of the extended picker.
const GRID_COLUMNS: usize = 8;

/// Every icon of the extended picker.
pub fn extended() -> impl Iterator<Item = &'static str> {
    zalor_model::emoji_set::REACTION_EMOJI
        .iter()
        .map(|(_, emoji)| *emoji)
        .chain(zalor_model::emoji_set::EXTRA_REACTIONS.iter().copied())
}

fn quick_id() -> Id {
    Id::unique("zalor-quick-reaction")
}

fn quick_choice_id() -> Id {
    Id::unique("zalor-quick-reaction-chosen")
}

/// Publishes the user's default reaction (empty: a heart).
pub(crate) fn set_quick(ctx: &egui::Context, emoji: &str) {
    ctx.data_mut(|d| d.insert_temp(quick_id(), emoji.to_owned()));
}

/// The default reaction.
pub(crate) fn quick(ctx: &egui::Context) -> String {
    ctx.data(|d| d.get_temp::<String>(quick_id()))
        .filter(|e| !e.is_empty())
        .unwrap_or_else(|| QUICK.to_owned())
}

/// The user picks `emoji` as the default, as a right click in the picker does.
#[cfg(test)]
pub(crate) fn choose_quick(ctx: &egui::Context, emoji: &str) {
    set_quick(ctx, emoji);
    ctx.data_mut(|d| d.insert_temp(quick_choice_id(), emoji.to_owned()));
}

/// A default reaction picked since the last call, for the app to remember.
pub(crate) fn take_quick_choice(ctx: &egui::Context) -> Option<String> {
    ctx.data_mut(|d| d.remove_temp(quick_choice_id()))
}

/// The extended picker: every icon; a right click makes one the default.
fn grid(ui: &mut Ui) -> Option<Pick> {
    let mut pick = None;
    let all: Vec<&str> = extended().collect();
    for row in all.chunks(GRID_COLUMNS) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::XXS;
            for emoji in row {
                let cell = emoji_cell(ui, emoji, t("react.pick_hint"));
                if crate::front::one_press(&cell) {
                    pick = Some(Pick::Icon((*emoji).to_owned()));
                }
                if cell.secondary_clicked() {
                    set_quick(ui.ctx(), emoji);
                    ui.ctx()
                        .data_mut(|d| d.insert_temp(quick_choice_id(), (*emoji).to_owned()));
                }
            }
        });
    }
    pick
}

/// The palette row: the six icons, then × when the account has reactions to take back. In a
/// narrow window the cells wrap.
pub fn palette(ui: &mut Ui, has_mine: bool) -> Option<Pick> {
    row(ui, has_mine, None)
}

/// The palette's cell: 44 pt under a finger.
fn cell(ctx: &egui::Context) -> f32 {
    input_mode::target(ctx, CELL)
}

/// [`palette`]; `more` adds the button that opens the extended picker below.
fn row(ui: &mut Ui, has_mine: bool, more: Option<Id>) -> Option<Pick> {
    let mut pick = None;
    let side = cell(ui.ctx());
    let cells: Vec<Option<&str>> = PALETTE
        .iter()
        .map(|e| Some(*e))
        .chain(has_mine.then_some(None))
        .collect();
    // As many cells a line as the window has room for, inside the menu's margins.
    let room = ui.ctx().content_rect().width() - 40.0;
    let mut per_line = 1;
    let mut used = side;
    while per_line < cells.len() && used + 2.0 + side <= room {
        used += 2.0 + side;
        per_line += 1;
    }
    for line in cells.chunks(per_line) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::XXS;
            for entry in line {
                if let Some(emoji) = entry {
                    if crate::front::one_press(&emoji_cell(ui, emoji, t("react.react"))) {
                        pick = Some(Pick::Icon((*emoji).to_owned()));
                    }
                } else if crate::front::one_press(&remove_cell(ui, side)) {
                    pick = Some(Pick::Remove);
                }
            }
            if let Some(id) = more {
                more_cell(ui, side, id);
            }
        });
    }
    if let Some(id) = more
        && ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false)
        && let Some(p) = grid(ui)
    {
        pick = Some(p);
    }
    pick
}

/// The × that takes all the own reactions back.
fn remove_cell(ui: &mut Ui, side: f32) -> egui::Response {
    let p = theme::palette(ui);
    ui.add_sized(
        [side, side],
        egui::Button::new(
            RichText::new(icons::X)
                .font(FontId::proportional(size::ICON))
                .color(p.text_secondary),
        )
        .frame_when_inactive(false),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
    .on_hover_text(t("react.remove_mine"))
}

/// The + that shows or hides the extended picker.
fn more_cell(ui: &mut Ui, side: f32, id: Id) {
    let plus = ui
        .add_sized(
            [side, side],
            egui::Button::new(RichText::new(icons::PLUS).size(size::ICON))
                .frame_when_inactive(false),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(t("react.more"));
    if plus.clicked() {
        ui.data_mut(|d| {
            let open = d.get_temp::<bool>(id).unwrap_or(false);
            d.insert_temp(id, !open);
        });
    }
}

/// The react button at `rect` for the message with row id `uid`: a click reacts with `current`
/// (the account's latest icon) or a like; hovering opens the palette above it, which stays open
/// while the pointer is on the button or the palette.
pub fn react_button(
    ui: &Ui,
    uid: u64,
    rect: Rect,
    target: Rect,
    current: Option<&str>,
    has_mine: bool,
) -> Option<Pick> {
    let p = theme::palette(ui);
    let id = ui.scope_id().with(("react", uid));
    let button = ui
        .interact(target, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let palette_id = id.with("palette");
    let open_rect: Option<Rect> = ui.data(|d| d.get_temp(palette_id));
    let hover_at = ui.ctx().pointer_hover_pos();
    let over_palette = open_rect
        .zip(hover_at)
        .is_some_and(|(r, at)| r.expand(6.0).contains(at));
    // With a finger there is no hover: the long-press menu holds the palette.
    let open = (button.hovered() || over_palette) && !crate::msg_select::touch_input(ui.ctx());
    let expanded_id = id.with("expanded");
    if !open {
        ui.data_mut(|d| d.remove::<bool>(expanded_id));
    }
    let quick = quick(ui.ctx());

    // A round button on the reaction background with the bubble shadow, showing the icon a
    // click reacts with.
    let painter = ui.painter();
    let r = rect.width() / 2.0;
    painter.circle_filled(rect.center(), r + 1.0, p.bubble_halo);
    painter.circle_filled(rect.center() + egui::vec2(0.0, 1.0), r, p.bubble_shadow);
    painter.circle_filled(rect.center(), r, p.reaction_bg);
    if current.is_none() && quick == QUICK {
        // Not reacted yet: the heart is only an outline.
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            icons::HEART,
            theme::regular(size::ICON),
            p.text_secondary,
        );
    } else {
        crate::emoji_art::reaction(ui, current.unwrap_or(&quick), rect, 17.0);
    }

    button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, t("react.react")));
    crate::components::focus_ring(ui, &button, rect, CornerRadius::same(u8::MAX), p.primary);

    let mut pick = None;
    if crate::front::one_press(&button) {
        pick = Some(Pick::Icon(current.unwrap_or(&quick).to_owned()));
        crate::reaction_burst::note_quick(ui.ctx(), uid);
    }
    if open {
        let expanded = ui
            .data(|d| d.get_temp::<bool>(expanded_id))
            .unwrap_or(false);
        let cells = if has_mine { 8.0 } else { 7.0 };
        let width = (CELL + 2.0) * if expanded { 8.0 } else { cells } + 16.0;
        let screen = ui.ctx().content_rect();
        let x = (rect.center().x - width / 2.0).clamp(
            screen.min.x + 4.0,
            (screen.max.x - width - 4.0).max(screen.min.x),
        );
        let at = Pos2::new(x, rect.min.y - 6.0);
        let shown = egui::Area::new(palette_id)
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::LEFT_BOTTOM)
            .fixed_pos(at)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style())
                    .corner_radius(CornerRadius::same(radius::PILL))
                    .inner_margin(egui::Margin::symmetric(pad::S, pad::XS))
                    .show(ui, |ui| row(ui, has_mine, Some(expanded_id)))
                    .inner
            });
        // The gap between the button and the palette counts as the palette.
        let keep = shown.response.rect.union(target);
        ui.data_mut(|d| d.insert_temp(palette_id, keep));
        if let Some(p) = shown.inner {
            pick = Some(p);
            ui.data_mut(|d| d.remove::<Rect>(palette_id));
        }
    } else if open_rect.is_some() {
        ui.data_mut(|d| d.remove::<Rect>(palette_id));
    }
    let _ = button.on_hover_text(match current {
        Some(_) => t("react.again"),
        None if quick == "👍" => t("react.like"),
        None => t("react.react"),
    });
    pick
}

/// Whether the palette of row `uid` is open (keeps the react button shown while it is).
pub fn palette_open(ui: &Ui, uid: u64) -> bool {
    let id = ui.scope_id().with(("react", uid)).with("palette");
    ui.data(|d| d.get_temp::<Rect>(id)).is_some()
}

/// The "who reacted" dialog for one message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WhoReacted {
    pub conv: ConvId,
    /// The message's row id.
    pub uid: u64,
    /// The selected tab: `None` for "All", else an icon.
    pub tab: Option<String>,
}

impl WhoReacted {
    pub fn new(conv: ConvId, uid: u64) -> Self {
        Self {
            conv,
            uid,
            tab: None,
        }
    }

    /// Shows the dialog. Returns `true` when it was closed (or the message has no reactions).
    pub fn show(&mut self, ctx: &egui::Context, state: &State) -> bool {
        let Some(r) = state
            .messages(&self.conv)
            .and_then(|w| w.by_uid(self.uid))
            .map(|m| m.reactions.clone())
            .filter(|r| !r.is_empty())
        else {
            return true;
        };
        let ((), closed) = modal::show(
            ctx,
            "zalor-who-reacted",
            t("react.title"),
            440.0,
            true,
            |ui| {
                self.body(ui, state, &r);
            },
        );
        closed
    }

    fn body(&mut self, ui: &mut Ui, state: &State, r: &Reactions) {
        let p = theme::palette(ui);
        let summary = r.summary();
        if let Some(tab) = &self.tab
            && !summary.iter().any(|(e, _)| e == tab)
        {
            self.tab = None;
        }
        ui.add_space(space::M);
        ui.horizontal_wrapped(|ui| {
            ui.add_space(space::L);
            let all = tf("react.all", &[("n", &count_text(r.total()))]);
            ui.spacing_mut().interact_size.y = input_mode::target(ui.ctx(), TAB_HEIGHT);
            let target = input_mode::target(ui.ctx(), TAB_HEIGHT);
            let all = egui::Button::selectable(self.tab.is_none(), all);
            if ui.add(all.min_size(vec2(target, target))).clicked() {
                self.tab = None;
            }
            for (emoji, n) in &summary {
                if tab_button(
                    ui,
                    self.tab.as_deref() == Some(*emoji),
                    emoji,
                    &count_text(*n),
                ) {
                    self.tab = Some((*emoji).to_owned());
                }
            }
        });
        ui.add_space(space::XS);
        let rule = ui.available_rect_before_wrap();
        ui.painter()
            .hline(rule.x_range(), rule.min.y, Stroke::new(1.0, p.divider));
        ui.add_space(space::XS);
        let rows = people_rows(state, r, self.tab.as_deref());
        let scrolled = egui::ScrollArea::vertical()
            .max_height(360.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for row in &rows {
                    person_row(ui, state, row);
                }
            });
        finger_scroll(ui, &scrolled);
        ui.add_space(space::M);
    }
}

/// One person in the dialog: who, their icons (most used first) and their count.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PersonRow {
    pub user: UserId,
    pub icons: Vec<String>,
    pub count: u32,
}

/// The dialog's rows for `tab` (`None`: everyone): most reactions first, then the account,
/// then by name.
pub fn people_rows(state: &State, r: &Reactions, tab: Option<&str>) -> Vec<PersonRow> {
    let me = state.account().map(|a| &a.user_id);
    let mut rows: Vec<PersonRow> = r
        .people()
        .into_iter()
        .filter_map(|(user, total)| {
            let mine = r.of_user(user);
            let count = match tab {
                None => total,
                Some(t) => mine.iter().find(|(e, _)| *e == t).map(|(_, n)| *n)?,
            };
            Some(PersonRow {
                user: user.clone(),
                icons: mine
                    .iter()
                    .take(ROW_ICONS)
                    .map(|(e, _)| (*e).to_owned())
                    .collect(),
                count,
            })
        })
        .collect();
    rows.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| (Some(&b.user) == me).cmp(&(Some(&a.user) == me)))
            .then_with(|| state.display_name(&a.user).cmp(state.display_name(&b.user)))
    });
    rows
}

fn person_row(ui: &mut Ui, state: &State, row: &PersonRow) {
    const HEIGHT: f32 = 52.0;
    const AVATAR: f32 = 36.0;
    let p = theme::palette(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::hover());
    let name = state.display_name(&row.user);
    avatar::Avatar::user(state, &row.user).paint(
        ui,
        state,
        Pos2::new(rect.min.x + 16.0 + AVATAR / 2.0, rect.center().y),
        AVATAR,
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(
                Pos2::new(rect.min.x + 16.0 + AVATAR + 12.0, rect.min.y),
                Pos2::new(rect.max.x - 16.0, rect.max.y),
            ))
            .layout(Layout::left_to_right(Align::Center)),
    );
    let label = if state.account().is_some_and(|a| a.user_id == row.user) {
        tf("react.you", &[("name", name)])
    } else {
        name.to_owned()
    };
    let name_width = (child.available_width() - 110.0).max(40.0);
    child.scope(|ui| {
        ui.set_max_width(name_width);
        crate::emoji_art::label_wrapped(ui, &label, theme::regular(text::SUBTITLE), p.text, 1);
    });
    child.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.label(
            RichText::new(count_text(row.count))
                .font(theme::regular(text::SMALL))
                .color(p.text_secondary),
        );
        // The person's icons as pictures, 16 px (`.detail-react-icon .emoji-sizer`).
        let count = f32::from(u8::try_from(row.icons.len().max(1)).unwrap_or(u8::MAX));
        let (rect, _) = ui.allocate_exact_size(vec2(18.0 * count, 18.0), Sense::hover());
        let mut x = rect.min.x;
        for icon in &row.icons {
            let cell = Rect::from_min_size(Pos2::new(x, rect.min.y), vec2(18.0, 18.0));
            x += 18.0;
            crate::emoji_art::reaction(ui, icon, cell, 16.0);
        }
    });
}

/// A tab of the reactions dialog: the icon as a 20 px picture (`.popup-icon-react .emoji-sizer`)
/// and its count.
fn tab_button(ui: &mut Ui, selected: bool, emoji: &str, count: &str) -> bool {
    let p = theme::palette(ui);
    let text = ui.painter().layout_no_wrap(
        count.to_owned(),
        crate::theme::regular(text::BODY),
        if selected { p.primary } else { p.text },
    );
    let height = input_mode::target(ui.ctx(), TAB_HEIGHT);
    let width = 20.0 + 6.0 + text.size().x + 12.0;
    let size = vec2(input_mode::target(ui.ctx(), width), height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if selected || response.hovered() {
        let fill = if selected {
            p.row_selected
        } else {
            p.row_hover
        };
        ui.painter().rect_filled(rect, radius::CONTROL, fill);
    }
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{emoji} {count}"))
    });
    crate::components::focus_ring(ui, &response, rect, radius::CONTROL, p.primary);
    let icon = Rect::from_center_size(
        Pos2::new(rect.min.x + 6.0 + 10.0, rect.center().y),
        vec2(20.0, 20.0),
    );
    crate::emoji_art::reaction(ui, emoji, icon, 20.0);
    ui.painter().galley(
        Pos2::new(icon.max.x + 6.0, rect.center().y - text.size().y / 2.0),
        text,
        Color32::PLACEHOLDER,
    );
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// Paints the summary chip for `r` with its right edge at `right` and its centre on `y`: a pill
/// on the reaction background with the bubble shadow, the top icons and the total. Returns its
/// response (hover names the people; a click opens the dialog).
pub fn paint_chip(
    ui: &Ui,
    state: &State,
    id: Id,
    r: &Reactions,
    right: f32,
    y: f32,
    height: f32,
) -> Option<egui::Response> {
    let (icons, count) = chip_content(ui, r)?;
    let p = theme::palette(ui);
    let painter = ui.painter();
    let size = Vec2::new(content_width(&icons, &count) + 2.0 * CHIP_PAD, height);
    let chip = Rect::from_min_size(Pos2::new(right - size.x, y - height / 2.0), size);
    // For a finger, 44 pt ending at the chip's right edge, under the bubble's padding.
    let target = if input_mode::is_touch(ui.ctx()) {
        Rect::from_min_size(
            Pos2::new(
                right - size.x.max(tokens::size::TOUCH_TARGET),
                y - (tokens::size::TOUCH_TARGET - TOUCH_REACH),
            ),
            vec2(
                size.x.max(tokens::size::TOUCH_TARGET),
                tokens::size::TOUCH_TARGET,
            ),
        )
    } else {
        chip
    };
    let response = ui
        .interact(target, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    crate::components::named(&response, || {
        crate::describe::reactions(u64::from(r.total()))
    });
    let radius = CornerRadius::from(height / 2.0);
    painter.rect_filled(
        chip.expand(1.0),
        CornerRadius::from(height / 2.0 + 1.0),
        p.bubble_halo,
    );
    painter.rect_filled(chip.translate(Vec2::new(0.0, 1.0)), radius, p.bubble_shadow);
    painter.rect_filled(chip, radius, p.reaction_bg);
    if response.hovered() {
        painter.rect_stroke(
            chip,
            radius,
            Stroke::new(1.0, p.primary),
            egui::StrokeKind::Inside,
        );
    }
    let mut x = chip.min.x + CHIP_PAD;
    for icon in &icons {
        let cell = Rect::from_center_size(
            Pos2::new(x + CHIP_ICON / 2.0, chip.center().y),
            Vec2::splat(CHIP_ICON),
        );
        crate::emoji_art::reaction(ui, icon, cell, CHIP_ICON);
        x += CHIP_ICON;
    }
    painter.galley(
        Pos2::new(x + CHIP_GAP, chip.center().y - count.size().y / 2.0),
        count,
        Color32::PLACEHOLDER,
    );
    Some(response.on_hover_text(chip_hover(state, r)))
}

/// How far under the bubble's edge the chip's target reaches for a finger.
const TOUCH_REACH: f32 = 31.0;

/// Space left and right of the chip's content.
const CHIP_PAD: f32 = 6.0;

/// A chip icon's side, and the space before the total.
const CHIP_ICON: f32 = 16.0;
const CHIP_GAP: f32 = 4.0;

/// The chip's content: the top icons and the laid-out total.
fn chip_content(ui: &Ui, r: &Reactions) -> Option<(Vec<String>, std::sync::Arc<egui::Galley>)> {
    let summary = r.summary();
    let (_, count) = chip_text(r)?;
    let p = theme::palette(ui);
    let count = ui
        .painter()
        .layout_no_wrap(count, theme::regular(text::SMALL), p.text_secondary);
    let icons = summary
        .iter()
        .take(CHIP_ICONS)
        .map(|(e, _)| (*e).to_owned())
        .collect();
    Some((icons, count))
}

fn content_width(icons: &[String], count: &egui::Galley) -> f32 {
    #[expect(clippy::cast_precision_loss, reason = "at most three icons")]
    let icons = icons.len() as f32 * CHIP_ICON;
    icons + CHIP_GAP + count.size().x
}

/// The width the chip needs (for the bubble's layout).
pub fn chip_width(ui: &Ui, r: &Reactions) -> Option<f32> {
    chip_content(ui, r).map(|(icons, count)| content_width(&icons, &count) + 2.0 * CHIP_PAD)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::epaint::text::{Fonts, TextOptions};
    use zalor_model::{Account, ClientEvent};

    fn reactions() -> Reactions {
        let mut r = Reactions::new();
        r.add("😆", &UserId::new("an"), 3);
        r.add("❤", &UserId::new("me"), 1);
        r.add("👍", &UserId::new("me"), 1);
        r.add("👍", &UserId::new("bo"), 1);
        r.add("😮", &UserId::new("bo"), 1);
        r
    }

    fn state() -> State {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
        s
    }

    #[test]
    fn palette_icons_have_glyphs() {
        let mut fonts = Fonts::new(TextOptions::default(), crate::fonts::definitions());
        for emoji in PALETTE.iter().chain([&QUICK]) {
            assert!(
                fonts.has_glyphs(&FontId::proportional(20.0), emoji),
                "{emoji}"
            );
            assert_eq!(emoji.chars().count(), 1);
        }
    }

    #[test]
    fn the_button_is_an_outline_heart_until_reacted() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        theme::apply(&ctx);
        let outlined = |current: Option<&str>| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let rect = Rect::from_min_size(Pos2::new(100.0, 100.0), Vec2::splat(24.0));
                react_button(ui, 1, rect, rect, current, false);
            });
            out.textures_delta.clear();
            out.shapes.iter().any(
                |s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == icons::HEART),
            )
        };
        assert!(outlined(None));
        assert!(!outlined(Some(QUICK)));
        set_quick(&ctx, "😆");
        assert!(!outlined(None));
    }

    #[test]
    fn counts_and_chip() {
        assert_eq!(count_text(7), "7");
        assert_eq!(count_text(999), "999");
        assert_eq!(count_text(1000), "1k");
        assert_eq!(count_text(1500), "1k+");
        assert_eq!(count_text(25_000), "9k+");
        assert_eq!(chip_text(&Reactions::new()), None);
        // Top three by count (ties: first seen), and every tap counted.
        assert_eq!(
            chip_text(&reactions()),
            Some(("😆👍❤".to_owned(), "7".to_owned()))
        );
        let s = state();
        // Most reactions first, ties by user id.
        assert_eq!(chip_hover(&s, &reactions()), "an, bo and Me");
    }

    #[test]
    fn dialog_rows_by_tab() {
        let s = state();
        let r = reactions();
        let all = people_rows(&s, &r, None);
        let users: Vec<&str> = all.iter().map(|r| r.user.as_str()).collect();
        // 3, then the account before bo on a tie of 2.
        assert_eq!(users, vec!["an", "me", "bo"]);
        assert_eq!(all[1].icons.len(), 2);
        let likes = people_rows(&s, &r, Some("👍"));
        assert_eq!(
            likes
                .iter()
                .map(|r| (r.user.as_str(), r.count))
                .collect::<Vec<_>>(),
            vec![("me", 1), ("bo", 1)]
        );
        assert!(people_rows(&s, &r, Some("🎂")).is_empty());
    }

    #[test]
    fn widgets_draw_headless() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        theme::apply(&ctx);
        let s = state();
        let r = reactions();
        let mut dialog = WhoReacted::new(ConvId::new("a"), 1);
        for t in [egui::Theme::Light, egui::Theme::Dark] {
            ctx.set_theme(t);
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                assert_eq!(palette(ui, true), None);
                let rect = Rect::from_min_size(Pos2::new(300.0, 300.0), Vec2::splat(24.0));
                assert_eq!(react_button(ui, 1, rect, rect, Some("😆"), true), None);
                assert!(!palette_open(ui, 1));
                let chip =
                    paint_chip(ui, &s, ui.scope_id().with("chip"), &r, 400.0, 200.0, 20.0).unwrap();
                assert!(chip.rect.width() >= chip_width(ui, &r).unwrap() - 0.5);
                assert!(
                    paint_chip(
                        ui,
                        &s,
                        ui.scope_id().with("none"),
                        &Reactions::new(),
                        0.0,
                        0.0,
                        20.0
                    )
                    .is_none()
                );
                dialog.body(ui, &s, &r);
                dialog.tab = Some("👍".into());
                dialog.body(ui, &s, &r);
                // A tab whose icon is gone falls back to "All".
                dialog.tab = Some("🎂".into());
                dialog.body(ui, &s, &r);
                assert_eq!(dialog.tab, None);
            });
            out.textures_delta.clear();
        }
        // The dialog closes itself when the message has no reactions.
        assert!(dialog.show(&ctx, &s));
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn who_reacted_fits() {
        let (model, _commands) = crate::test_support::chats();
        let mut core = model.lock();
        let conv = zalor_model::ConvId::new("g:1");
        let mut reactions = zalor_model::Reactions::default();
        reactions.add("👍", &zalor_model::UserId::new("2"), 1);
        core.apply(zalor_model::ClientEvent::MessageReceived {
            conv: conv.clone(),
            message: zalor_model::IncomingMessage {
                server_id: zalor_model::MsgId::new("r1"),
                local_id: None,
                sender: zalor_model::UserId::new("me"),
                ts: zalor_model::Timestamp(1_700_000_100_000),
                body: zalor_model::MessageBody::Text("vui quá".into()),
                reactions,
            },
        });
        let uid = core
            .state()
            .messages(&conv)
            .and_then(|w| w.last())
            .expect("a message")
            .uid;
        let mut who = WhoReacted {
            conv,
            uid,
            tab: None,
        };
        fits_a_finger("zalor-who-reacted", |ui| {
            who.show(ui.ctx(), core.state());
        });
    }
}
