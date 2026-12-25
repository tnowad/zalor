//! Inviting people (`docs/re/group-admin.md` §8): sharing a group's join link into chats,
//! adding one person to several groups, "Copy group", the phone-number lookup of the member
//! pickers and the report of an invitation that did not fully work.
//!
//! Like [`crate::group_admin`], other parts of the UI ask with [`request`] on the egui context;
//! the app calls [`GroupInviteUi::show`] once per frame.

use crate::components::scroll::finger_scroll;
use egui::{Context, Id, RichText, ScrollArea, Ui};
use zalor_model::group_admin::{Action, GroupLink};
use zalor_model::group_invite::{InviteProblem, InviteReport, ReportLine, parse_phones};
use zalor_model::text::matches_search;
use zalor_model::{AdminCommand, ConvId, ConversationKind, State, UserId};

use crate::components::button::Button;
use crate::components::dialog::Footer;
use crate::components::loading;
use crate::components::text_field::TextField;
use crate::group_admin::pad;
use crate::i18n::{t, tf};
use crate::model::ModelCore;
use crate::picker::{self, PickAvatar, PickRow};
use crate::tokens::{space, text};
use crate::{modal, theme, time_fmt};

/// A dialog somebody asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// Pick groups to add this person to.
    AddToGroups(UserId),
    /// Send the group's join link to chats; `to` are picked already.
    ShareLink { conv: ConvId, to: Vec<UserId> },
    /// A new group with this group's members.
    CopyGroup(ConvId),
    /// A new group with this person picked already.
    CreateWith(UserId),
}

fn bus() -> Id {
    Id::unique("zalor-group-invite")
}

pub fn request(ctx: &Context, request: Request) {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Vec<Request>>(bus())
            .push(request);
    });
}

fn take_requests(ctx: &Context) -> Vec<Request> {
    ctx.data_mut(|d| d.remove_temp::<Vec<Request>>(bus()))
        .unwrap_or_default()
}

/// The groups `user` can be added to: those the account has a chat for and the person is not
/// known to be in, newest first.
pub fn groups_for(state: &State, user: &UserId, search: &str) -> Vec<PickRow> {
    let known: &[ConvId] = state
        .contacts()
        .details(user)
        .map_or(&[], |d| d.mutual_groups.as_slice());
    let mut groups: Vec<_> = state
        .conversations()
        .filter(|c| matches!(c.kind, ConversationKind::Group { .. }))
        .filter(|c| !known.contains(&c.id) && !state.is_hidden(&c.id))
        .filter(|c| {
            state
                .composer()
                .members(&c.id)
                .is_none_or(|m| !m.members.contains(user))
        })
        .filter(|c| search.trim().is_empty() || matches_search(&c.name, search))
        .collect();
    groups.sort_by_key(|c| std::cmp::Reverse(c.last_activity));
    groups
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

/// The link of `conv`'s group, when it is on.
fn live_link<'a>(state: &'a State, conv: &ConvId) -> Option<&'a str> {
    state
        .group_admin()
        .info(conv)?
        .link
        .as_ref()
        .filter(|l: &&GroupLink| l.enabled)?
        .url
        .as_deref()
}

enum Dialog {
    Groups {
        user: UserId,
        search: String,
        picked: Vec<String>,
    },
    Share {
        conv: ConvId,
        search: String,
        picked: Vec<String>,
        note: String,
    },
}

/// What a frame of a dialog decided.
enum Outcome {
    Keep,
    Close,
    Confirm,
    EnableLink,
}

#[derive(Default)]
pub struct GroupInviteUi {
    dialog: Option<Dialog>,
    /// A "Copy group" waiting for the app to open the new-group dialog.
    copy: Option<ConvId>,
    /// A "Create group with" waiting the same way.
    create_with: Option<UserId>,
}

impl GroupInviteUi {
    /// The group to copy, once.
    pub fn take_copy(&mut self) -> Option<ConvId> {
        self.copy.take()
    }

    /// The person to create a group with, once.
    pub fn take_create_with(&mut self) -> Option<UserId> {
        self.create_with.take()
    }

    fn open(&mut self, core: &mut ModelCore, request: Request) {
        match request {
            Request::CreateWith(user) => self.create_with = Some(user),
            Request::AddToGroups(user) => {
                self.dialog = Some(Dialog::Groups {
                    user,
                    search: String::new(),
                    picked: Vec::new(),
                });
            }
            Request::ShareLink { conv, to } => {
                let load = core
                    .state_mut()
                    .admin_command(AdminCommand::Load { conv: conv.clone() });
                core.dispatch_all(load);
                let picked = to
                    .iter()
                    .filter_map(|u| core.state_mut().ensure_direct(u))
                    .map(|c| c.as_str().to_owned())
                    .collect();
                self.dialog = Some(Dialog::Share {
                    conv,
                    search: String::new(),
                    picked,
                    note: String::new(),
                });
            }
            Request::CopyGroup(conv) => {
                let load = core.state_mut().request_group_members(&conv);
                core.dispatch_all(load);
                self.copy = Some(conv);
            }
        }
    }

