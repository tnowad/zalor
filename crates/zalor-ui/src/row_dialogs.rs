//! The dialogs behind the chat list's row menu extras (`docs/re/chat-list-actions.md` §10 to
//! §13): "Add to group", "Set nickname", "Unfriend", "Report", and the hidden-chat PIN
//! (create or change).
//!
//! Each dialog turns into one model intent ([`State::add_members`], [`State::set_nickname`],
//! [`State::unfriend`], [`State::report_conversation`], [`State::set_hidden_pin`]) and the
//! model's command goes to the client through [`ModelCore::dispatch`].

use crate::clock::{Duration, Instant};

use egui::{Align, Context, Layout, RichText, Ui};
use zalor_model::text::matches_search;
use zalor_model::{
    ConvId, ConversationKind, HiddenPin, ReportReason, ReportState, State, UserId, is_valid_pin,
    pin_hash,
};

use crate::i18n::{t, tf};
use crate::model::ModelCore;
use crate::picker::{self, PickAvatar, PickRow};
use crate::{modal, theme};

/// What a row-menu extra opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Extra {
    AddToGroup,
    Nickname,
    Unfriend,
    Report,
}

impl Extra {
    /// The language key of the menu entry.
    pub fn label_key(self) -> &'static str {
        match self {
            Self::AddToGroup => "row.add_to_group",
            Self::Nickname => "row.nickname",
            Self::Unfriend => "row.unfriend",
            Self::Report => "row.report",
        }
    }
}

/// The person of a 1-1 conversation.
fn peer_of(state: &State, conv: &ConvId) -> Option<UserId> {
    match &state.conversation(conv)?.kind {
        ConversationKind::Direct { peer } => Some(peer.clone()),
        ConversationKind::Group { .. } => None,
    }
}

/// How long a conversation waits for the PIN to be saved before it is hidden anyway.
const PIN_WAIT: Duration = Duration::from_secs(20);

/// The dialog that is open, if any.
enum Open {
    AddToGroup {
        peer: UserId,
        search: String,
        picked: Vec<String>,
    },
    Nickname {
        user: UserId,
        draft: String,
    },
    Unfriend {
        user: UserId,
    },
    Report {
        conv: ConvId,
        reason: ReportReason,
        text: String,
    },
    Pin(PinDialog),
}

/// Making or changing the hidden-chat PIN: four digits, typed twice.
struct PinDialog {
    /// A conversation to hide once the PIN is saved.
    then_hide: Option<ConvId>,
    first: String,
    second: String,
    error: Option<&'static str>,
}

/// A conversation waiting for a PIN that is being saved.
struct PendingHide {
    conv: ConvId,
    hash: String,
    since: Instant,
}

/// The row-menu dialogs of the chat list.
#[derive(Default)]
pub struct RowDialogs {
    open: Option<Open>,
    pending: Option<PendingHide>,
}

impl RowDialogs {
    /// Opens the dialog of `extra` for `conv`.
    pub fn open(&mut self, extra: Extra, conv: &ConvId, state: &State) {
        self.open = match extra {
            Extra::AddToGroup => peer_of(state, conv).map(|peer| Open::AddToGroup {
                peer,
                search: String::new(),
                picked: Vec::new(),
            }),
            Extra::Nickname => peer_of(state, conv).map(|user| Open::Nickname {
                draft: state.nickname(&user).map(str::to_owned).unwrap_or_default(),
                user,
            }),
            Extra::Unfriend => peer_of(state, conv).map(|user| Open::Unfriend { user }),
            Extra::Report => state.conversation(conv).map(|_| Open::Report {
                conv: conv.clone(),
                reason: ReportReason::Annoying,
                text: String::new(),
            }),
        };
    }

    /// Opens the PIN dialog: the first PIN (and then hide `then_hide`), or a changed one.
    pub fn open_pin(&mut self, then_hide: Option<ConvId>) {
        self.open = Some(Open::Pin(PinDialog {
            then_hide,
            first: String::new(),
            second: String::new(),
            error: None,
        }));
    }

