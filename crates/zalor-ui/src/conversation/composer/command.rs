//! The `@gif` and `@sticker` commands of the input, like Zalo PC (`TagNameHelper`): picked from
//! the `@` suggestions at the start of a message, the rest of the line searches, and the results
//! sit above the input. Enter sends the first one, a click sends any, Escape leaves the command.
//! In a chat that may be encrypted the words go to Zalo only on Enter, which then sends nothing.
//! PC's third command, `@guggy`, needs the Guggy provider, which zalor does not have.

use egui::{Id, Rect, Sense, Ui, pos2, vec2};
use zalor_model::my_stickers::MyStickersEdit;
use zalor_model::{ConvId, GifItem, MentionKind, State, StickerInfo};

use super::suggest::Candidate;
use super::{Request, gifs};
use crate::i18n::t;
use crate::sticker_view::{self, Play};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Gif,
    Sticker,
}

impl Kind {
    const ALL: [Self; 2] = [Self::Gif, Self::Sticker];

    fn name(self) -> &'static str {
        match self {
            Self::Gif => "gif",
            Self::Sticker => "sticker",
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Self::Gif => t("command.gif"),
            Self::Sticker => t("command.sticker"),
        }
    }
}

/// The command `text` is in, and what it searches for.
pub(super) fn parse(text: &str) -> Option<(Kind, &str)> {
    let rest = text.strip_prefix('@')?;
    Kind::ALL.into_iter().find_map(|kind| {
        let n = kind.name().len();
        let head = rest.get(..n)?;
        let query = rest.get(n..)?.strip_prefix(' ')?;
        (head.eq_ignore_ascii_case(kind.name()) && !query.contains('\n'))
            .then(|| (kind, query.trim()))
    })
}

/// Whether `query`, typed after an `@` that starts the message, may still become a command.
pub(super) fn matches(query: &str) -> bool {
    let q = query.to_ascii_lowercase();
    Kind::ALL.iter().any(|k| k.name().starts_with(&q))
}

/// The commands among the `@` suggestions for `query`.
pub(super) fn candidates(query: &str) -> Vec<Candidate> {
    let q = query.to_ascii_lowercase();
    Kind::ALL
        .into_iter()
        .filter(|k| k.name().starts_with(&q))
        .map(|k| Candidate {
            id: format!("cmd_{}", k.name()),
            name: k.name().to_owned(),
            detail: k.hint().to_owned(),
            kind: MentionKind::User,
            avatar: None,
        })
        .collect()
}

/// A result picked from the strip.
pub(super) enum Pick {
    Gif(GifItem),
    Sticker(StickerInfo),
}

/// Most results shown.
const SHOWN: usize = 8;
const CELL: egui::Vec2 = vec2(72.0, 72.0);
/// `throttle(_searchGifs, 200)`.
const SEARCH_DELAY: f64 = 0.2;

#[derive(Default)]
pub(super) struct CommandStrip {
    /// What the input holds, since when.
    typed: (String, f64),
    /// What the last search asked for.
    sent: Option<(ConvId, Kind, String)>,
}