    pub fn show(&mut self, ctx: &Context, core: &mut ModelCore) {
        for r in take_requests(ctx) {
            self.open(core, r);
        }
        if self.dialog.is_none() {
            self.report(ctx, core);
            return;
        }
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        let state = core.state();
        let outcome = match dialog {
            Dialog::Groups {
                user,
                search,
                picked,
            } => groups_dialog(ctx, state, user, search, picked),
            Dialog::Share {
                conv,
                search,
                picked,
                note,
            } => share_dialog(ctx, state, conv, search, picked, note),
        };
        match outcome {
            Outcome::Keep => {}
            Outcome::Close => self.dialog = None,
            Outcome::EnableLink => {
                if let Some(Dialog::Share { conv, .. }) = &self.dialog {
                    let conv = conv.clone();
                    let on = core
                        .state_mut()
                        .admin_command(AdminCommand::EnableLink { conv });
                    core.dispatch_all(on);
                }
            }
            Outcome::Confirm => match self.dialog.take() {
                Some(Dialog::Groups { user, picked, .. }) => {
                    let groups: Vec<ConvId> = picked.into_iter().map(ConvId::new).collect();
                    let add = core.state_mut().add_to_groups(&user, &groups);
                    core.dispatch_all(add);
                }
                Some(Dialog::Share {
                    conv, picked, note, ..
                }) => send_link(core, &conv, &picked, note.trim()),
                None => {}
            },
        }
    }

    fn report(&mut self, ctx: &Context, core: &mut ModelCore) {
        let Some(report) = core.state().invites().report.clone() else {
            return;
        };
        let state = core.state();
        let helped: Vec<UserId> = report
            .lines
            .iter()
            .filter_map(|l| match l {
                ReportLine::Person(u, why) if why.link_helps() => Some(u.clone()),
                _ => None,
            })
            .collect();
        let link = !helped.is_empty() && report.conv.is_some();
        let (share, closed) = modal::show_form(
            ctx,
            "zalor-invite-report",
            t("ginvite.report_title"),
            420.0,
            true,
            &mut (),
            |ui, ()| report_body(ui, state, &report),
            |ui, ()| report_buttons(ui, link),
        );
        if share.0 || share.1 || closed {
            core.state_mut().dismiss_invite_report();
        }
        if share.0
            && let Some(conv) = report.conv
        {
            self.open(core, Request::ShareLink { conv, to: helped });
        }
    }
}

/// Sends the link (and then the note) to each picked chat.
fn send_link(core: &mut ModelCore, conv: &ConvId, picked: &[String], note: &str) {
    let Some(link) = live_link(core.state(), conv).map(str::to_owned) else {
        return;
    };
    for key in picked {
        let to = ConvId::new(key.clone());
        for text in [link.as_str(), note] {
            let now = time_fmt::now();
            let send = core.state_mut().send_text(&to, text, now);
            core.dispatch_all(send);
        }
    }
}

fn name_of(state: &State, user: &UserId) -> String {
    state
        .profile(user)
        .map(|p| p.display_name.clone())
        .or_else(|| {
            let conv = state.direct_conversation(user)?;
            Some(state.conversation(conv)?.name.clone())
        })
        .unwrap_or_else(|| user.to_string())
}

/// The reason in words.
pub fn reason(problem: InviteProblem) -> String {
    let key = match problem {
        InviteProblem::AlreadyMember => "ginvite.why_member",
        InviteProblem::NotAllowed => "ginvite.why_not_allowed",
        InviteProblem::BlockedByAdmin => "ginvite.why_blocked",
        InviteProblem::Ignored => "ginvite.why_ignored",
        InviteProblem::TooManyGroups => "ginvite.why_too_many",
        InviteProblem::GroupFull => "ginvite.why_full",
        InviteProblem::ApprovalSent => "ginvite.why_approval",
        InviteProblem::AlreadyRequested => "ginvite.why_requested",
        InviteProblem::LinkSent => "ginvite.why_link_sent",
        InviteProblem::AlreadyInvited => "ginvite.why_invited",
        InviteProblem::InvitationOnly => "ginvite.why_invite_only",
        InviteProblem::Restricted => "ginvite.why_restricted",
        InviteProblem::Stranger => "ginvite.why_stranger",
        InviteProblem::NotInPhonebook => "ginvite.why_phonebook",
        InviteProblem::LinkOff => "ginvite.why_link_off",
        InviteProblem::Other(code) => {
            return tf("ginvite.why_other", &[("code", &code.to_string())]);
        }
    };
    t(key).to_owned()
}

