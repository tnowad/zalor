//! Stickers suggested for the typed text, as PC's `StickerSuggestionHandler` (compact-app-pc.js
//! @18193619) and its popup (@10256300 .. @10283448):
//!
//! - when the input's text is one of the words of `sticker/suggest/keywords` (see
//!   [`zalor_model::sticker`]), a strip of the first four stickers from `suggest/stickers` shows
//!   above the input: 65 px stickers in an 88 px high row, animated as in a conversation;
//! - a click sends the sticker and clears the input (`_sendSuggestionSticker` ->
//!   `_clearBoxChatAndClosePopup`) with `zsource` 101 and the keyword as `suggestKeyword`;
//! - Tab picks the next sticker, Enter sends the picked one (without a pick it sends the text as
//!   usual), Escape hides the strip until the text changes (`changeSelectedIndex`);
//! - it can be turned off in Settings ("Sticker suggestions").

#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "pixel and frame counts are small"
)]

use crate::tokens::{pad, radius};
use egui::{Context, Id, Key, Modifiers, Rect, Sense, Ui, pos2, vec2};
use zalor_model::{State, StickerInfo};

use super::{ComposerOutput, Request};
use crate::components::icon_button::IconButton;
use crate::i18n::t;
use crate::input_mode;
use crate::sticker_view::{self, PANEL_SIDE, Play};
use crate::tokens::space;

/// The strip's height (`height: "88px"`).
/// The strip's close button with a mouse.
const CLOSE: f32 = 20.0;
const STRIP_HEIGHT: f32 = 88.0;
/// A sticker's cell: 65 wide, 78 high (`getHeight()`).
const CELL: egui::Vec2 = vec2(PANEL_SIDE + 8.0, 78.0);

/// Whether the user wants suggestions, set from the app's preferences every frame.
#[derive(Clone, Copy, Debug)]
struct Enabled(bool);

/// Sets the "Sticker suggestions" preference for the composer.
pub fn set_enabled(ctx: &Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(Id::unique("zalor-sticker-suggest"), Enabled(on)));
}

fn enabled(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<Enabled>(Id::unique("zalor-sticker-suggest")))
        .is_none_or(|e| e.0)
}

#[derive(Debug, Default)]
pub struct StickerSuggest {
    /// The text suggestions were last asked for.
    asked: String,
    /// The text Escape hid the strip for.
    hidden_for: Option<String>,
    /// The picked sticker (Tab); `None` until the user picks one.
    picked: Option<usize>,
}

/// What the strip shows now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    pub keyword: String,
    pub stickers: Vec<StickerInfo>,
}

impl StickerSuggest {
    /// The stickers to show for `text`; asks for them when the text changed.
    pub fn update(
        &mut self,
        ctx: &Context,
        state: &State,
        text: &str,
        out: &mut Vec<ComposerOutput>,
    ) -> Option<Shown> {
        if !enabled(ctx) || text.trim().is_empty() {
            self.asked.clear();
            self.hidden_for = None;
            self.picked = None;
            return None;
        }
        if self.asked != text {
            text.clone_into(&mut self.asked);
            self.picked = None;
            out.push(ComposerOutput::Request(Request::SuggestStickers(
                text.to_owned(),
            )));
        }
        if self.hidden_for.as_deref() == Some(text) {
            return None;
        }
        self.hidden_for = None;
        let keyword = state.composer().suggestion_keyword(text)?;
        let stickers: Vec<StickerInfo> = state
            .composer()
            .suggested_stickers(&keyword)
            .into_iter()
            .cloned()
            .collect();
        (!stickers.is_empty()).then_some(Shown { keyword, stickers })
    }

    /// Hides the strip until `text` changes.
    pub fn hide(&mut self, text: &str) {
        self.hidden_for = Some(text.to_owned());
    }

    /// Tab, Enter and Escape while the strip shows; takes them from the text edit. Returns the
    /// sticker Enter sends.
    pub fn keys(&mut self, ui: &Ui, text: &str, shown: &Shown) -> Option<StickerInfo> {
        let len = shown.stickers.len();
        let mut send = None;
        ui.input_mut(|i| {
            if i.consume_key(Modifiers::NONE, Key::Tab) {
                self.picked = Some(self.picked.map_or(0, |p| (p + 1) % len));
            }
            if i.consume_key(Modifiers::SHIFT, Key::Tab) {
                self.picked = Some(self.picked.map_or(len - 1, |p| (p + len - 1) % len));
            }
            if i.consume_key(Modifiers::NONE, Key::Escape) {
                self.hidden_for = Some(text.to_owned());
            }
            if self.picked.is_some() && i.consume_key(Modifiers::NONE, Key::Enter) {
                send = self.picked.and_then(|p| shown.stickers.get(p)).cloned();
            }
        });
        send
    }