    #[cfg(test)]
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Shows the open dialog and carries out what it asks. Call every frame.
    pub fn show(&mut self, ctx: &Context, core: &mut ModelCore) {
        self.finish_pending(core);
        let Some(open) = self.open.as_mut() else {
            return;
        };
        let mut done = false;
        match open {
            Open::AddToGroup {
                peer,
                search,
                picked,
            } => {
                let (add, closed) = modal::show(
                    ctx,
                    "row-add-to-group",
                    t("row.add_to_group"),
                    420.0,
                    true,
                    |ui| add_to_group_body(ui, core.state(), peer, search, picked),
                );
                if add {
                    let peer = peer.clone();
                    for key in picked.iter() {
                        let group = ConvId::new(key.as_str());
                        let command = core
                            .state_mut()
                            .add_members(&group, std::slice::from_ref(&peer));
                        core.dispatch_all(command);
                    }
                }
                done = add || closed;
            }
            Open::Nickname { user, draft } => {
                let (answer, closed) =
                    modal::show(ctx, "row-nickname", t("row.nickname"), 380.0, true, |ui| {
                        nickname_body(ui, core.state(), user, draft)
                    });
                if let Some(nickname) = &answer {
                    let command = core.state_mut().set_nickname(user, nickname);
                    core.dispatch_all(command);
                }
                done = answer.is_some() || closed;
            }
            Open::Unfriend { user } => {
                let (yes, closed) =
                    modal::show(ctx, "row-unfriend", t("row.unfriend"), 380.0, true, |ui| {
                        unfriend_body(ui, core.state(), user)
                    });
                if yes {
                    let command = core.state_mut().unfriend(user);
                    core.dispatch_all(command);
                }
                done = yes || closed;
            }
            Open::Report { conv, reason, text } => {
                let (send, closed) =
                    modal::show(ctx, "row-report", t("row.report"), 420.0, true, |ui| {
                        report_body(ui, core.state(), reason, text)
                    });
                if send {
                    let command = core.state_mut().report_conversation(conv, *reason, text);
                    core.dispatch_all(command);
                }
                if closed {
                    core.state_mut().clear_report();
                    done = true;
                }
            }
            Open::Pin(dialog) => {
                let (pin, closed) = modal::show(
                    ctx,
                    "row-hidden-pin",
                    t("hidden.pin_title"),
                    380.0,
                    true,
                    |ui| pin_body(ui, dialog),
                );
                if let Some(pin) = pin {
                    let command = core.state_mut().set_hidden_pin(&pin);
                    if command.is_some() {
                        if let Some(conv) = dialog.then_hide.clone() {
                            self.pending = Some(PendingHide {
                                conv,
                                hash: pin_hash(&pin),
                                since: Instant::now(),
                            });
                        }
                        core.dispatch_all(command);
                        done = true;
                    }
                }
                done |= closed;
            }
        }
        if done {
            self.open = None;
        }
    }

    /// Hides the conversation that waited for its PIN once the server has it (or gives up).
    fn finish_pending(&mut self, core: &mut ModelCore) {
        let Some(p) = &self.pending else {
            return;
        };
        let saved = matches!(core.state().hidden_pin(), HiddenPin::Set(h) if *h == p.hash);
        if saved || p.since.elapsed() > PIN_WAIT {
            if saved {
                let command = core.state_mut().hide_conversation(&p.conv, true);
                core.dispatch_all(command);
            }
            self.pending = None;
        }
    }
}

fn add_to_group_body(
    ui: &mut Ui,
    state: &State,
    peer: &UserId,
    search: &mut String,
    picked: &mut Vec<String>,
) -> bool {
    let p = theme::palette(ui);
    let mut add = false;
    ui.add_space(12.0);
    picker::search_field(ui, search, t("row.groups_search"));
    ui.add_space(6.0);
    ui.separator();
    let mut groups: Vec<_> = state
        .conversations()
        .filter(|c| c.is_group() && !state.is_hidden(&c.id))
        .filter(|c| search.trim().is_empty() || matches_search(&c.name, search))
        .collect();
    groups.sort_by_key(|c| std::cmp::Reverse(c.last_activity));
    let rows: Vec<PickRow> = groups
        .iter()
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
        .collect();
    picker::list(ui, state, &rows, picked, "row-add-to-group-list", 320.0);
    ui.separator();
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), 44.0),
        Layout::right_to_left(Align::Center),
        |ui| {
            ui.add_space(16.0);
            let button = egui::Button::new(RichText::new(t("common.add")).color(p.on_primary))
                .fill(p.primary);
            if ui.add_enabled(!picked.is_empty(), button).clicked() {
                add = true;
            }
            ui.label(
                RichText::new(tf("row.add_person", &[("name", state.display_name(peer))]))
                    .color(p.text_secondary),
            );
        },
    );
    add
}