fn report_body(ui: &mut Ui, state: &State, report: &InviteReport) {
    let p = theme::palette(ui);
    ui.add_space(space::L);
    if report.added > 0 {
        pad(ui, |ui| {
            ui.label(tf("ginvite.added_n", &[("n", &report.added.to_string())]));
        });
        ui.add_space(space::S);
    }
    let scrolled = ScrollArea::vertical()
        .id_salt("zalor-invite-report-list")
        .max_height(280.0)
        .show(ui, |ui| {
            for line in &report.lines {
                let (name, why) = match line {
                    ReportLine::Person(u, why) => (name_of(state, u), *why),
                    ReportLine::Group(c, why) => (
                        state
                            .conversation(c)
                            .map_or_else(|| c.to_string(), |c| c.name.clone()),
                        *why,
                    ),
                };
                pad(ui, |ui| {
                    ui.label(RichText::new(name).color(p.text));
                    ui.label(RichText::new(reason(why)).color(p.text_secondary));
                    ui.add_space(space::S);
                });
            }
        });
    finger_scroll(ui, &scrolled);
}

/// Returns `(send the link, close)`.
fn report_buttons(ui: &mut Ui, link: bool) -> (bool, bool) {
    let mut send = false;
    let mut close = false;
    pad(ui, |ui| {
        ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
            ui.horizontal_wrapped(|ui| {
                close = Button::secondary(t("common.close")).show(ui).clicked();
                if link {
                    send = Button::primary(t("ginvite.send_link")).show(ui).clicked();
                }
            });
        });
    });
    (send, close)
}

/// The divider, the count of the picked and the button that acts on them. Returns whether it
/// was pressed.
fn footer(ui: &mut Ui, label: &str, count: usize, enabled: bool) -> bool {
    ui.separator();
    let note = tf("newgroup.selected", &[("n", &count.to_string())]);
    Footer::new(label)
        .without_cancel()
        .note(&note)
        .enabled(enabled)
        .show(ui)
        .is_some()
}

fn groups_dialog(
    ctx: &Context,
    state: &State,
    user: &UserId,
    search: &mut String,
    picked: &mut Vec<String>,
) -> Outcome {
    let (ok, closed) = modal::show_form(
        ctx,
        "zalor-add-to-groups",
        t("ginvite.add_to_group"),
        420.0,
        true,
        &mut (search, picked),
        |ui, (search, picked)| {
            ui.add_space(space::L);
            picker::search_field(ui, search, t("ginvite.search_groups"));
            ui.add_space(space::S);
            ui.separator();
            let rows = groups_for(state, user, search);
            let height = picker::list_height(ui, 72.0, 320.0);
            picker::list(ui, state, &rows, picked, "zalor-add-to-groups-list", height);
        },
        |ui, (_, picked)| footer(ui, t("ginvite.invite"), picked.len(), !picked.is_empty()),
    );
    match (ok, closed) {
        (true, _) => Outcome::Confirm,
        (false, true) => Outcome::Close,
        (false, false) => Outcome::Keep,
    }
}

