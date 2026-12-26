//! The emoji picker (composer). The reaction palette is in [`crate::reactions`].
//!
//! The panel follows the official one (a 348 px popup): a header with the tabs STICKER, EMOJI and
//! GIF, then for EMOJI the "Recent" section (up to [`MAX_RECENT`] emoji), Zalo's own emoticons
//! ("Zalo", 8 per row, [`zalor_model::emoji_set::ZALO_SET`]), the Unicode categories (the
//! generated [`crate::emoji_data`] table) and a bar at the bottom that jumps to a section. Search
//! by Unicode name is behind the magnifier at the right of the header.
//!
//! Pictures come from Zalo's sprite sheet once the client has downloaded it
//! ([`crate::emoji_art`]); without it they are zalor's own art or the bundled colour emoji font
//! (Noto Color Emoji, `assets/fonts/Noto-COLRv1.ttf`, via epaint's `color_fonts` feature) and
//! egui's monochrome fallbacks. The Unicode lists avoid variation selectors (U+FE0F) and ZWJ
//! sequences, which those fonts cannot shape; a test checks that every one has glyphs.
//!
//! Picking a Unicode emoji inserts that emoji; picking one of Zalo's own inserts its text code
//! (`:d`), which is what the official client sends and what other Zalo clients draw from the
//! sheet.

use crate::components::button::Button;
use crate::components::icon_button::IconButton;
use crate::components::text_field::TextField;
use crate::i18n::t;
use crate::theme::{palette, semibold};
use crate::tokens::{radius, text};
use crate::tokens::{size, space};
use crate::{components, input_mode, layout};
use egui::{Align2, Rect, Response, RichText, Sense, Stroke, Ui, vec2};
use zalor_model::emoji_set::{ZALO_SET, ZALO_SET_SHOWN};
use zalor_model::text::fold_vietnamese;

mod icons;

/// Width of the whole panel (the sticker panel is as wide).
pub const PANEL_WIDTH: f32 = 348.0;
/// One emoji's cell at least: 8 across fill a [`PANEL_WIDTH`] panel but its 14 px margins.
const CELL: f32 = 40.0;
/// The picture in a cell, as the official picker's `26px` sprites.
const PICTURE: f32 = 26.0;
const GRID_HEIGHT: f32 = 322.0;
const BAR_HEIGHT: f32 = 42.0;
/// What the composer under the panel and the popup's own margins take of the window's height.
const COMPOSER_ROOM: f32 = 120.0;
/// The least the scrolling part is given, however short the window.
const MIN_BODY: f32 = 96.0;
/// One button of the bottom bar with a mouse, at most.
const BAR_BUTTON: f32 = 38.0;
/// Side margin of the grid and the bar.
const MARGIN: f32 = 14.0;

/// Most recently used emoji kept (as the official picker).
pub const MAX_RECENT: usize = 24;

/// The panel's tabs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    Sticker,
    #[default]
    Emoji,
    Gif,
}

/// Section numbers: Recent, Zalo, then the Unicode categories in table order.
const RECENT: usize = 0;
const ZALO: usize = 1;
const FIRST_CATEGORY: usize = 2;

/// What of the picker is kept between runs (in the app's preferences).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct KeptEmoji {
    pub recent: Vec<String>,
    pub favorites: Vec<String>,
}

fn kept_id() -> egui::Id {
    egui::Id::unique("zalor-kept-emoji")
}

fn changed_id() -> egui::Id {
    egui::Id::unique("zalor-kept-emoji-changed")
}

/// Hands the kept emoji to the composer (each frame, before it is drawn).
pub(crate) fn hand_over(ctx: &egui::Context, kept: std::sync::Arc<KeptEmoji>) {
    ctx.data_mut(|d| d.insert_temp(kept_id(), kept));
}

/// What the composer changed last frame.
pub(crate) fn take_changed(ctx: &egui::Context) -> Option<std::sync::Arc<KeptEmoji>> {
    ctx.data_mut(|d| d.remove_temp(changed_id()))
}