    /// Draws the strip above `input` (its left top corner); returns the clicked sticker.
    pub fn show(
        &mut self,
        ui: &Ui,
        state: &State,
        input: Rect,
        shown: &Shown,
    ) -> Option<StickerInfo> {
        let p = crate::theme::palette(ui);
        let close = input_mode::target(ui.ctx(), CLOSE);
        let width = input
            .width()
            .min(CELL.x * shown.stickers.len() as f32 + close + space::XL);
        let strip = Rect::from_min_size(
            pos2(input.min.x, input.min.y - STRIP_HEIGHT - 4.0),
            vec2(width, STRIP_HEIGHT),
        );
        let mut clicked = None;
        egui::Area::new(Id::unique("zalor-sticker-suggest-strip"))
            .order(egui::Order::Foreground)
            .fixed_pos(strip.min)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style())
                    .fill(p.surface)
                    .inner_margin(egui::Margin::symmetric(pad::XS, pad::S))
                    .show(ui, |ui| {
                        ui.set_height(STRIP_HEIGHT - 10.0);
                        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                        ui.set_max_width(width - space::M);
                        let scrolled = egui::ScrollArea::horizontal().show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let off =
                                    IconButton::new(crate::icons::X, t("composer.suggest_off"))
                                        .size(CLOSE)
                                        .show(ui);
                                if off.clicked() {
                                    crate::chat_prefs::turn_off_suggestions(ui.ctx());
                                }
                                for (i, s) in shown.stickers.iter().enumerate() {
                                    let (cell, response) =
                                        ui.allocate_exact_size(CELL, Sense::click());
                                    crate::components::named_choice(
                                        &response,
                                        self.picked == Some(i),
                                        || {
                                            format!(
                                                "{} {}",
                                                crate::i18n::t("preview.sticker"),
                                                i + 1
                                            )
                                        },
                                    );
                                    let picked = self.picked == Some(i);
                                    if picked || response.hovered() {
                                        ui.painter().rect_filled(
                                            cell,
                                            radius::CONTROL,
                                            p.row_hover,
                                        );
                                    }
                                    let picture = Rect::from_center_size(
                                        cell.center(),
                                        vec2(PANEL_SIDE, PANEL_SIDE),
                                    );
                                    sticker_view::paint(
                                        ui,
                                        state,
                                        picture,
                                        s,
                                        Id::unique("sticker-suggest").with(i),
                                        Play::Auto,
                                        response.hovered(),
                                    );
                                    if response
                                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                                        .clicked()
                                    {
                                        clicked = Some(s.clone());
                                    }
                                }
                            })
                        });
                        crate::components::scroll::finger_scroll(ui, &scrolled);
                    });
            });
        clicked
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::{Account, ClientEvent, UserId};

    fn state_with_keywords() -> State {
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Tôi".into(),
            phone: None,
            avatar_url: None,
        }));
        s.apply(ClientEvent::SuggestKeywordsLoaded {
            keywords: vec!["hello".into()],
            max_words: 2,
        });
        s
    }

    #[test]
    fn typing_a_keyword_asks_once_and_shows_the_answer() {
        let ctx = Context::default();
        let mut s = state_with_keywords();
        let mut sug = StickerSuggest::default();
        let mut out = Vec::new();
        assert!(sug.update(&ctx, &s, "hello", &mut out).is_none());
        assert_eq!(out.len(), 1, "asked for the text");
        sug.update(&ctx, &s, "hello", &mut out);
        assert_eq!(out.len(), 1, "once per text");
        s.apply(ClientEvent::StickerSuggestionsLoaded {
            keyword: "hello".into(),
            stickers: vec![StickerInfo {
                id: 3,
                ..StickerInfo::default()
            }],
        });
        let shown = sug.update(&ctx, &s, "hello", &mut out).unwrap();
        assert_eq!(shown.keyword, "hello");
        assert_eq!(shown.stickers[0].id, 3);
        assert!(sug.update(&ctx, &s, "hello there", &mut out).is_none());
        assert!(sug.update(&ctx, &s, "", &mut out).is_none());
    }

    #[test]
    fn turning_it_off_shows_nothing() {
        let ctx = Context::default();
        set_enabled(&ctx, false);
        let s = state_with_keywords();
        let mut out = Vec::new();
        assert!(
            StickerSuggest::default()
                .update(&ctx, &s, "hello", &mut out)
                .is_none()
        );
        assert!(out.is_empty());
    }
}