fn share_dialog(
    ctx: &Context,
    state: &State,
    conv: &ConvId,
    search: &mut String,
    picked: &mut Vec<String>,
    note: &mut String,
) -> Outcome {
    let loaded = state.group_admin().info(conv).is_some_and(|i| i.loaded);
    let link = live_link(state, conv).map(str::to_owned);
    let may = state.may(conv, Action::Manage);
    let mut enable = false;
    let (send, closed) = modal::show_form(
        ctx,
        "zalor-share-group-link",
        t("ginvite.share_title"),
        420.0,
        true,
        &mut (search, picked, note),
        |ui, (search, picked, note)| {
            let p = theme::palette(ui);
            ui.add_space(space::L);
            pad(ui, |ui| match &link {
                Some(url) => {
                    let url = RichText::new(url).color(p.text_secondary);
                    ui.add(egui::Label::new(url).wrap());
                }
                None if !loaded => loading::show(ui, Some(t("common.loading"))),
                None => {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(t("gadmin.link_off"))
                                .font(theme::regular(text::BODY))
                                .color(p.text_secondary),
                        );
                        if may
                            && Button::secondary(t("gadmin.turn_on_link"))
                                .show(ui)
                                .clicked()
                        {
                            enable = true;
                        }
                    });
                }
            });
            ui.add_space(space::S);
            picker::search_field(ui, search, t("ginvite.search_chats"));
            ui.add_space(space::S);
            ui.separator();
            let mut rows = crate::forward_dialog::candidates(state, search);
            rows.retain(|r| r.key != conv.as_str());
            let height = picker::list_height(ui, 120.0, 280.0);
            picker::list(ui, state, &rows, picked, "zalor-share-link-list", height);
            ui.add_space(space::S);
            pad(ui, |ui| {
                TextField::new("zalor-share-note", note)
                    .hint(t("ginvite.note_hint"))
                    .show(ui);
            });
        },
        |ui, (_, picked, _)| {
            let ready = link.is_some() && !picked.is_empty();
            footer(ui, t("ginvite.send"), picked.len(), ready)
        },
    );
    if closed {
        Outcome::Close
    } else if send {
        Outcome::Confirm
    } else if enable {
        Outcome::EnableLink
    } else {
        Outcome::Keep
    }
}

/// The phone-number part of a member picker: offers to find the numbers typed in the search
/// field and hands back who was found.
#[derive(Default)]
pub struct PhoneFind {
    /// The numbers being looked up.
    asked: Option<Vec<String>>,
    /// To be taken by the app and sent.
    send: Option<Vec<String>>,
    note: Option<String>,
}

impl PhoneFind {
    /// Draws the button (when `search` is one number or a list of numbers) and the note about
    /// numbers nobody was found for.
    pub fn ui(&mut self, ui: &mut Ui, search: &str) {
        let phones = parse_phones(search);
        if !phones.is_empty() {
            ui.add_space(space::S);
            pad(ui, |ui| {
                ui.horizontal(|ui| {
                    let label = tf("ginvite.find_phones", &[("n", &phones.len().to_string())]);
                    let idle = self.asked.is_none();
                    if Button::secondary(&label).enabled(idle).show(ui).clicked() {
                        self.note = None;
                        self.send = Some(phones.clone());
                        self.asked = Some(phones);
                    }
                    if !idle {
                        ui.spinner();
                    }
                });
            });
        }
        if let Some(note) = &self.note {
            pad(ui, |ui| {
                crate::components::note::muted(ui, note);
            });
        }
    }

    pub fn take(&mut self) -> Option<Vec<String>> {
        self.send.take()
    }