/// The picker's state: the tab, search, the section in view, recently used emoji.
#[derive(Clone, Debug, Default)]
pub struct Picker {
    pub tab: Tab,
    pub search: String,
    /// The search field is open.
    pub search_open: bool,
    /// The section to scroll to on the next frame.
    jump: Option<usize>,
    /// The section at the top of the grid.
    active: usize,
    /// Most recent first. Unicode emoji and Zalo's text codes (`:d`).
    pub recent: Vec<String>,
    /// Kept by the user (the context menu of an emoji), oldest first.
    pub favorites: Vec<String>,
}

impl Picker {
    /// Moves `emoji` to the front of the recent list.
    pub fn used(&mut self, emoji: &str) {
        self.recent.retain(|e| e != emoji);
        self.recent.insert(0, emoji.to_owned());
        self.recent.truncate(MAX_RECENT);
    }

    /// Takes the preferences' lists, before the frame changes them.
    pub(crate) fn load(&mut self, ctx: &egui::Context) {
        if let Some(kept) = ctx.data(|d| d.get_temp::<std::sync::Arc<KeptEmoji>>(kept_id())) {
            self.recent.clone_from(&kept.recent);
            self.favorites.clone_from(&kept.favorites);
        }
    }

    /// Hands back what the frame changed.
    pub(crate) fn store(&self, ctx: &egui::Context) {
        let old = ctx.data(|d| d.get_temp::<std::sync::Arc<KeptEmoji>>(kept_id()));
        if old.is_some_and(|k| k.recent != self.recent || k.favorites != self.favorites) {
            let kept = std::sync::Arc::new(KeptEmoji {
                recent: self.recent.clone(),
                favorites: self.favorites.clone(),
            });
            ctx.data_mut(|d| d.insert_temp(changed_id(), kept));
        }
    }

    /// Adds `emoji` to the favourites, or takes it off them.
    pub fn toggle_favorite(&mut self, emoji: &str) {
        let had = self.favorites.len();
        self.favorites.retain(|e| e != emoji);
        if self.favorites.len() == had {
            self.favorites.push(emoji.to_owned());
        }
    }
}

/// The emoji matching every word of `query`: by the start of a Vietnamese word
/// ([`crate::emoji_vi`]), those first, or anywhere in the English name. A word typed with accents
/// matches only with them; one typed without matches either way.
pub fn search(query: &str) -> Vec<&'static str> {
    thread_local! {
        // Asked for again on every frame while it is on screen.
        static LAST: std::cell::RefCell<(String, Vec<&'static str>)> = std::cell::RefCell::default();
    }
    LAST.with_borrow_mut(|(last, found)| {
        if last != query {
            *found = find(query);
            query.clone_into(last);
        }
        found.clone()
    })
}

fn find(query: &str) -> Vec<&'static str> {
    let words: Vec<(String, String)> = query
        .split_whitespace()
        .map(|w| (zalor_model::text::nfc(w).to_lowercase(), fold_vietnamese(w)))
        .collect();
    if words.is_empty() {
        return Vec::new();
    }
    let vietnamese = |keywords: &str| {
        words.iter().all(|(typed, folded)| {
            keywords.split([',', ' ']).any(|k| {
                if typed == folded {
                    fold_vietnamese(k).starts_with(folded.as_str())
                } else {
                    k.starts_with(typed.as_str())
                }
            })
        })
    };
    let mut found: Vec<&'static str> = crate::emoji_vi::KEYWORDS
        .iter()
        .filter(|(_, keywords)| vietnamese(keywords))
        .map(|(e, _)| *e)
        .collect();
    for (emoji, name) in crate::emoji_data::CATEGORIES
        .iter()
        .flat_map(|(_, _, list)| list.iter())
    {
        if words
            .iter()
            .all(|(t, f)| t == f && name.contains(f.as_str()))
            && !found.contains(emoji)
        {
            found.push(emoji);
        }
    }
    found
}