/// Returns `Some(nickname)` (possibly empty, to remove) when the user decided.
fn nickname_body(ui: &mut Ui, state: &State, user: &UserId, draft: &mut String) -> Option<String> {
    let p = theme::palette(ui);
    let mut answer = None;
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        ui.add_space(16.0);
        ui.vertical(|ui| {
            crate::modal::max_width(ui, 340.0);
            let real = state.real_name(user).unwrap_or_default();
            ui.label(RichText::new(real).strong());
            ui.label(RichText::new(t("row.nickname_hint")).color(p.text_secondary));
            ui.add_space(6.0);
            let edit = ui.add(
                egui::TextEdit::singleline(draft)
                    .hint_text(t("row.nickname_field"))
                    .desired_width(320.0),
            );
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if state.nickname(user).is_some() && ui.button(t("row.nickname_remove")).clicked() {
                    answer = Some(String::new());
                }
                let save = egui::Button::new(RichText::new(t("common.save")).color(p.on_primary))
                    .fill(p.primary);
                if ui.add(save).clicked() || enter {
                    answer = Some(draft.trim().to_owned());
                }
            });
        });
    });
    ui.add_space(12.0);
    answer
}

fn unfriend_body(ui: &mut Ui, state: &State, user: &UserId) -> bool {
    let mut yes = false;
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        ui.add_space(16.0);
        ui.vertical(|ui| {
            crate::modal::max_width(ui, 340.0);
            ui.label(RichText::new(state.display_name(user)).strong());
            ui.label(t("row.unfriend_body"));
        });
    });
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        ui.add_space(16.0);
        let red = theme::palette(ui).error;
        yes = ui
            .button(RichText::new(t("row.unfriend")).color(red))
            .clicked();
    });
    ui.add_space(12.0);
    yes
}

pub(crate) fn report_body(
    ui: &mut Ui,
    state: &State,
    reason: &mut ReportReason,
    text: &mut String,
) -> bool {
    let p = theme::palette(ui);
    let status = state.report_status();
    let mut send = false;
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        ui.add_space(16.0);
        ui.vertical(|ui| {
            crate::modal::max_width(ui, 380.0);
            match status {
                Some(ReportState::Sent) => {
                    ui.label(t("report.sent"));
                    return;
                }
                Some(ReportState::Sending(_)) => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(t("report.sending"));
                    });
                    return;
                }
                _ => {}
            }
            ui.label(RichText::new(t("report.choose")).color(p.text_secondary));
            for r in ReportReason::ALL {
                ui.radio_value(reason, r, t(r.label_key()));
            }
            if *reason == ReportReason::Other {
                ui.add(
                    egui::TextEdit::multiline(text)
                        .hint_text(t("report.other_hint"))
                        .desired_width(360.0)
                        .desired_rows(3),
                );
            }
            if let Some(ReportState::Failed(why)) = status {
                ui.label(RichText::new(why).color(p.error));
            }
            ui.add_space(6.0);
            let ready = *reason != ReportReason::Other || !text.trim().is_empty();
            let button = egui::Button::new(RichText::new(t("row.report")).color(p.on_primary))
                .fill(p.primary);
            send = ui.add_enabled(ready, button).clicked();
        });
    });
    ui.add_space(12.0);
    send
}

