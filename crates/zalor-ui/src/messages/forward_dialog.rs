//! The "Forward message" dialog: pick any number of conversations, add an optional note, send.

use egui::{Context, RichText, Ui};
use zalor_model::text::matches_search;
use zalor_model::{ConvId, ConversationKind, MessageBody, State};

use crate::components::checkbox::Checkbox;
use crate::components::dialog;
use crate::components::dialog::Footer;
use crate::components::text_field::TextField;
use crate::i18n::{t, tf};
use crate::picker::{self, PickAvatar, PickRow};
use crate::tokens::space;
use crate::{modal, theme};

/// What the dialog asks for when Forward is clicked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForwardRequest {
    /// The conversation of the message and its row id.
    pub conv: ConvId,
    pub uid: u64,
    /// Every row to forward: just `uid`, or the selection (the model puts them oldest first).
    pub uids: Vec<u64>,
    pub targets: Vec<ConvId>,
    pub note: String,
    /// "Show caption" was switched off.
    pub drop_caption: bool,
}

/// Whether one of the messages `uids` of `conv` is a photo or video with a caption.
fn has_caption(state: &State, conv: &ConvId, uids: &[u64]) -> bool {
    let Some(window) = state.messages(conv) else {
        return false;
    };
    uids.iter().any(|u| {
        window
            .by_uid(*u)
            .is_some_and(|m| matches!(&m.body, MessageBody::Attachment(a) if a.caption().is_some()))
    })
}

/// The dialog's state while it is open.
pub struct ForwardDialog {
    conv: ConvId,
    uid: u64,
    uids: Vec<u64>,
    search: String,
    picked: Vec<String>,
    note: String,
    drop_caption: bool,
}

/// The conversations the dialog offers, most recent first, narrowed by `search` (ignoring case
/// and accents).
pub fn candidates(state: &State, search: &str) -> Vec<PickRow> {
    let mut chats: Vec<_> = state
        .conversations()
        // Chats behind the PIN are not offered (nor their names shown).
        .filter(|c| !state.is_hidden(&c.id))
        .filter(|c| search.trim().is_empty() || matches_search(&c.name, search))
        .collect();
    chats.sort_by_key(|c| std::cmp::Reverse(c.last_activity));
    chats
        .into_iter()
        .map(|c| PickRow {
            key: c.id.as_str().to_owned(),
            name: c.name.clone(),
            avatar: PickAvatar::Chat(c.id.clone()),
            detail: match c.kind {
                ConversationKind::Group { member_count } => {
                    tf("conv.members", &[("n", &member_count.to_string())])
                }
                ConversationKind::Direct { .. } => String::new(),
            },
        })
        .collect()
}

impl ForwardDialog {
    pub fn new(conv: ConvId, uid: u64) -> Self {
        Self {
            conv,
            uid,
            uids: vec![uid],
            search: String::new(),
            picked: Vec::new(),
            note: String::new(),
            drop_caption: false,
        }
    }

    /// The dialog for the selected rows `uids` (selection mode's Share); `None` for none.
    pub fn many(conv: ConvId, uids: Vec<u64>) -> Option<Self> {
        let mut d = Self::new(conv, *uids.first()?);
        d.uids = uids;
        Some(d)
    }

    /// The request the dialog makes now.
    pub fn request(&self) -> ForwardRequest {
        ForwardRequest {
            conv: self.conv.clone(),
            uid: self.uid,
            uids: self.uids.clone(),
            targets: self.picked.iter().map(ConvId::new).collect(),
            note: self.note.trim().to_owned(),
            drop_caption: self.drop_caption,
        }
    }

    /// Whether the dialog is for the message `uid` of `conv`.
    pub fn is_for(&self, conv: &ConvId) -> bool {
        &self.conv == conv
    }

    /// Shows the dialog. Returns the request when Forward was clicked, and whether the dialog
    /// is done.
    pub fn show(&mut self, ctx: &Context, state: &State) -> (Option<ForwardRequest>, bool) {
        let (send, closed) = modal::show_form(
            ctx,
            "zalor-forward",
            t("chat.forward_title"),
            420.0,
            true,
            self,
            |ui, this| this.body(ui, state),
            |ui, this| this.footer(ui, state),
        );
        if send {
            (Some(self.request()), true)
        } else {
            (None, closed)
        }
    }

