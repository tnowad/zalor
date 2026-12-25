//! The dialogs behind the chat list's row menu extras (`docs/re/chat-list-actions.md` §10 to
//! §13): "Add to group", "Set nickname", "Unfriend", "Report", and the hidden-chat PIN
//! (create or change).
//!
//! Each dialog turns into one model intent ([`State::add_members`], [`State::set_nickname`],
//! [`State::unfriend`], [`State::report_conversation`], [`State::set_hidden_pin`]) and the
//! model's command goes to the client through [`ModelCore::dispatch`].

use crate::components::text_area::TextArea;
use crate::time_fmt::{Duration, Instant};

use egui::{Context, RichText, Ui};
use zalor_model::text::matches_search;
use zalor_model::{
    ConvId, ConversationKind, HiddenPin, ReportReason, ReportState, State, UserId, is_valid_pin,
    pin_hash,
};

use crate::components::button::Button;
use crate::components::dialog::Footer;
use crate::components::text_field::TextField;
use crate::components::{dialog, loading, radio};
use crate::i18n::{t, tf};
use crate::keyboard::Kind;
use crate::model::ModelCore;
use crate::picker::{self, PickAvatar, PickRow};
use crate::tokens::space;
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

    /// Asks whether to unfriend `user`, also when there is no chat with them.
    pub fn unfriend(&mut self, user: UserId) {
        self.open = Some(Open::Unfriend { user });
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
                let state = core.state();
                let (add, closed) = modal::show_form(
                    ctx,
                    "row-add-to-group",
                    t("row.add_to_group"),
                    420.0,
                    true,
                    &mut (search, &mut *picked),
                    |ui, (search, picked)| add_to_group_body(ui, state, search, picked),
                    |ui, (_, picked)| add_to_group_footer(ui, state, peer, !picked.is_empty()),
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
                    report_dialog(ctx, "row-report", core.state(), reason, text, |_| {});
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

pub(crate) fn add_to_group_body(
    ui: &mut Ui,
    state: &State,
    search: &mut String,
    picked: &mut Vec<String>,
) {
    ui.add_space(space::L);
    picker::search_field(ui, search, t("row.groups_search"));
    ui.add_space(space::S);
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
}

fn add_to_group_footer(ui: &mut Ui, state: &State, peer: &UserId, ready: bool) -> bool {
    ui.separator();
    let who = tf("row.add_person", &[("name", state.display_name(peer))]);
    Footer::new(t("common.add"))
        .without_cancel()
        .note(&who)
        .enabled(ready)
        .show(ui)
        .is_some()
}

/// Returns `Some(nickname)` (possibly empty, to remove) when the user decided.
fn nickname_body(ui: &mut Ui, state: &State, user: &UserId, draft: &mut String) -> Option<String> {
    let p = theme::palette(ui);
    let mut answer = None;
    dialog::body(ui, |ui| {
        let real = state.real_name(user).unwrap_or_default();
        ui.label(RichText::new(real).strong());
        ui.label(RichText::new(t("row.nickname_hint")).color(p.text_secondary));
        ui.add_space(space::S);
        TextField::new("row-nickname-field", draft)
            .hint(t("row.nickname_field"))
            .autofocus()
            .submits()
            .show(ui);
        ui.add_space(space::M);
        let remove = [t("row.nickname_remove")];
        let (choice, more) = Footer::new(t("common.save"))
            .without_cancel()
            .more(if state.nickname(user).is_some() {
                &remove
            } else {
                &[]
            })
            .flush()
            .show_more(ui);
        if choice.is_some() {
            answer = Some(draft.trim().to_owned());
        } else if more.is_some() {
            answer = Some(String::new());
        }
    });
    answer
}

fn unfriend_body(ui: &mut Ui, state: &State, user: &UserId) -> bool {
    dialog::body(ui, |ui| {
        ui.label(RichText::new(state.display_name(user)).strong());
        ui.label(t("row.unfriend_body"));
        ui.add_space(space::L);
        Button::danger(t("row.unfriend")).show(ui).clicked()
    })
}

/// The report dialog, with `lead` above the reasons: the form scrolls, its button stays.
/// Returns whether to send, and whether the dialog was closed.
pub(crate) fn report_dialog(
    ctx: &Context,
    id: &str,
    state: &State,
    reason: &mut ReportReason,
    text: &mut String,
    lead: impl FnOnce(&mut Ui),
) -> (bool, bool) {
    modal::show_form(
        ctx,
        id,
        t("row.report"),
        420.0,
        true,
        &mut (reason, text),
        |ui, (reason, text)| {
            lead(ui);
            report_body(ui, state, reason, text);
        },
        |ui, (reason, text)| report_footer(ui, state, **reason, text),
    )
}

fn report_body(ui: &mut Ui, state: &State, reason: &mut ReportReason, text: &mut String) {
    let p = theme::palette(ui);
    let status = state.report_status();
    dialog::body(ui, |ui| {
        match status {
            Some(ReportState::Sent) => {
                ui.label(t("report.sent"));
                return;
            }
            Some(ReportState::Sending(_)) => {
                loading::show(ui, Some(t("report.sending")));
                return;
            }
            _ => {}
        }
        ui.label(RichText::new(t("report.choose")).color(p.text_secondary));
        let reasons = ReportReason::ALL.map(|r| (r, t(r.label_key())));
        radio::show(ui, "report-reason", &reasons, reason);
        if *reason == ReportReason::Other {
            let hint = t("report.other_hint");
            TextArea::new("report-other", hint, text)
                .hint(hint)
                .show(ui);
        }
        if let Some(ReportState::Failed(why)) = status {
            ui.label(RichText::new(why).color(p.error));
        }
    });
}

/// The send button, while there is something to send. Returns whether it was pressed.
fn report_footer(ui: &mut Ui, state: &State, reason: ReportReason, text: &str) -> bool {
    if matches!(
        state.report_status(),
        Some(ReportState::Sent | ReportState::Sending(_))
    ) {
        return false;
    }
    let ready = reason != ReportReason::Other || !text.trim().is_empty();
    Footer::new(t("row.report"))
        .without_cancel()
        .enabled(ready)
        .show(ui)
        .is_some()
}

/// Returns the PIN once it was typed twice, equally.
fn pin_body(ui: &mut Ui, d: &mut PinDialog) -> Option<String> {
    let p = theme::palette(ui);
    let mut answer = None;
    dialog::body(ui, |ui| {
        ui.label(RichText::new(t("hidden.pin_intro")).color(p.text_secondary));
        ui.add_space(space::S);
        fn pin_field<'a>(id: &'a str, text: &'a mut String, hint: &'static str) -> TextField<'a> {
            TextField::new(id, text)
                .password()
                .char_limit(4)
                .kind(Kind::Number)
                .hint(t(hint))
        }
        pin_field("row-pin-new", &mut d.first, "hidden.pin_new")
            .autofocus()
            .show(ui);
        ui.add_space(space::S);
        pin_field("row-pin-again", &mut d.second, "hidden.pin_again")
            .submits()
            .show(ui);
        if let Some(error) = d.error {
            ui.label(RichText::new(t(error)).color(p.error));
        }
        ui.add_space(space::S);
        let footer = Footer::new(t("common.save")).without_cancel().flush();
        if footer.show(ui).is_some() {
            if !is_valid_pin(&d.first) {
                d.error = Some("hidden.pin_invalid");
            } else if d.first != d.second {
                d.error = Some("hidden.pin_mismatch");
            } else {
                answer = Some(d.first.clone());
            }
        }
    });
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