/// The words shown for `emoji`: Vietnamese where there are some and `vietnamese`, else its name.
pub fn name_of(emoji: &str, vietnamese: bool) -> &'static str {
    vietnamese
        .then(|| crate::emoji_vi::KEYWORDS.iter().find(|(e, _)| *e == emoji))
        .flatten()
        .map(|(_, words)| *words)
        .or_else(|| {
            crate::emoji_data::CATEGORIES
                .iter()
                .flat_map(|(_, _, list)| list.iter())
                .find(|(e, _)| *e == emoji)
                .map(|(_, name)| *name)
        })
        .unwrap_or_default()
}

/// What to draw when there is no sheet for `key`: the Unicode emoji itself, or for one of Zalo's
/// text codes the emoji zalor draws for it.
fn fallback_of(key: &str) -> String {
    if key.is_ascii() {
        crate::composer::shortcuts::EMOTICONS
            .iter()
            .find(|(k, _)| *k == key)
            .map_or_else(|| key.to_owned(), |(_, e)| (*e).to_owned())
    } else {
        key.chars().next().map(String::from).unwrap_or_default()
    }
}

/// The width the panel has: [`PANEL_WIDTH`] where the window has room for it, the whole window
/// on a phone.
pub fn panel_width(ctx: &egui::Context) -> f32 {
    let screen = ctx.content_rect().width();
    let style = ctx.style_of(ctx.theme());
    let room = screen - egui::Frame::menu(&style).total_margin().sum().x;
    if layout::is_phone_dialog(screen) {
        room
    } else {
        room.min(PANEL_WIDTH)
    }
}

/// The height of the panel's scrolling part: `natural`, less in a window too short for it
/// (a phone on its side, or with the keyboard open). `chrome` is what the panel draws around it.
pub fn body_height(ctx: &egui::Context, natural: f32, chrome: f32) -> f32 {
    let room = ctx.content_rect().height() - COMPOSER_ROOM - chrome;
    room.clamp(MIN_BODY.min(natural), natural)
}

/// What [`tabs`] takes.
pub fn tabs_height(ctx: &egui::Context) -> f32 {
    input_mode::target(ctx, size::TABS)
}

/// The header: the tabs STICKER, EMOJI and GIF and, when `search` is given, the magnifier that
/// toggles it.
pub fn tabs(ui: &mut Ui, tab: &mut Tab, search: Option<&mut bool>) {
    let p = palette(ui);
    let width = panel_width(ui.ctx());
    ui.set_width(width);
    let height = tabs_height(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let side = input_mode::target(ui.ctx(), size::CONTROL);
    let room = if search.is_some() {
        side + space::XS
    } else {
        0.0
    };
    let mut strip =
        ui.new_child(egui::UiBuilder::new().max_rect(rect.with_max_x(rect.max.x - room)));
    components::tabs::show(
        &mut strip,
        "zalor-emoji-tabs",
        &[
            (Tab::Sticker, t("emoji.tab_sticker")),
            (Tab::Emoji, t("emoji.tab_emoji")),
            (Tab::Gif, t("emoji.tab_gif")),
        ],
        tab,
    );
    if let Some(open) = search {
        ui.painter().hline(
            rect.max.x - room..=rect.max.x,
            rect.bottom() - 0.5,
            Stroke::new(1.0, p.divider),
        );
        let button = Rect::from_center_size(
            pos(rect.right() - side / 2.0, rect.center().y),
            vec2(side, side),
        );
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(button));
        if IconButton::new(crate::icons::MAGNIFYING_GLASS, t("emoji.search_toggle"))
            .thin(17.0)
            .active(*open)
            .show(&mut child)
            .clicked()
        {
            *open = !*open;
        }
    }
}

fn pos(x: f32, y: f32) -> egui::Pos2 {
    egui::pos2(x, y)
}

/// One emoji cell: Zalo's sprite when the sheet is loaded, else zalor's art or the emoji font.
fn cell(ui: &mut Ui, key: &str, name: &str, side: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(side, side), Sense::click());
    if ui.is_rect_visible(rect) {
        if response.hovered() {
            let p = palette(ui);
            ui.painter()
                .rect_filled(rect.shrink(1.0), radius::CONTROL, p.row_hover);
        }
        crate::emoji_art::sprite(ui, key, &fallback_of(key), rect, PICTURE);
    }
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    crate::components::named(&response, || {
        if name.is_empty() { key } else { name }.to_owned()
    });
    if name.is_empty() {
        response
    } else {
        response.on_hover_text(name)
    }
}

