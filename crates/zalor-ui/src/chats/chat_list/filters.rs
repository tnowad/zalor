//! The filters over the list: unread, mentions, groups, people, "their message is last" and
//! waiting to be sent, all combinable with each other and a label.

use egui::Ui;
use zalor_model::organizer::arrange::ChatKind;
use zalor_model::{Conversation, SpecialChat, State, Timestamp};

use crate::components::button::Button;
use crate::i18n::{t, tf};
use crate::time_fmt;
use crate::tokens::{pad, space};

/// What is filtered to; the default lets everything through.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Filters {
    /// Only the conversations with this label ("Phân loại").
    pub label: Option<i64>,
    pub unread: bool,
    /// Only the groups that mentioned the account in the last so many days.
    pub mentions: Option<i64>,
    pub kind: ChatKind,
    /// The newest message is theirs.
    pub unanswered: bool,
    /// Something is still waiting to be sent, or failed.
    pub waiting: bool,
}

/// One filter that is on, to show and to take off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Chip {
    Label,
    Unread,
    Mentions,
    Kind,
    Unanswered,
    Waiting,
}

impl Filters {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn chips(&self) -> impl Iterator<Item = Chip> {
        [
            (self.unread, Chip::Unread),
            (self.mentions.is_some(), Chip::Mentions),
            (self.kind != ChatKind::Any, Chip::Kind),
            (self.unanswered, Chip::Unanswered),
            (self.waiting, Chip::Waiting),
            (self.label.is_some(), Chip::Label),
        ]
        .into_iter()
        .filter_map(|(on, chip)| on.then_some(chip))
    }

    pub fn remove(&mut self, chip: Chip) {
        match chip {
            Chip::Label => self.label = None,
            Chip::Unread => self.unread = false,
            Chip::Mentions => self.mentions = None,
            Chip::Kind => self.kind = ChatKind::Any,
            Chip::Unanswered => self.unanswered = false,
            Chip::Waiting => self.waiting = false,
        }
    }

    pub fn name(&self, state: &State, chip: Chip) -> String {
        match chip {
            Chip::Label => state
                .labels()
                .iter()
                .find(|l| Some(l.id) == self.label)
                .map_or_else(String::new, zalor_model::Label::display_name),
            Chip::Unread => t("list.filter_unread").to_owned(),
            Chip::Mentions => t("list.filter_mentions").to_owned(),
            Chip::Kind if self.kind == ChatKind::Groups => t("list.filter_groups").to_owned(),
            Chip::Kind => t("list.filter_people").to_owned(),
            Chip::Unanswered => t("list.filter_theirs").to_owned(),
            Chip::Waiting => t("list.filter_waiting").to_owned(),
        }
    }

    /// Whether `conv` gets through. The open conversation stays under the filters that reading
    /// or answering it would change, so its row is not taken from under the pointer.
    pub fn passes(&self, state: &State, conv: &Conversation) -> bool {
        if self.is_empty() {
            return true;
        }
        let open = state.active() == Some(&conv.id);
        self.label
            .is_none_or(|id| state.label_of(&conv.id).is_some_and(|l| l.id == id))
            && match self.kind {
                ChatKind::Any => true,
                ChatKind::People => !conv.is_group() && conv.special == SpecialChat::None,
                ChatKind::Groups => conv.is_group(),
            }
            && (!self.unread || open || conv.has_unread())
            && (!self.unanswered || open || state.their_message_is_last(conv))
            && (!self.waiting || state.waiting_to_send(&conv.id))
            && self.mentions.is_none_or(|days| {
                let since = Timestamp(time_fmt::now().millis() - days * 86_400_000);
                open || state.mentioned_since(&conv.id, since)
            })
    }

    /// [`Self::passes`] for many chats of one `state`.
    pub(super) fn over(self, state: &State) -> impl Fn(&&Conversation) -> bool + '_ {
        // A label's chats are looked up once: asking each chat for its label would search
        // every label's list for every chat.
        let labelled = self.label.map(|id| state.chats_labelled(id));
        let rest = Self {
            label: None,
            ..self
        };
        move |c| labelled.as_ref().is_none_or(|set| set.contains(&c.id)) && rest.passes(state, c)
    }

    /// The text of the empty list.
    pub fn nothing_found(&self) -> &'static str {
        t(match self.chips().collect::<Vec<_>>()[..] {
            [Chip::Unread] => "list.no_unread_conversations",
            [Chip::Mentions] => "list.no_mention_conversations",
            [Chip::Label] => "list.no_label_conversations",
            _ => "list.no_filtered_conversations",
        })
    }

    /// The filters that are on, each a button that takes it off. Returns the one pressed.
    pub fn show_chips(&self, ui: &mut Ui, state: &State) -> Option<Chip> {
        if self.is_empty() {
            return None;
        }
        let mut removed = None;
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(pad::L, pad::XS))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(space::S, space::XS);
                ui.horizontal_wrapped(|ui| {
                    for chip in self.chips() {
                        let text = tf("list.filter_chip", &[("name", &self.name(state, chip))]);
                        if Button::secondary(&text).show(ui).clicked() {
                            removed = Some(chip);
                        }
                    }
                });
            });
        removed
    }
}