    fn body(&mut self, ui: &mut Ui, state: &State) {
        let p = theme::palette(ui);
        ui.add_space(space::L);
        if self.uids.len() > 1 {
            ui.horizontal(|ui| {
                ui.add_space(space::XL);
                ui.label(
                    RichText::new(tf("msg.selected_n", &[("n", &self.uids.len().to_string())]))
                        .color(p.text_secondary)
                        .italics(),
                );
            });
            ui.add_space(space::S);
        } else if let Some(m) = state.messages(&self.conv).and_then(|w| w.by_uid(self.uid)) {
            ui.horizontal(|ui| {
                ui.add_space(space::XL);
                // Cut short: a long line would widen the dialog past the window.
                let preview = RichText::new(crate::call_text::localize(&m.body.preview_text()))
                    .color(p.text_secondary)
                    .italics();
                ui.add(egui::Label::new(preview).truncate());
            });
            ui.add_space(space::S);
        }
        if has_caption(state, &self.conv, &self.uids) {
            dialog::body(ui, |ui| {
                let keep = !self.drop_caption;
                let id = egui::Id::unique("zalor-forward-caption");
                if Checkbox::new(id, keep, t("chat.forward_keep_caption"))
                    .show_row(ui, None)
                    .clicked()
                {
                    self.drop_caption = keep;
                }
            });
        }
        picker::search_field(ui, &mut self.search, t("chat.forward_search"));
        ui.add_space(space::S);
        ui.separator();
        let rows = candidates(state, &self.search);
        picker::list(
            ui,
            state,
            &rows,
            &mut self.picked,
            "zalor-forward-list",
            300.0,
        );
        ui.separator();
        dialog::body(ui, |ui| {
            TextField::new("zalor-forward-note", &mut self.note)
                .hint(t("chat.forward_note"))
                .show(ui);
        });
    }

    fn footer(&self, ui: &mut Ui, state: &State) -> bool {
        // By the button, so that it is read however short the window.
        let plain = |key: &String| state.e2ee(&ConvId::new(key.as_str())).is_none();
        if state.e2ee(&self.conv).is_some() && self.picked.iter().any(plain) {
            dialog::body(ui, |ui| {
                crate::e2ee::copy_line(ui, state, &self.conv, "e2ee.copy_forward");
            });
        }
        let n = tf(
            "newgroup.selected",
            &[("n", &self.picked.len().to_string())],
        );
        Footer::new(t("chat.forward"))
            .without_cancel()
            .note(&n)
            .enabled(!self.picked.is_empty())
            .show(ui)
            .is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zalor_model::{ClientEvent, Conversation, Timestamp, UserId};

    fn state() -> State {
        let mut s = State::new();
        let mut a = Conversation::new(
            ConvId::new("u:1"),
            ConversationKind::Direct {
                peer: UserId::new("1"),
            },
            "Bình",
        );
        a.last_activity = Timestamp(5);
        let mut g = Conversation::new(
            ConvId::new("g:9"),
            ConversationKind::Group { member_count: 3 },
            "Nhóm Đà Nẵng",
        );
        g.last_activity = Timestamp(9);
        s.apply(ClientEvent::ConversationsLoaded(vec![a, g]));
        s
    }

    #[test]
    fn offers_every_chat_newest_first_and_filters_ignoring_accents() {
        let s = state();
        let names: Vec<String> = candidates(&s, "").into_iter().map(|r| r.name).collect();
        assert_eq!(names, ["Nhóm Đà Nẵng", "Bình"]);
        let found = candidates(&s, "da nang");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].detail, "3 members");
        assert!(candidates(&s, "zzz").is_empty());
    }

    #[test]
    fn a_hidden_chat_is_not_offered() {
        let mut s = state();
        s.apply(ClientEvent::List(zalor_model::ListEvent::HiddenSet(vec![
            ConvId::new("g:9"),
        ])));
        let names: Vec<String> = candidates(&s, "").into_iter().map(|r| r.name).collect();
        assert_eq!(names, ["Bình"]);
        assert!(candidates(&s, "da nang").is_empty());
    }

    #[test]
    fn the_request_carries_the_picks_and_a_trimmed_note() {
        let mut d = ForwardDialog::new(ConvId::new("u:1"), 7);
        picker::toggle(&mut d.picked, "g:9");
        picker::toggle(&mut d.picked, "u:1");
        d.note = "  hi  ".into();
        assert_eq!(
            d.request(),
            ForwardRequest {
                conv: ConvId::new("u:1"),
                uid: 7,
                uids: vec![7],
                targets: vec![ConvId::new("g:9"), ConvId::new("u:1")],
                note: "hi".into(),
                drop_caption: false,
            }
        );
    }
}