/// The favourites as the grids see them, and the one the user added or removed.
struct Favorite<'a> {
    kept: &'a [String],
    toggled: Option<String>,
}

/// `keys` in as many columns as fit; the clicked one is stored in `picked`.
fn grid<'a>(
    ui: &mut Ui,
    keys: impl Iterator<Item = (&'a str, &'a str)>,
    picked: &mut Option<String>,
    favorite: &mut Favorite<'_>,
) {
    let keys: Vec<(&str, &str)> = keys.collect();
    let width = ui.available_width();
    let min = input_mode::target(ui.ctx(), CELL);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a handful of columns"
    )]
    let columns = ((width / min).floor() as usize).max(1);
    #[expect(clippy::cast_precision_loss, reason = "a handful of columns")]
    let side = width / columns as f32;
    for row in keys.chunks(columns) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            for (key, name) in row {
                let response = cell(ui, key, name, side);
                if response.clicked() {
                    *picked = Some((*key).to_owned());
                }
                // A right click, or a long press.
                response.context_menu(|ui| {
                    let words = if favorite.kept.iter().any(|e| e == key) {
                        t("emoji.favorite_remove")
                    } else {
                        t("emoji.favorite_add")
                    };
                    if Button::text(words).show(ui).clicked() {
                        favorite.toggled = Some((*key).to_owned());
                        ui.close();
                    }
                });
            }
        });
    }
}

