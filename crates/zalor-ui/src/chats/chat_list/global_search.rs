//! The global search as the chat list shows it: the filters typed into the box or picked on
//! chips, what is asked of the history on this device, and the results.

use super::ChatList;
use super::rows::{find_phone_row, looks_like_phone};
use crate::components::button::Button;
use crate::components::scroll::finger_scroll;
use crate::i18n::{t, tf};
use crate::search_panel::{Keys, SearchPick, Told};
use crate::tokens::space;
use crate::typed;
use egui::{Key, Modifiers, Ui};
use zalor_model::search_filter::{Filter, MAX_MORE_PAGES};
use zalor_model::search_syntax::{self, Op};
use zalor_model::{ConvId, State};

/// How far the results of one search have been scrolled.
#[derive(Default)]
pub(super) struct Pages {
    of: (String, Filter),
    more: u16,
    /// The history's answer count when the last page was asked for.
    asked_at: u64,
}

impl Pages {
    /// The further pages wanted of the search for `words` narrowed by `filter`.
    fn of(&mut self, words: &str, filter: &Filter) -> u16 {
        if self.of.0 != words || self.of.1 != *filter {
            self.of = (words.to_owned(), filter.clone());
            self.more = 0;
        }
        self.more
    }

    /// The end of the results is on screen. Returns whether a further page is asked for: not
    /// before the history answered for the last one.
    fn scrolled_to_end(&mut self, answers: u64) -> bool {
        if self.more >= MAX_MORE_PAGES || (self.more > 0 && answers == self.asked_at) {
            return false;
        }
        self.more += 1;
        self.asked_at = answers;
        true
    }
}

impl ChatList {
    /// The arrows and Enter go to the results while the search box has text and the cursor; an
    /// input method that is composing keeps them.
    pub(super) fn take_result_keys(&mut self, ui: &Ui) {
        let take = self.search_focused && !self.search.trim().is_empty() && !self.composing;
        self.result_keys = if take {
            ui.input_mut(|i| Keys {
                up: i.consume_key(Modifiers::NONE, Key::ArrowUp),
                down: i.consume_key(Modifiers::NONE, Key::ArrowDown),
                enter: i.consume_key(Modifiers::NONE, Key::Enter),
            })
        } else {
            Keys::default()
        };
    }

    /// The next (`by` 1) or previous message result of the search; `false` when there is none.
    pub(crate) fn step_result(&mut self, by: i32, state: &State) -> bool {
        if self.search.trim().is_empty() {
            return false;
        }
        // The list may not have been drawn since something went or was hidden.
        self.stepped = self.panel.step(by, state);
        self.stepped.is_some()
    }

    /// The global search results in place of the list. A click opens the conversation (and
    /// remembers the message to scroll to, see [`ChatList::drive`]).
    pub(super) fn show_search(&mut self, ui: &mut Ui, state: &State) -> Option<ConvId> {
        // All of it in one scroll: on a short window the filters leave the results no room of
        // their own.
        let scrolled = egui::ScrollArea::vertical()
            .auto_shrink(false)
            .id_salt(("zalor-search-results", self.panel.files))
            .show(ui, |ui| self.search_view(ui, state));
        finger_scroll(ui, &scrolled);
        scrolled.inner
    }

    fn search_view(&mut self, ui: &mut Ui, state: &State) -> Option<ConvId> {
        // Something went: nothing made before is shown, and it is asked again.
        if self.seen_removals != state.removals() {
            self.seen_removals = state.removals();
            self.cached = None;
            self.searching = None;
            self.stored_for = None;
        }
        if let Some(pick) = self.stepped.take() {
            return self.open_result(pick);
        }
        ui.add_space(space::XS);
        let typed_text = self.search.trim_start().to_owned();
        let query = typed_text.trim_end().to_owned();
        if self.keys_for != query {
            self.keys_for.clone_from(&query);
            self.panel.restart();
        }
        if looks_like_phone(&query) && find_phone_row(ui, &query) {
            self.find_phone = Some(query.clone());
            self.search.clear();
            return None;
        }
        if let Some(page) = crate::settings_search::show(ui, &query) {
            self.open_settings = Some(page);
            self.search.clear();
            return None;
        }
        let parsed = search_syntax::parse(&query);
        self.search_filter.conv = self.panel.only.clone();
        // The sender filters the "All results" tab, the type the "Files" tab; the date both.
        let mut filter = self.search_filter.clone();
        if self.panel.files {
            filter.sender = None;
            filter.mention = None;
            filter.kind = None;
        } else {
            filter.file_type = None;
        }
        let today = chrono::Local::now().date_naive();
        let chips = typed::apply(state, &parsed, &mut filter, today);
        if self.search_unread && !parsed.terms.iter().any(|t| t.op == Op::Unread) {
            let named = filter.convs.take();
            let named = named.map(|c| c.into_iter().map(|c| c.0).collect());
            typed::narrow(state, &mut filter, named, true);
        }
        if self.offered(ui, state, &typed_text, &chips) {
            return None;
        }
        let words = parsed.words.trim().to_owned();
        filter.more = self.pages.of(&words, &filter);
        let asked = (words.clone(), filter.clone());
        if self.stored_for.as_ref() != Some(&asked) {
            self.stored_for = Some(asked);
            self.out
                .commands
                .extend(state.search_stored(&words, &filter));
        }
        self.search_again(ui.ctx(), state, &words, filter.clone());
        let kind = if self.panel.files {
            crate::search_filter_ui::Chips::FileType
        } else {
            crate::search_filter_ui::Chips::Sender
        };
        let senders = self.senders.as_ref().map_or(&[][..], |(_, l)| &l[..]);
        let mut people = senders.to_vec();
        if let Some(me) = state.account().map(|a| &a.user_id)
            && !people.iter().any(|(id, _)| id == me)
        {
            people.insert(0, (me.clone(), t("search.you").to_owned()));
        }
        self.search_filter_row.unread = Some(self.search_unread);
        self.search_filter_row
            .show(ui, &mut self.search_filter, kind, &people);
        self.search_unread = self.search_filter_row.unread == Some(true);
        let Some(cached) = &self.cached else {
            crate::components::loading::compact(ui, None);
            return None;
        };
        let scope = state
            .search_scope()
            .filter(|(q, _)| *q == words)
            .map(|(_, s)| s);
        let told = Told {
            // With nothing to look for, nothing was asked.
            searching: self.searching.is_some()
                || (scope.is_none() && (!words.is_empty() || filter.is_active())),
            scope,
            asked: self.said(state, &words, &chips),
            capped: filter.more >= MAX_MORE_PAGES,
        };
        let results = &cached.results;
        let pick = self.panel.show(ui, state, results, &told, self.result_keys);
        if self.panel.at_end && self.pages.scrolled_to_end(state.stored_rev()) {
            ui.ctx().request_repaint();
        }
        self.open_result(pick?)
    }