/// Returns the PIN once it was typed twice, equally.
fn pin_body(ui: &mut Ui, d: &mut PinDialog) -> Option<String> {
    let p = theme::palette(ui);
    let mut answer = None;
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        ui.add_space(16.0);
        ui.vertical(|ui| {
            crate::modal::max_width(ui, 340.0);
            ui.label(RichText::new(t("hidden.pin_intro")).color(p.text_secondary));
            ui.add_space(6.0);
            let pin_field = |ui: &mut Ui, text: &mut String, hint: &'static str| {
                let field = ui.add(
                    egui::TextEdit::singleline(text)
                        .password(true)
                        .char_limit(4)
                        .hint_text(t(hint))
                        .desired_width(160.0),
                );
                crate::keyboard::set(&field, crate::keyboard::Kind::Number);
                field
            };
            pin_field(ui, &mut d.first, "hidden.pin_new");
            let again = pin_field(ui, &mut d.second, "hidden.pin_again");
            let enter = again.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if let Some(error) = d.error {
                ui.label(RichText::new(t(error)).color(p.error));
            }
            ui.add_space(6.0);
            let save = egui::Button::new(RichText::new(t("common.save")).color(p.on_primary))
                .fill(p.primary);
            if ui.add(save).clicked() || enter {
                if !is_valid_pin(&d.first) {
                    d.error = Some("hidden.pin_invalid");
                } else if d.first != d.second {
                    d.error = Some("hidden.pin_mismatch");
                } else {
                    answer = Some(d.first.clone());
                }
            }
        });
    });
    ui.add_space(12.0);
    answer
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ModelOptions, SharedModel};
    use zalor_model::{
        Account, ClientEvent, Command, Conversation, ConversationKind, ListCommand, ListEvent,
        Timestamp,
    };

    /// A model with a friend `a`, a group `g` and the account; the commands are collected.
    fn model() -> (SharedModel, std::sync::mpsc::Receiver<Command>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let options = ModelOptions {
            auto_start_login: false,
            ..ModelOptions::default()
        };
        let model = SharedModel::new(Box::new(tx), &options);
        {
            let mut core = model.lock();
            let s = core.state_mut();
            s.apply(ClientEvent::LoggedIn(Account {
                user_id: UserId::new("me"),
                display_name: "Me".into(),
                phone: None,
                avatar_url: None,
            }));
            let mut a = Conversation::new(
                ConvId::new("u:a"),
                ConversationKind::Direct {
                    peer: UserId::new("a"),
                },
                "An",
            );
            a.last_activity = Timestamp(5);
            let mut g = Conversation::new(
                ConvId::new("g:g"),
                ConversationKind::Group { member_count: 3 },
                "Nhóm",
            );
            g.last_activity = Timestamp(6);
            s.apply(ClientEvent::ConversationsLoaded(vec![a, g]));
        }
        (model, rx)
    }

    fn frame(ctx: &Context, dialogs: &mut RowDialogs, core: &mut ModelCore) {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            dialogs.show(ui.ctx(), core);
        });
        out.textures_delta.clear();
    }

    #[test]
    fn every_dialog_draws_headless_in_both_themes() {
        let (model, _rx) = model();
        let ctx = Context::default();
        crate::fonts::install(&ctx);
        theme::apply(&ctx);
        let mut dialogs = RowDialogs::default();
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            ctx.set_theme(theme);
            for extra in [
                Extra::AddToGroup,
                Extra::Nickname,
                Extra::Unfriend,
                Extra::Report,
            ] {
                let mut core = model.lock();
                dialogs.open(extra, &ConvId::new("u:a"), core.state());
                assert!(dialogs.is_open());
                frame(&ctx, &mut dialogs, &mut core);
            }
            let mut core = model.lock();
            dialogs.open_pin(Some(ConvId::new("u:a")));
            frame(&ctx, &mut dialogs, &mut core);
        }
    }

    #[test]
    fn a_group_conversation_has_no_person_dialogs() {
        let (model, _rx) = model();
        let core = model.lock();
        let mut dialogs = RowDialogs::default();
        for extra in [Extra::AddToGroup, Extra::Nickname, Extra::Unfriend] {
            dialogs.open(extra, &ConvId::new("g:g"), core.state());
            assert!(!dialogs.is_open());
        }
        dialogs.open(Extra::Report, &ConvId::new("g:g"), core.state());
        assert!(dialogs.is_open());
    }

    #[test]
    fn a_conversation_is_hidden_after_its_pin_is_saved() {
        let (model, rx) = model();
        let mut core = model.lock();
        let mut dialogs = RowDialogs::default();
        let command = core.state_mut().set_hidden_pin("1234");
        assert!(matches!(
            command,
            Some(Command::List(ListCommand::SetHiddenPin { .. }))
        ));
        dialogs.pending = Some(PendingHide {
            conv: ConvId::new("u:a"),
            hash: pin_hash("1234"),
            since: Instant::now(),
        });
        dialogs.finish_pending(&mut core);
        assert!(dialogs.pending.is_some(), "waits for the server");
        assert!(rx.try_recv().is_err());
        core.state_mut()
            .apply(ClientEvent::List(ListEvent::HiddenPin(Some(pin_hash(
                "1234",
            )))));
        dialogs.finish_pending(&mut core);
        assert!(dialogs.pending.is_none());
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::List(ListCommand::Hide { hide: true, .. }))
        ));
    }
}