    /// The people found, once the answer to the last lookup is there.
    pub fn answer(&mut self, state: &State) -> Option<Vec<(UserId, String)>> {
        let asked = self.asked.as_ref()?;
        let lookup = state.invites().lookup.as_ref()?;
        if &lookup.asked != asked {
            return None;
        }
        self.asked = None;
        self.note = (!lookup.missing.is_empty()).then(|| {
            tf(
                "ginvite.not_found",
                &[("phones", &lookup.missing.join(", "))],
            )
        });
        Some(
            lookup
                .found
                .iter()
                .map(|u| (u.clone(), name_of(state, u)))
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;
    use crate::model::{ModelOptions, SharedModel};
    use zalor_model::group_admin::GroupSettings;
    use zalor_model::group_invite::{InviteEvent, Refusal};
    use zalor_model::{
        Account, AdminEvent, ClientEvent, Command, Conversation, GroupMembers, Profile,
    };

    fn u(id: &str) -> UserId {
        UserId::new(id)
    }

    fn rig() -> (SharedModel, mpsc::Receiver<Command>, Context) {
        let (tx, rx) = mpsc::channel();
        let model = SharedModel::new(Box::new(tx), &ModelOptions::default());
        {
            let mut core = model.lock();
            core.apply(ClientEvent::LoggedIn(Account {
                user_id: u("me"),
                display_name: "Tôi".into(),
                phone: None,
                avatar_url: None,
            }));
            core.apply(ClientEvent::ConversationsLoaded(vec![
                Conversation::new(
                    ConvId::new("g:1"),
                    ConversationKind::Group { member_count: 2 },
                    "Nhóm",
                ),
                Conversation::new(
                    ConvId::new("g:2"),
                    ConversationKind::Group { member_count: 2 },
                    "Lớp",
                ),
            ]));
            core.apply(ClientEvent::GroupMembersLoaded {
                conv: ConvId::new("g:1"),
                members: GroupMembers {
                    members: vec![u("me"), u("7")],
                    admins: vec![],
                    owner: Some(u("me")),
                },
                profiles: vec![Profile {
                    user_id: u("7"),
                    display_name: "Lan".into(),
                    avatar_url: None,
                }],
            });
        }
        rx.try_iter().for_each(drop);
        let ctx = Context::default();
        crate::fonts::install(&ctx);
        (model, rx, ctx)
    }

    fn frame(ctx: &Context, ui: &mut GroupInviteUi, model: &SharedModel) {
        let mut out = ctx.run_ui(egui::RawInput::default(), |_| {
            ui.show(ctx, &mut model.lock());
        });
        // Only the logic is checked, not the drawing.
        out.textures_delta.set.clear();
        let _ = out;
    }

    #[test]
    fn a_group_the_person_is_in_is_not_offered() {
        let (model, _rx, _ctx) = rig();
        let core = model.lock();
        let offered: Vec<String> = groups_for(core.state(), &u("7"), "")
            .into_iter()
            .map(|r| r.name)
            .collect();
        assert_eq!(offered, ["Lớp"]);
    }

    #[test]
    fn the_link_goes_to_every_picked_chat() {
        let (model, rx, ctx) = rig();
        let conv = ConvId::new("g:1");
        let mut ui = GroupInviteUi::default();
        request(
            &ctx,
            Request::ShareLink {
                conv: conv.clone(),
                to: vec![u("9")],
            },
        );
        frame(&ctx, &mut ui, &model);
        model
            .lock()
            .apply(ClientEvent::GroupAdmin(AdminEvent::Loaded {
                conv: conv.clone(),
                description: String::new(),
                settings: GroupSettings::default(),
                link: Some(GroupLink {
                    enabled: true,
                    url: Some("https://zalo.me/g/abc".into()),
                    expires: None,
                }),
                pending: vec![],
                blocked: vec![],
                profiles: vec![],
            }));
        rx.try_iter().for_each(drop);
        let Some(Dialog::Share { picked, .. }) = &ui.dialog else {
            panic!("no share dialog");
        };
        assert_eq!(picked, &["u:9".to_owned()]);
        send_link(&mut model.lock(), &conv, &picked.clone(), "Vào nhé");
        let texts: Vec<String> = rx
            .try_iter()
            .filter_map(|c| match c {
                Command::SendText { text, .. } => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(texts, ["https://zalo.me/g/abc", "Vào nhé"]);
    }

    #[test]
    fn a_refusal_is_reported_and_copy_group_asks_for_the_roster() {
        let (model, _rx, ctx) = rig();
        let mut ui = GroupInviteUi::default();
        model
            .lock()
            .apply(ClientEvent::Invite(InviteEvent::Refused {
                conv: ConvId::new("g:1"),
                refused: vec![Refusal {
                    problem: InviteProblem::Stranger,
                    users: vec![u("7")],
                }],
            }));
        frame(&ctx, &mut ui, &model);
        assert!(model.lock().state().invites().report.is_some());
        model.lock().state_mut().dismiss_invite_report();
        request(&ctx, Request::CopyGroup(ConvId::new("g:1")));
        frame(&ctx, &mut ui, &model);
        assert_eq!(ui.take_copy(), Some(ConvId::new("g:1")));
    }

    #[test]
    fn phone_lookup_answers_once() {
        let (model, _rx, _ctx) = rig();
        let mut find = PhoneFind {
            asked: Some(vec!["0912345678".into()]),
            ..PhoneFind::default()
        };
        model
            .lock()
            .apply(ClientEvent::Invite(InviteEvent::PhonesFound {
                asked: vec!["0912345678".into()],
                found: vec![Profile {
                    user_id: u("8"),
                    display_name: "Tám".into(),
                    avatar_url: None,
                }],
                missing: vec![],
            }));
        let core = model.lock();
        assert_eq!(
            find.answer(core.state()),
            Some(vec![(u("8"), "Tám".into())])
        );
        assert_eq!(find.answer(core.state()), None);
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;
    use zalor_model::group_invite::{InviteEvent, Refusal};

    #[test]
    fn the_invitation_report_fits() {
        let (model, _commands) = crate::test_support::chats();
        let mut core = model.lock();
        core.apply(zalor_model::ClientEvent::Invite(InviteEvent::Refused {
            conv: zalor_model::ConvId::new("g:1"),
            refused: vec![Refusal {
                problem: InviteProblem::Stranger,
                users: vec![zalor_model::UserId::new("2")],
            }],
        }));
        let mut invite = GroupInviteUi::default();
        fits_a_finger("zalor-invite-report", |ui| {
            invite.report(ui.ctx(), &mut core);
        });
    }
}