/// What a button of the bottom bar shows.
enum BarIcon {
    Glyph(&'static str),
    Text(&'static str),
    Drawn(icons::Icon),
}

fn bar_icon(section: usize) -> BarIcon {
    match section {
        RECENT => BarIcon::Glyph(crate::composer::icons::CLOCK_COUNTER_CLOCKWISE),
        ZALO => BarIcon::Text("Z"),
        n => match crate::emoji_data::CATEGORIES.get(n - FIRST_CATEGORY) {
            Some(("people", ..)) => BarIcon::Drawn(icons::Icon::Hand),
            Some(("nature", ..)) => BarIcon::Drawn(icons::Icon::Leaf),
            Some(("food", ..)) => BarIcon::Drawn(icons::Icon::Burger),
            Some(("activity", ..)) => BarIcon::Drawn(icons::Icon::Ball),
            Some(("travel", ..)) => BarIcon::Drawn(icons::Icon::Plane),
            Some(("objects", ..)) => BarIcon::Drawn(icons::Icon::Bulb),
            Some(("symbols", ..)) => BarIcon::Drawn(icons::Icon::Symbols),
            _ => BarIcon::Glyph(crate::icons::SMILEY),
        },
    }
}

fn section_title(section: usize) -> &'static str {
    match section {
        RECENT => t("emoji.recent"),
        ZALO => t("emoji.zalo"),
        n => crate::emoji_data::CATEGORIES
            .get(n - FIRST_CATEGORY)
            .map_or("", |(_, title, _)| title),
    }
}

fn bar_height(ctx: &egui::Context) -> f32 {
    input_mode::target(ctx, BAR_HEIGHT - 4.0) + 4.0
}

/// The bottom bar: one button per section, the one in view highlighted. Returns the clicked one.
fn bar(ui: &mut Ui, sections: &[usize], active: usize) -> Option<usize> {
    let mut clicked = None;
    let scrolled = egui::ScrollArea::horizontal()
        .id_salt("zalor-emoji-bar")
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show(ui, |ui| clicked = bar_buttons(ui, sections, active));
    crate::components::scroll::finger_scroll(ui, &scrolled);
    clicked
}

/// The bar's buttons; wider than the panel where a finger needs more room than it has.
fn bar_buttons(ui: &mut Ui, sections: &[usize], active: usize) -> Option<usize> {
    let p = palette(ui);
    let panel = panel_width(ui.ctx());
    let height = bar_height(ui.ctx());
    #[expect(clippy::cast_precision_loss, reason = "a dozen sections")]
    let count = sections.len().max(1) as f32;
    let width = if input_mode::is_touch(ui.ctx()) {
        size::TOUCH_TARGET
    } else {
        ((panel - 2.0 * MARGIN) / count).min(BAR_BUTTON)
    };
    let total = (2.0 * MARGIN + width * count).max(panel);
    let (rect, _) = ui.allocate_exact_size(vec2(total, height), Sense::hover());
    ui.painter().hline(
        rect.x_range(),
        rect.top() + 0.5,
        Stroke::new(1.0, p.divider),
    );
    let mut clicked = None;
    for (i, section) in sections.iter().enumerate() {
        #[expect(clippy::cast_precision_loss, reason = "a dozen sections")]
        let button = Rect::from_min_size(
            pos(rect.left() + MARGIN + width * i as f32, rect.top() + 2.0),
            vec2(width, height - 4.0),
        );
        let response = ui
            .interact(
                button,
                ui.make_persistent_id(("emoji-bar", *section)),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(section_title(*section));
        crate::components::named_choice(&response, *section == active, || {
            section_title(*section).to_string()
        });
        if response.clicked() {
            clicked = Some(*section);
        }
        let on = *section == active;
        let color = if on { p.primary } else { p.text_secondary };
        let painter = ui.painter();
        if response.hovered() {
            painter.rect_filled(button.shrink2(vec2(1.0, 3.0)), radius::CONTROL, p.row_hover);
        }
        let center = button.center();
        match bar_icon(*section) {
            BarIcon::Glyph(g) => crate::widgets::thin_glyph(painter, center, g, 22.0, color),
            BarIcon::Text(text) => {
                painter.text(
                    center,
                    Align2::CENTER_CENTER,
                    text,
                    semibold(text::LARGE),
                    color,
                );
            }
            BarIcon::Drawn(icon) => icons::paint(painter, icon, center, 21.0, color),
        }
    }
    clicked
}

/// The EMOJI tab: Recent, Zalo and the categories in a scrolling grid with the bar below (the
/// header is [`tabs`]). Returns the text the user picked: a Unicode emoji or one of Zalo's text
/// codes (also added to the recent list).
#[expect(
    clippy::too_many_lines,
    reason = "the picker's sections, top to bottom"
)]
pub fn picker(ui: &mut Ui, state: &mut Picker) -> Option<String> {
    let mut picked: Option<String> = None;
    let panel = panel_width(ui.ctx());
    ui.set_width(panel);
    let mut chrome = tabs_height(ui.ctx()) + bar_height(ui.ctx());
    if state.search_open {
        chrome += input_mode::target(ui.ctx(), size::CONTROL) + space::S;
        ui.add_space(space::S);
        let field = TextField::search("zalor-emoji-search", &mut state.search)
            .hint(t("emoji.search"))
            .show(ui);
        if field.gained_focus() || state.search.is_empty() && !field.has_focus() {
            // Focus the field when it opens.
            field.request_focus();
        }
    } else {
        state.search.clear();
    }
    let has_recent = !state.recent.is_empty() || !state.favorites.is_empty();
    let kept = state.favorites.clone();
    let mut favorite = Favorite {
        kept: &kept,
        toggled: None,
    };
    let sections: Vec<usize> = std::iter::once(RECENT)
        .filter(|_| has_recent)
        .chain(ZALO..FIRST_CATEGORY + crate::emoji_data::CATEGORIES.len())
        .collect();
    let searching = !state.search.trim().is_empty();
    let jump = state.jump.take();
    let mut tops: Vec<(usize, f32)> = Vec::new();
    let mut clip_top = 0.0;
    let height = body_height(ui.ctx(), GRID_HEIGHT, chrome);
    let scrolled = egui::ScrollArea::vertical()
        .id_salt("zalor-emoji-picker")
        .max_height(height)
        .min_scrolled_height(height)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            clip_top = ui.clip_rect().top();
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(MARGIN as i8, 0))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    ui.set_width(panel - 2.0 * MARGIN);
                    if searching {
                        let found = search(&state.search);
                        if found.is_empty() {
                            ui.add_space(space::L);
                            crate::components::note::muted(ui, t("emoji.search_none"));
                        }
                        grid(
                            ui,
                            found.iter().map(|e| (*e, "")),
                            &mut picked,
                            &mut favorite,
                        );
                        return;
                    }
                    let mut heading = |ui: &mut Ui, section: usize| {
                        ui.add_space(space::M);
                        let p = palette(ui);
                        let r = ui.label(
                            RichText::new(section_title(section))
                                .font(semibold(text::SMALL))
                                .color(p.text),
                        );
                        tops.push((section, r.rect.top()));
                        if jump == Some(section) {
                            r.scroll_to_me(Some(egui::Align::TOP));
                        }
                        ui.add_space(space::S);
                    };
                    if has_recent {
                        heading(ui, RECENT);
                        if !kept.is_empty() {
                            let all = kept.iter().map(|e| (e.as_str(), ""));
                            grid(ui, all, &mut picked, &mut favorite);
                            ui.separator();
                        }
                        let recent = state.recent.clone();
                        let all = recent.iter().map(|e| (e.as_str(), ""));
                        grid(ui, all, &mut picked, &mut favorite);
                    }
                    heading(ui, ZALO);
                    grid(
                        ui,
                        ZALO_SET[..ZALO_SET_SHOWN].iter().map(|(k, ..)| (*k, *k)),
                        &mut picked,
                        &mut favorite,
                    );
                    for (i, (_, _, list)) in crate::emoji_data::CATEGORIES.iter().enumerate() {
                        heading(ui, FIRST_CATEGORY + i);
                        let all = list.iter().map(|(e, name)| (*e, *name));
                        grid(ui, all, &mut picked, &mut favorite);
                    }
                });
        });
    crate::components::scroll::finger_scroll(ui, &scrolled);
    if let Some(section) = jump {
        state.active = section;
    } else if let Some((section, _)) = tops.iter().rev().find(|(_, top)| *top <= clip_top + 8.0) {
        state.active = *section;
    }
    let active = if sections.contains(&state.active) {
        state.active
    } else {
        sections.first().copied().unwrap_or(ZALO)
    };
    if let Some(section) = bar(ui, &sections, active) {
        state.jump = Some(section);
        state.search_open = false;
        state.search.clear();
        ui.ctx().request_repaint();
    }
    if let Some(e) = favorite.toggled {
        state.toggle_favorite(&e);
    }
    if let Some(e) = &picked {
        state.used(e);
    }
    picked
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::epaint::text::{Fonts, TextOptions};

    #[test]
    fn full_table_has_glyphs_and_single_code_points() {
        let mut fonts = Fonts::new(TextOptions::default(), crate::fonts::definitions());
        let mut n = 0;
        for (_, _, list) in crate::emoji_data::CATEGORIES {
            for (emoji, name) in *list {
                assert!(
                    fonts.has_glyphs(&egui::FontId::proportional(20.0), emoji),
                    "{name}"
                );
                assert_eq!(emoji.chars().count(), 1);
                n += 1;
            }
        }
        assert!(n > 700, "{n}");
    }

    #[test]
    fn vietnamese_words_with_and_without_accents() {
        let heart = "\u{2764}";
        for q in ["tim", "trái tim", "trai tim", "yêu", "YEU", "heart"] {
            assert!(search(q).contains(&heart), "{q}");
        }
        assert!(search("cười").contains(&"\u{1f600}"));
        assert!(!search("cưới").contains(&"\u{1f600}"), "accents count");
        assert!(search("chó").contains(&"\u{1f436}"));
        assert!(!search("chờ").contains(&"\u{1f436}"));
        assert_eq!(name_of(heart, true), "tim, trái tim, yêu");
        assert_eq!(name_of("\u{1f600}", false), "grinning face");
        let mut p = Picker::default();
        p.toggle_favorite(heart);
        assert_eq!(p.favorites, [heart]);
        p.toggle_favorite(heart);
        assert!(p.favorites.is_empty());
    }

    #[test]
    fn search_and_recent() {
        assert!(search("black heart").contains(&"\u{2764}"));
        assert!(search("tim").contains(&"\u{2764}"));
        assert!(search("grinning").contains(&"\u{1f600}"));
        assert!(search("   ").is_empty());
        let mut p = Picker::default();
        for i in 0..30 {
            p.used(&i.to_string());
        }
        p.used("5");
        assert_eq!(p.recent.len(), MAX_RECENT);
        assert_eq!(p.recent[0], "5");
    }

    #[test]
    fn picker_draws_headless() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let mut p = Picker::default();
            p.used("\u{1f600}");
            assert_eq!(picker(ui, &mut p), None);
            p.search = "cat".into();
            assert_eq!(picker(ui, &mut p), None);
        });
        out.textures_delta.clear();
    }

    // Two halves of each window's controls.
    crate::test_support::shards!(the_menus_of_the_emoji_picker_fit:
        shard_0 shard_1 shard_2 shard_3 shard_4 shard_5 shard_6 shard_7);

    fn the_menus_of_the_emoji_picker_fit(shard: usize, count: usize) {
        for piece in crate::menu_check::pieces(2).skip(shard).step_by(count) {
            let make = || {
                let mut state = Picker::default();
                move |ui: &mut Ui| {
                    picker(ui, &mut state);
                }
            };
            let menus = crate::menu_check::menus_fit_in("emoji picker", 1, make, [piece]);
            crate::menu_check::assert_opens(&menus, "Add to favourites");
        }
    }
}