impl CommandStrip {
    /// Asks for the results of `query` and draws them above `input`. `enter` picks the first.
    #[allow(clippy::too_many_arguments)] // one pass of the strip: what to search and where
    pub(super) fn show(
        &mut self,
        ui: &Ui,
        state: &State,
        conv: &ConvId,
        input: Rect,
        (kind, query): (Kind, &str),
        enter: bool,
        requests: &mut Vec<Request>,
    ) -> Option<Pick> {
        let asks = crate::e2ee::search_asks(ui.ctx());
        let waits = self.search(ui, conv, (kind, query), asks, enter, requests);
        let gifs: Vec<&GifItem> = match kind {
            Kind::Gif => {
                // As in the GIF tab, one character is no search.
                let feed = match state.gifs().search() {
                    Some((_, feed)) if query.chars().count() > 1 => feed,
                    _ => state.gifs().trending(),
                };
                feed.items().iter().take(SHOWN).collect()
            }
            Kind::Sticker => Vec::new(),
        };
        let stickers: Vec<&StickerInfo> = match (kind, state.composer().sticker_search()) {
            (Kind::Sticker, Some((keyword, Some(found)))) if keyword == query => {
                found.into_iter().take(SHOWN).collect()
            }
            _ => Vec::new(),
        };
        let mut pick = None;
        // That Enter asked for the search, or there is nothing searched to send from yet.
        if enter && !waits {
            pick = gifs
                .first()
                .map(|g| Pick::Gif((*g).clone()))
                .or_else(|| stickers.first().map(|s| Pick::Sticker((*s).clone())));
        }
        let p = crate::theme::palette(ui);
        let height = CELL.y + 34.0;
        egui::Area::new(Id::unique("zalor-command-strip"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos2(input.min.x, input.min.y - height - 4.0))
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style())
                    .fill(p.surface)
                    .show(ui, |ui| {
                        ui.set_width(input.width().max(240.0));
                        ui.label(
                            egui::RichText::new(kind.hint())
                                .small()
                                .color(p.text_secondary),
                        );
                        if waits {
                            let line = egui::RichText::new(t("search.ask"))
                                .small()
                                .color(p.text_secondary);
                            ui.label(line);
                        }
                        crate::e2ee::search_line(ui);
                        let scrolled = egui::ScrollArea::horizontal().show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.set_min_height(CELL.y);
                                for gif in &gifs {
                                    let size = vec2(gifs::TILE.x, CELL.y);
                                    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                                    if crate::front::one_press(&gifs::tile(ui, state, gif, rect)) {
                                        pick = Some(Pick::Gif((*gif).clone()));
                                    }
                                }
                                for (i, s) in stickers.iter().enumerate() {
                                    let (cell, r) = ui.allocate_exact_size(CELL, Sense::click());
                                    crate::components::named(&r, || {
                                        format!("{} {}", t("preview.sticker"), i + 1)
                                    });
                                    sticker_view::paint(
                                        ui,
                                        state,
                                        cell.shrink(4.0),
                                        s,
                                        Id::unique("command-sticker").with(i),
                                        Play::Auto,
                                        r.hovered(),
                                    );
                                    let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
                                    if crate::front::one_press(&r) {
                                        pick = Some(Pick::Sticker((*s).clone()));
                                    }
                                }
                            });
                        });
                        crate::components::scroll::finger_scroll(ui, &scrolled);
                    });
            });
        if let Some(Pick::Gif(g)) = &pick {
            requests.push(Request::MyStickers(Box::new(MyStickersEdit::GifUsed(
                g.clone(),
            ))));
        }
        pick
    }

    /// Asks for the results when it is time. Returns whether they wait for Enter, which is then
    /// taken by the search rather than by a result.
    fn search(
        &mut self,
        ui: &Ui,
        conv: &ConvId,
        (kind, query): (Kind, &str),
        asks: bool,
        enter: bool,
        requests: &mut Vec<Request>,
    ) -> bool {
        let now = ui.input(|i| i.time);
        if self.typed.0 != query {
            self.typed = (query.to_owned(), now);
        }
        if kind == Kind::Gif {
            requests.push(Request::GifTrending);
        }
        let key = (conv.clone(), kind, query.to_owned());
        if query.is_empty() || self.sent.as_ref() == Some(&key) {
            return false;
        }
        if asks {
            if !enter {
                return true;
            }
        } else {
            let wait = SEARCH_DELAY - (now - self.typed.1);
            if wait > 0.0 {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs_f64(wait));
                return false;
            }
        }
        self.sent = Some(key);
        requests.push(match kind {
            Kind::Gif => Request::GifSearch(query.to_owned()),
            Kind::Sticker => Request::SearchStickers(query.to_owned()),
        });
        asks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_needs_its_name_and_a_space_at_the_start() {
        assert_eq!(parse("@gif "), Some((Kind::Gif, "")));
        assert_eq!(parse("@GIF  cat "), Some((Kind::Gif, "cat")));
        assert_eq!(parse("@sticker hi"), Some((Kind::Sticker, "hi")));
        for no in [
            "@gif",
            "@gifs a",
            "a @gif b",
            "@gif a\nb",
            "@Ngọc Anh",
            "@gi",
        ] {
            assert_eq!(parse(no), None, "{no}");
        }
        assert_eq!(candidates("").len(), 2);
        assert_eq!(candidates("st")[0].name, "sticker");
        assert!(matches("gi") && !matches("bob"));
    }
}