    /// The line under the box: what the typed filters were read as, what to offer for the one
    /// being typed, and "Save search". Returns whether the box was changed.
    fn offered(&mut self, ui: &mut Ui, state: &State, text: &str, chips: &[typed::Chip]) -> bool {
        let suggestions = typed::suggestions(state, text);
        let trimmed = text.trim();
        let saved = state.search_words().saved.iter().any(|s| s == trimmed);
        let mut change = None;
        // A margin, so what wraps starts where the first line does.
        let margin = egui::Frame::new().inner_margin(egui::Margin::symmetric(space::L as i8, 0));
        margin.show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for chip in chips {
                    let label = format!("{}  {}", chip.label, crate::icons::X);
                    if Button::secondary(&label).show(ui).clicked() {
                        change = Some(search_syntax::without(text, &chip.raw));
                    }
                }
                for suggestion in &suggestions {
                    if Button::text(&suggestion.label).show(ui).clicked() {
                        change = Some(suggestion.text.clone());
                    }
                }
                let label = t(if saved {
                    "find.remove_saved"
                } else {
                    "find.save"
                });
                if suggestions.is_empty() && Button::text(label).show(ui).clicked() {
                    if saved {
                        self.out.unsave = Some(trimmed.to_owned());
                    } else {
                        self.out.save = Some(trimmed.to_owned());
                    }
                }
            });
        });
        let Some(change) = change else {
            return false;
        };
        self.search = change;
        // Typing goes on where it was.
        self.focus_search = true;
        ui.ctx().request_repaint();
        true
    }

    /// What was looked for, in words.
    fn said(&self, state: &State, words: &str, chips: &[typed::Chip]) -> String {
        let mut said = Vec::new();
        if !words.is_empty() {
            said.push(format!("\u{201c}{words}\u{201d}"));
        }
        said.extend(chips.iter().map(|c| c.label.clone()));
        let filter: &Filter = &self.search_filter;
        if let Some(sender) = &filter.sender
            && !self.panel.files
        {
            said.push(tf(
                "find.chip_from",
                &[("name", state.display_name(sender))],
            ));
        }
        if let Some(kind) = filter.kind {
            said.push(typed::kind_text(kind).to_owned());
        }
        if filter.from.is_some() || filter.to.is_some() {
            said.push(crate::search_filter_ui::chip_text(filter.from, filter.to));
        }
        if self.search_unread {
            said.push(t("find.unread").to_owned());
        }
        said.join(", ")
    }

    fn open_result(&mut self, pick: SearchPick) -> Option<ConvId> {
        if let SearchPick::Narrow(conv) = pick {
            self.panel.only = conv;
            return None;
        }
        self.out.word = Some(self.search.trim().to_owned());
        match pick {
            SearchPick::Narrow(_) => None,
            SearchPick::Conv { conv, msg } => {
                self.out.searched = Some(conv.clone());
                match msg {
                    // The results stay: back from the message, or on to the next one.
                    Some(msg) => self.out.jump = Some((conv.clone(), msg)),
                    None => self.end_search(),
                }
                Some(conv)
            }
            SearchPick::Person { user, name, avatar } => {
                self.end_search();
                // No chat yet: `drive` makes the local one, as the contacts do.
                self.out.person = Some((user, name, avatar));
                None
            }
        }
    }

    fn end_search(&mut self) {
        self.search.clear();
        self.panel.only = None;
    }
}

#[cfg(test)]
mod look_tests;

#[cfg(test)]
mod page_tests {
    use super::*;

    #[test]
    fn one_page_per_answer_up_to_the_cap_and_from_the_start_for_a_new_search() {
        let mut pages = Pages::default();
        let filter = Filter::default();
        assert_eq!(pages.of("a", &filter), 0);
        assert!(pages.scrolled_to_end(1));
        assert!(!pages.scrolled_to_end(1), "the history has not answered");
        assert_eq!(pages.of("a", &filter), 1);
        for answers in 2..40 {
            pages.scrolled_to_end(answers);
        }
        assert_eq!(pages.of("a", &filter), MAX_MORE_PAGES);
        assert_eq!(pages.of("b", &filter), 0);
    }
}

#[cfg(test)]
mod gone_tests;
#[cfg(test)]
mod unicode_tests;