#[cfg(test)]
mod sheet_tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Arc;

    /// A synthetic 51 x 41 sheet of 2 px cells with `:d` and `:)`: nothing of Zalo's art.
    fn fixture() -> zalor_model::EmojiSheet {
        let cells = HashMap::from([(":d".to_owned(), (42, 1)), (":)".to_owned(), (42, 8))]);
        zalor_model::EmojiSheet {
            width: 102,
            height: 82,
            rgba: vec![200; 102 * 82 * 4].into(),
            columns: 51,
            cells: Arc::new(cells),
        }
    }

    fn painted(ctx: &egui::Context, picker: &mut Picker) -> Vec<egui::TextureId> {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            assert_eq!(super::picker(ui, picker), None);
        });
        out.textures_delta.clear();
        let mut ids = Vec::new();
        for s in &out.shapes {
            if let egui::Shape::Mesh(m) = &s.shape {
                ids.push(m.texture_id);
            }
        }
        ids
    }

    #[test]
    fn zalo_cells_come_from_the_sheet_and_fall_back_to_own_art_without_it() {
        for with_sheet in [false, true] {
            let ctx = egui::Context::default();
            crate::fonts::install(&ctx);
            crate::theme::apply(&ctx);
            if with_sheet {
                crate::emoji_art::install(&ctx, fixture());
            }
            let ids = painted(&ctx, &mut Picker::default());
            let sheet = crate::emoji_art::installed(&ctx).map(|s| s.texture_id());
            assert_eq!(sheet.is_some(), with_sheet);
            // With the sheet the pictures come from it; without, zalor's own art (a different
            // texture) still draws the faces it has.
            assert_eq!(
                sheet.is_some_and(|id| ids.contains(&id)),
                with_sheet,
                "{ids:?}"
            );
            assert!(!ids.is_empty(), "sheet: {with_sheet}");
        }
    }

    #[test]
    fn picking_a_zalo_cell_returns_its_code_and_a_unicode_one_itself() {
        let mut p = Picker::default();
        p.used(":d");
        p.used("\u{1F600}");
        assert_eq!(p.recent, ["\u{1F600}", ":d"]);
        assert_eq!(fallback_of(":d"), "\u{1F604}");
        assert_eq!(fallback_of("\u{1F600}"), "\u{1F600}");
        assert_eq!(fallback_of(":unknown"), ":unknown");
    }
}
