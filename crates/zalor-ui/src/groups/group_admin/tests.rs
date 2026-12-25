//! Headless tests: the dialogs draw what they should for each role, requests open them and load
//! what they need, group links open the join dialog, and the storage view sorts and filters.

use std::sync::mpsc;

use egui::epaint::Shape;
use zalor_model::group_admin::Manage::{MakeDeputy, Remove, RemoveDeputy, TransferOwner};
use zalor_model::group_admin::{GroupLink, GroupSettings, JoinRequest, Role};
use zalor_model::{
    Account, AdminCommand, AdminEvent, Attachment, AttachmentKind, ClientEvent, Command, ConvId,
    Conversation, ConversationKind, GroupMembers, IncomingMessage, MessageBody, MsgId, Profile,
    Reactions, Timestamp, UserId,
};

use super::confirm::Confirm;
use super::members::{MembersDialog, Tab, badge_of, member_rows, menu_actions};
use super::settings::{SettingsDialog, Toggle, toggle_value, with_toggle};
use super::storage::{self, Range, StorageView};
use super::*;
use crate::avatar::{Avatar, Badge};
use crate::model::{ModelOptions, SharedModel};
use crate::time_fmt;

fn conv() -> ConvId {
    ConvId::new("g:1")
}

fn u(id: &str) -> UserId {
    UserId::new(id)
}

fn name_of(id: &str) -> String {
    match id {
        "o" => "Oanh".into(),
        "d" => "Dũng".into(),
        "m1" => "Minh".into(),
        "m2" => "Mai".into(),
        "me" => "Tôi".into(),
        other => other.into(),
    }
}

/// A group with an owner (Oanh), a deputy (Dũng), members Minh and Mai, and the account.
fn rig(me: &str) -> (SharedModel, mpsc::Receiver<Command>) {
    let (tx, rx) = mpsc::channel();
    let model = SharedModel::new(Box::new(tx), &ModelOptions::default());
    {
        let mut core = model.lock();
        core.apply(ClientEvent::LoggedIn(Account {
            user_id: u(me),
            display_name: name_of(me),
            phone: None,
            avatar_url: None,
        }));
        core.apply(ClientEvent::ConversationsLoaded(vec![
            Conversation::new(conv(), ConversationKind::Group { member_count: 5 }, "Nhóm"),
            Conversation::new(
                ConvId::new("u:7"),
                ConversationKind::Direct { peer: u("7") },
                "Lan",
            ),
        ]));
        let ids = ["m1", "me", "d", "m2", "o"];
        core.apply(ClientEvent::GroupMembersLoaded {
            conv: conv(),
            members: GroupMembers {
                members: ids.iter().map(|i| u(i)).collect(),
                admins: vec![u("d")],
                owner: Some(u("o")),
            },
            profiles: ids
                .iter()
                .map(|i| Profile {
                    user_id: u(i),
                    display_name: name_of(i),
                    avatar_url: None,
                })
                .collect(),
        });
    }
    rx.try_iter().for_each(drop);
    (model, rx)
}

fn context() -> egui::Context {
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    ctx
}

/// Every string a frame painted, in order.
fn texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<String> {
    fn walk(shape: &Shape, out: &mut Vec<String>) {
        match shape {
            Shape::Text(t) => out.push(t.galley.text().to_owned()),
            Shape::Vec(list) => list.iter().for_each(|s| walk(s, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for s in shapes {
        walk(&s.shape, &mut out);
    }
    out
}

fn frame(ctx: &egui::Context, f: impl FnMut(&mut egui::Ui)) -> Vec<String> {
    let mut f = f;
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1000.0, 800.0),
        )),
        ..Default::default()
    };
    // Areas (modals) lay out in their first frame and draw in the second.
    let mut output = ctx.run_ui(input.clone(), |ui| f(ui));
    output.textures_delta.clear();
    let mut output = ctx.run_ui(input, |ui| f(ui));
    output.textures_delta.clear();
    texts(&output.shapes)
}

/// The shapes one frame of `f` painted.
fn shapes(ctx: &egui::Context, f: impl FnOnce(&mut egui::Ui)) -> Vec<egui::epaint::ClippedShape> {
    let mut f = Some(f);
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        if let Some(f) = f.take() {
            f(ui);
        }
    });
    output.textures_delta.clear();
    output.shapes
}

fn has(texts: &[String], needle: &str) -> bool {
    texts.iter().any(|t| t.contains(needle))
}

fn position(texts: &[String], needle: &str) -> usize {
    texts
        .iter()
        .position(|t| t.contains(needle))
        .unwrap_or_else(|| panic!("{needle:?} not painted in {texts:?}"))
}

fn admin_commands(rx: &mpsc::Receiver<Command>) -> Vec<AdminCommand> {
    rx.try_iter()
        .filter_map(|c| match c {
            Command::GroupAdmin(a) => Some(a),
            _ => None,
        })
        .collect()
}

// ---- the member list -----------------------------------------------------------------------------

#[test]
fn member_rows_put_the_owner_first_then_deputies() {
    let (model, _rx) = rig("me");
    let core = model.lock();
    let (rows, hidden) = member_rows(core.state(), &conv(), "");
    assert!(!hidden);
    let order: Vec<(&str, Role)> = rows.iter().map(|r| (r.user.as_str(), r.role)).collect();
    assert_eq!(
        order,
        [
            ("o", Role::Owner),
            ("d", Role::Deputy),
            ("m1", Role::Member),
            ("me", Role::Member),
            ("m2", Role::Member),
        ]
    );
    let (found, _) = member_rows(core.state(), &conv(), " mi");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].user.as_str(), "m1");
}

#[test]
fn locked_member_lists_show_a_member_only_the_admins_and_themselves() {
    let (model, _rx) = rig("me");
    let mut core = model.lock();
    core.apply(ClientEvent::GroupAdmin(AdminEvent::SettingsChanged {
        conv: conv(),
        settings: GroupSettings {
            lock_view_member: true,
            ..GroupSettings::default()
        },
    }));
    let (rows, hidden) = member_rows(core.state(), &conv(), "");
    assert!(hidden);
    let ids: Vec<&str> = rows.iter().map(|r| r.user.as_str()).collect();
    assert_eq!(ids, ["o", "d", "me"]);
    // An admin sees everyone.
    drop(core);
    let (model, _rx) = rig("d");
    let mut core = model.lock();
    core.apply(ClientEvent::GroupAdmin(AdminEvent::SettingsChanged {
        conv: conv(),
        settings: GroupSettings {
            lock_view_member: true,
            ..GroupSettings::default()
        },
    }));
    assert_eq!(member_rows(core.state(), &conv(), "").0.len(), 5);
}

#[test]
fn badges_and_menus_follow_the_roles() {
    assert_eq!(badge_of(Role::Owner), Some(Badge::Owner));
    assert_eq!(badge_of(Role::Deputy), Some(Badge::Deputy));
    assert_eq!(badge_of(Role::Member), None);
    assert_eq!(
        menu_actions(Role::Owner, Role::Member),
        [MakeDeputy, TransferOwner, Remove]
    );
    assert_eq!(
        menu_actions(Role::Owner, Role::Deputy),
        [RemoveDeputy, TransferOwner, Remove]
    );
    assert_eq!(menu_actions(Role::Deputy, Role::Member), [Remove]);
    assert!(menu_actions(Role::Deputy, Role::Deputy).is_empty());
    assert!(menu_actions(Role::Member, Role::Member).is_empty());
    for me in [Role::Owner, Role::Deputy, Role::Member] {
        assert!(menu_actions(me, Role::Owner).is_empty(), "{me:?}");
    }
}

#[test]
fn the_member_dialog_draws_names_roles_and_tabs() {
    let ctx = context();
    for (me, tabs) in [("o", true), ("d", true), ("me", false)] {
        let (model, _rx) = rig(me);
        let core = model.lock();
        let mut dialog = MembersDialog::new(conv(), Tab::Members);
        let shown = frame(&ctx, |_| {
            dialog.show(&ctx, core.state(), None);
        });
        for name in ["Oanh", "Dũng", "Minh", "Mai"] {
            assert!(has(&shown, name), "{me}: {name} in {shown:?}");
        }
        assert!(position(&shown, "Oanh") < position(&shown, "Dũng"));
        assert!(position(&shown, "Dũng") < position(&shown, "Minh"));
        assert!(has(&shown, "Owner") && has(&shown, "Admin"), "{me}");
        assert_eq!(has(&shown, "Blocked ("), tabs, "{me}: admin tabs");
    }
}

#[test]
fn the_requests_and_blocked_tabs_list_people() {
    let ctx = context();
    let (model, _rx) = rig("o");
    let mut core = model.lock();
    core.apply(ClientEvent::GroupAdmin(AdminEvent::Loaded {
        conv: conv(),
        description: String::new(),
        settings: GroupSettings::default(),
        link: None,
        pending: vec![JoinRequest {
            user: u("p1"),
            name: "Phương".into(),
            avatar_url: None,
        }],
        blocked: vec![zalor_model::group_admin::BlockedMember {
            user: u("b1"),
            name: "Bảo".into(),
            avatar_url: None,
        }],
        profiles: vec![],
    }));
    let mut dialog = MembersDialog::new(conv(), Tab::Requests);
    let shown = frame(&ctx, |_| {
        dialog.show(&ctx, core.state(), None);
    });
    assert!(has(&shown, "Phương") && has(&shown, "Approve") && has(&shown, "Reject"));
    assert!(has(&shown, "Pending (1)") && has(&shown, "Blocked (1)"));
    let mut dialog = MembersDialog::new(conv(), Tab::Blocked);
    let shown = frame(&ctx, |_| {
        dialog.show(&ctx, core.state(), None);
    });
    assert!(has(&shown, "Bảo") && has(&shown, "Unblock"));
}

// ---- settings ---------------------------------------------------------------------------------------

#[test]
fn each_switch_flips_its_own_setting() {
    let base = GroupSettings::default();
    assert!(
        toggle_value(&base, Toggle::MembersSend),
        "members may send by default"
    );
    assert!(!toggle_value(&base, Toggle::Approval));
    for toggle in Toggle::MEMBERS.into_iter().chain(Toggle::OTHER) {
        let on = toggle_value(&with_toggle(&base, toggle, true), toggle);
        let off = toggle_value(&with_toggle(&base, toggle, false), toggle);
        assert!(on && !off, "{toggle:?}");
    }
    let s = with_toggle(&base, Toggle::MembersSend, false);
    assert!(s.lock_send_msg);
    assert_eq!(
        GroupSettings {
            lock_send_msg: true,
            ..base
        },
        s,
        "nothing else changes"
    );
    let s = with_toggle(&base, Toggle::Approval, true);
    assert!(s.join_appr && !s.lock_send_msg);
    assert!(with_toggle(&base, Toggle::Highlight, true).sign_admin_msg);
    assert!(with_toggle(&base, Toggle::History, true).enable_msg_history);
    assert!(with_toggle(&base, Toggle::MembersPin, false).set_topic_only);
    assert!(with_toggle(&base, Toggle::MembersNotes, false).lock_create_post);
    assert!(with_toggle(&base, Toggle::MembersPolls, false).lock_create_poll);
    assert!(with_toggle(&base, Toggle::MembersChangeInfo, false).block_name);
    assert!(with_toggle(&base, Toggle::MembersSeeAll, false).lock_view_member);
}

#[test]
fn the_settings_dialog_names_every_switch_and_gates_members() {
    let ctx = context();
    let labels = [
        "Change the group name & avatar",
        "Pin messages",
        "Create notes and reminders",
        "Create polls",
        "Send messages",
        "Membership approval",
        "Allow new members to read recent messages",
        "Highlight messages from the owner and admins",
        "Join the group by link",
    ];
    let (model, _rx) = rig("o");
    let core = model.lock();
    let mut dialog = SettingsDialog::new(conv(), core.state());
    let shown = frame(&ctx, |_| {
        dialog.show(&ctx, core.state(), None);
    });
    for label in labels {
        assert!(has(&shown, label), "{label}");
    }
    assert!(!has(
        &shown,
        "Only the owner and admins can change these settings"
    ));
    drop(core);
    // A member sees the same switches and why they cannot use them.
    let (model, _rx) = rig("me");
    let core = model.lock();
    let mut dialog = SettingsDialog::new(conv(), core.state());
    let shown = frame(&ctx, |_| {
        dialog.show(&ctx, core.state(), None);
    });
    assert!(has(&shown, "Membership approval"));
    assert!(has(
        &shown,
        "Only the owner and admins can change these settings"
    ));
}

#[test]
fn a_name_lock_shows_members_why_they_cannot_rename() {
    let ctx = context();
    let (model, _rx) = rig("me");
    let mut core = model.lock();
    core.apply(ClientEvent::GroupAdmin(AdminEvent::SettingsChanged {
        conv: conv(),
        settings: GroupSettings {
            block_name: true,
            ..GroupSettings::default()
        },
    }));
    let mut dialog = SettingsDialog::new(conv(), core.state());
    let shown = frame(&ctx, |_| {
        dialog.show(&ctx, core.state(), None);
    });
    assert!(has(
        &shown,
        "Only the owner and admins can change the name, photo"
    ));
}

// ---- link, leave, disband ------------------------------------------------------------------------------

#[test]
fn the_link_dialog_shows_the_link_and_the_owner_controls() {
    let ctx = context();
    let (model, _rx) = rig("o");
    let mut core = model.lock();
    let mut dialog = link::LinkDialog::new(conv());
    let shown = frame(&ctx, |_| {
        dialog.show(&ctx, core.state(), None);
    });
    assert!(has(&shown, "Loading"), "{shown:?}");
    core.apply(ClientEvent::GroupAdmin(AdminEvent::Loaded {
        conv: conv(),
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
    let shown = frame(&ctx, |_| {
        dialog.show(&ctx, core.state(), None);
    });
    assert!(has(&shown, "Anyone with the link can join the group."));
    assert!(
        has(&shown, "Copy link")
            && has(&shown, "Create a new link")
            && has(&shown, "Turn off link")
    );
    assert!(has(&shown, "https://zalo.me/g/abc"));
    core.apply(ClientEvent::GroupAdmin(AdminEvent::LinkChanged {
        conv: conv(),
        link: GroupLink::default(),
    }));
    let shown = frame(&ctx, |_| {
        dialog.show(&ctx, core.state(), None);
    });
    assert!(has(&shown, "The group link is off.") && has(&shown, "Turn on link"));
    assert!(!has(&shown, "Create a new link"));
}

#[test]
fn members_see_the_link_but_cannot_change_it() {
    let ctx = context();
    let (model, _rx) = rig("me");
    let mut core = model.lock();
    core.apply(ClientEvent::GroupAdmin(AdminEvent::Loaded {
        conv: conv(),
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
    let mut dialog = link::LinkDialog::new(conv());
    let shown = frame(&ctx, |_| {
        dialog.show(&ctx, core.state(), None);
    });
    assert!(has(&shown, "Copy link"));
    assert!(has(
        &shown,
        "Only the owner and admins can change the link."
    ));
    assert!(!has(&shown, "Turn off link"));
}

#[test]
fn confirmations_send_the_right_command() {
    let c = conv();
    let user = u("m1");
    let cases = [
        (
            Confirm::Remove {
                conv: c.clone(),
                user: user.clone(),
            },
            AdminCommand::Remove {
                conv: c.clone(),
                users: vec![user.clone()],
            },
        ),
        (
            Confirm::Block {
                conv: c.clone(),
                user: user.clone(),
            },
            AdminCommand::Block {
                conv: c.clone(),
                users: vec![user.clone()],
            },
        ),
        (
            Confirm::Transfer {
                conv: c.clone(),
                user: user.clone(),
            },
            AdminCommand::TransferOwner {
                conv: c.clone(),
                user: user.clone(),
            },
        ),
        (
            Confirm::Demote {
                conv: c.clone(),
                user: user.clone(),
            },
            AdminCommand::SetDeputy {
                conv: c.clone(),
                user,
                deputy: false,
            },
        ),
        (
            Confirm::Leave {
                conv: c.clone(),
                silent: true,
                busy: false,
                successor: None,
            },
            AdminCommand::Leave {
                conv: c.clone(),
                silent: true,
            },
        ),
        (
            Confirm::Disband {
                conv: c.clone(),
                busy: false,
            },
            AdminCommand::Disband { conv: c.clone() },
        ),
        (
            Confirm::Leave {
                conv: c.clone(),
                silent: false,
                busy: false,
                successor: Some(UserId::new("7")),
            },
            AdminCommand::HandOverAndLeave {
                conv: c,
                user: UserId::new("7"),
                silent: false,
            },
        ),
    ];
    for (confirm, command) in cases {
        assert_eq!(confirm.command(), command);
    }
}

#[test]
fn the_leave_and_disband_dialogs_say_what_the_official_ones_say() {
    let ctx = context();
    let (model, _rx) = rig("o");
    let core = model.lock();
    let mut leave = Confirm::leave(conv());
    let shown = frame(&ctx, |_| {
        leave.show(&ctx, core.state(), None);
    });
    assert!(has(
        &shown,
        "Leaving the group will also delete all its messages"
    ));
    assert!(has(&shown, "Leave group silently"));
    assert!(
        has(&shown, "given to a member chosen at random"),
        "the owner is warned"
    );
    let mut disband = Confirm::Disband {
        conv: conv(),
        busy: false,
    };
    let shown = frame(&ctx, |_| {
        disband.show(&ctx, core.state(), None);
    });
    assert!(has(&shown, "CANNOT be undone") && has(&shown, "Nhóm"));
    drop(core);
    // A member is not warned about ownership.
    let (model, _rx) = rig("me");
    let core = model.lock();
    let mut leave = Confirm::leave(conv());
    let shown = frame(&ctx, |_| {
        leave.show(&ctx, core.state(), Some("boom"));
    });
    assert!(!has(&shown, "chosen at random"));
    assert!(has(&shown, "boom"), "the error shows");
}

#[test]
fn leaving_is_offered_for_groups_only() {
    use crate::chat_list_menu::{MenuItem, menu_items};
    let (model, _rx) = rig("me");
    let core = model.lock();
    let group = menu_items(core.state(), &conv(), false);
    assert!(group.contains(&MenuItem::LeaveGroup(conv())));
    let direct = menu_items(core.state(), &ConvId::new("u:7"), false);
    assert!(!direct.iter().any(|i| matches!(i, MenuItem::LeaveGroup(_))));
}

// ---- opening dialogs -----------------------------------------------------------------------------------

#[test]
fn requests_open_dialogs_and_load_their_data() {
    let ctx = context();
    let (model, rx) = rig("o");
    let mut ui = GroupAdminUi::default();
    for (req, loads) in [
        (Request::Members(conv()), true),
        (Request::Settings(conv()), true),
        (Request::Link(conv()), true),
        (Request::Leave(conv()), false),
        (Request::Storage(conv(), StorageTab::Files), false),
        (Request::JoinLink(None), false),
    ] {
        request(&ctx, req.clone());
        frame(&ctx, |_| ui.show(&ctx, &mut model.lock()));
        assert!(ui.dialog.is_some(), "{req:?}");
        let sent = admin_commands(&rx);
        assert_eq!(
            sent.contains(&AdminCommand::Load { conv: conv() }),
            loads,
            "{req:?}: {sent:?}"
        );
    }
}

#[test]
fn a_group_link_clicked_anywhere_opens_the_join_dialog() {
    let ctx = context();
    let (model, _rx) = rig("me");
    let mut ui = GroupAdminUi::default();
    // In one frame, as in the app: a click on a link in a message asks the context to open
    // the browser, then the dialogs run. Other links are left alone.
    frame(&ctx, |_| {
        ctx.open_url(egui::OpenUrl::new_tab("https://zalo.me/g/abc123"));
        ui.show(&ctx, &mut model.lock());
    });
    let Some(Dialog::Join(join)) = &ui.dialog else {
        panic!("no join dialog");
    };
    assert_eq!(join.link().as_deref(), Some("https://zalo.me/g/abc123"));
}

#[test]
fn a_group_that_is_gone_closes_its_dialog() {
    let ctx = context();
    let (model, _rx) = rig("me");
    let mut ui = GroupAdminUi::default();
    request(&ctx, Request::Leave(conv()));
    frame(&ctx, |_| ui.show(&ctx, &mut model.lock()));
    assert!(ui.dialog.is_some());
    model
        .lock()
        .apply(ClientEvent::GroupAdmin(AdminEvent::Left { conv: conv() }));
    frame(&ctx, |_| ui.show(&ctx, &mut model.lock()));
    assert!(ui.dialog.is_none());
}

#[test]
fn a_failed_command_shows_in_the_open_dialog() {
    let ctx = context();
    let (model, _rx) = rig("o");
    let mut ui = GroupAdminUi::default();
    request(&ctx, Request::Leave(conv()));
    frame(&ctx, |_| ui.show(&ctx, &mut model.lock()));
    model
        .lock()
        .apply(ClientEvent::GroupAdmin(AdminEvent::Failed(
            zalor_model::group_admin::AdminFailure {
                conv: Some(conv()),
                what: zalor_model::group_admin::AdminWhat::Leave,
                reason: zalor_model::group_admin::NOT_ALLOWED.into(),
            },
        )));
    let shown = frame(&ctx, |_| ui.show(&ctx, &mut model.lock()));
    assert!(
        has(&shown, "Only the owner and admins can do this."),
        "{shown:?}"
    );
}

#[test]
fn the_join_dialog_walks_through_lookup_and_outcome() {
    let ctx = context();
    let (model, _rx) = rig("me");
    let core = model.lock();
    let mut dialog = link::JoinDialog::new(Some("zalo.me/g/xyz".into()));
    assert_eq!(dialog.link().as_deref(), Some("https://zalo.me/g/xyz"));
    let shown = frame(&ctx, |_| {
        dialog.show(&ctx, core.state(), None);
    });
    assert!(has(&shown, "Look up"));
    let mut bad = link::JoinDialog::new(Some("https://example.com/x".into()));
    let shown = frame(&ctx, |_| {
        bad.show(&ctx, core.state(), None);
    });
    assert!(has(&shown, "This is not a group link"));
    drop(core);
    // The preview only shows for the link that was asked for; asking needs a click, so the
    // dialog's own flow is covered by its commands in the model tests.
    assert!(bad.link().is_none());
}

// ---- storage ---------------------------------------------------------------------------------------

fn incoming(n: u64, sender: &str, ts: i64, body: MessageBody) -> IncomingMessage {
    IncomingMessage {
        server_id: MsgId::new(format!("s{n}")),
        local_id: None,
        sender: u(sender),
        ts: Timestamp(ts),
        body,
        reactions: Reactions::default(),
    }
}

fn attachment(kind: AttachmentKind, name: &str) -> MessageBody {
    MessageBody::Attachment(Attachment {
        kind,
        name: name.into(),
        size: 4096,
        url: Some(format!("https://cdn.test/{name}")),
        ..Attachment::default()
    })
}

const DAY: i64 = 24 * 60 * 60 * 1000;

fn with_history(model: &SharedModel, now: i64) {
    let img = AttachmentKind::Image {
        width: 1,
        height: 1,
    };
    let vid = AttachmentKind::Video {
        width: 0,
        height: 0,
    };
    model.lock().apply(ClientEvent::HistoryLoaded {
        conv: conv(),
        messages: vec![
            incoming(1, "m1", now - 40 * DAY, attachment(img, "old.jpg")),
            incoming(
                2,
                "m2",
                now - 10 * DAY,
                attachment(AttachmentKind::File, "report.pdf"),
            ),
            incoming(
                3,
                "m1",
                now - 3 * DAY,
                MessageBody::Text("see https://a.test/x".into()),
            ),
            incoming(4, "m2", now - 2 * DAY, attachment(vid, "clip.mp4")),
            incoming(
                5,
                "m1",
                now - DAY,
                attachment(AttachmentKind::File, "plan.xlsx"),
            ),
            incoming(
                6,
                "m2",
                now - 1000,
                MessageBody::Text("again https://a.test/x".into()),
            ),
        ],
        has_older: false,
    });
}

#[test]
fn storage_lists_items_newest_first_per_tab() {
    let now = time_fmt::now().millis();
    let (model, _rx) = rig("me");
    with_history(&model, now);
    let core = model.lock();
    let items = storage::collect(core.state().messages(&conv()).unwrap().iter());
    let of = |tab| -> Vec<&str> {
        items
            .iter()
            .filter(|i| i.tab == tab)
            .map(|i| i.name.as_str())
            .collect()
    };
    assert_eq!(of(StorageTab::Media), ["clip.mp4", "old.jpg"]);
    assert_eq!(of(StorageTab::Files), ["plan.xlsx", "report.pdf"]);
    // The link appears once, at its newest message.
    assert_eq!(of(StorageTab::Links), ["https://a.test/x"]);
    let link = items.iter().find(|i| i.tab == StorageTab::Links).unwrap();
    assert_eq!(link.sender, u("m2"));
    assert!(items.iter().find(|i| i.name == "clip.mp4").unwrap().video);
}

#[test]
fn storage_filters_by_sender_and_date() {
    let now = time_fmt::now();
    let (model, _rx) = rig("me");
    with_history(&model, now.millis());
    let core = model.lock();
    let items = storage::collect(core.state().messages(&conv()).unwrap().iter());
    let files = |sender: Option<&UserId>, range| -> Vec<&str> {
        storage::filtered(&items, StorageTab::Files, sender, range, now)
            .into_iter()
            .map(|i| i.name.as_str())
            .collect()
    };
    assert_eq!(files(None, Range::Any), ["plan.xlsx", "report.pdf"]);
    assert_eq!(files(None, Range::Days7), ["plan.xlsx"]);
    assert_eq!(files(None, Range::Days30), ["plan.xlsx", "report.pdf"]);
    assert_eq!(files(Some(&u("m2")), Range::Any), ["report.pdf"]);
    assert!(files(Some(&u("m2")), Range::Days7).is_empty());
    let media = storage::filtered(&items, StorageTab::Media, None, Range::Days30, now);
    assert_eq!(media.len(), 1, "the 40 day old picture is out of range");
    assert_eq!(
        storage::senders(&items, StorageTab::Media),
        [u("m2"), u("m1")]
    );
}

#[test]
fn storage_groups_items_by_month_and_lists_their_days() {
    let now = time_fmt::now();
    let (model, _rx) = rig("me");
    with_history(&model, now.millis());
    let core = model.lock();
    let items = storage::collect(core.state().messages(&conv()).unwrap().iter());
    let all = storage::filtered(&items, StorageTab::Media, None, Range::Any, now);
    let months = storage::by_month(&all);
    assert!(months.len() >= 2, "40 days apart is two months");
    assert!(months[0].0 > months[1].0, "newest month first");
    assert_eq!(months.iter().map(|m| m.1.len()).sum::<usize>(), 2);
    assert_eq!(storage::days(&all).len(), 2);
    let same = [&items[0], &items[0]];
    assert_eq!(storage::by_month(&same).len(), 1);
    assert_eq!(storage::days(&same).len(), 1);
}

#[test]
fn storage_lists_the_largest_files_first() {
    let now = time_fmt::now();
    let (model, _rx) = rig("me");
    with_history(&model, now.millis());
    let core = model.lock();
    let mut items = storage::collect(core.state().messages(&conv()).unwrap().iter());
    items.iter_mut().find(|i| i.name == "old.jpg").unwrap().size = 9000;
    let mut shown = storage::filtered(&items, StorageTab::Largest, None, Range::Any, now);
    storage::largest(&mut shown);
    assert_eq!(shown[0].name, "old.jpg");
    assert_eq!(shown.len(), 4, "links have no size");
}

#[test]
fn the_storage_view_selects_and_offers_actions() {
    let ctx = context();
    let (model, _rx) = rig("me");
    with_history(&model, time_fmt::now().millis());
    let core = model.lock();
    let mut view = StorageView::new(conv(), StorageTab::Files);
    view.selecting = true;
    let shown = frame(&ctx, |_| {
        view.show(&ctx, core.state());
    });
    assert!(
        has(&shown, "0 selected") && has(&shown, "Forward"),
        "{shown:?}"
    );
    assert!(has(&shown, "Delete for me") && has(&shown, "plan.xlsx"));
}

#[test]
fn the_storage_view_draws_tabs_days_and_items() {
    let ctx = context();
    let now = time_fmt::now().millis();
    let (model, _rx) = rig("me");
    with_history(&model, now);
    let core = model.lock();
    let mut view = StorageView::new(conv(), StorageTab::Files);
    let shown = frame(&ctx, |_| {
        let out = view.show(&ctx, core.state());
        assert!(out.raw.is_empty() && !out.close);
    });
    assert!(
        has(&shown, "Files (2)") && has(&shown, "Photos/Videos (2)") && has(&shown, "Links (1)")
    );
    assert!(has(&shown, "plan.xlsx") && has(&shown, "report.pdf"));
    assert!(
        has(&shown, "Today") || has(&shown, "Yesterday") || has(&shown, "/"),
        "{shown:?}"
    );
    assert!(has(&shown, "Open") && has(&shown, "Save"));
    assert!(has(&shown, "All senders") && has(&shown, "Any time"));
    view.tab = StorageTab::Links;
    let shown = frame(&ctx, |_| {
        view.show(&ctx, core.state());
    });
    assert!(has(&shown, "https://a.test/x"));
    view.tab = StorageTab::Media;
    view.sender = Some(u("m1"));
    let shown = frame(&ctx, |_| {
        view.show(&ctx, core.state());
    });
    assert!(has(&shown, "1 items") || has(&shown, "1 item"), "{shown:?}");
}

#[test]
fn an_empty_storage_view_says_so() {
    let ctx = context();
    let (model, _rx) = rig("me");
    let core = model.lock();
    let mut view = StorageView::new(conv(), StorageTab::Media);
    let shown = frame(&ctx, |_| {
        view.show(&ctx, core.state());
    });
    assert!(has(
        &shown,
        "No photos or videos are shared in this conversation"
    ));
}

#[test]
fn the_storage_view_offers_older_messages() {
    let ctx = context();
    let (model, _rx) = rig("me");
    model.lock().apply(ClientEvent::HistoryLoaded {
        conv: conv(),
        messages: vec![incoming(
            1,
            "m1",
            time_fmt::now().millis(),
            MessageBody::Text("hi".into()),
        )],
        has_older: true,
    });
    let core = model.lock();
    let mut view = StorageView::new(conv(), StorageTab::Media);
    let shown = frame(&ctx, |_| {
        view.show(&ctx, core.state());
    });
    assert!(has(&shown, "Load older messages"), "{shown:?}");
}

// ---- avatars ---------------------------------------------------------------------------------------

#[test]
fn role_badges_are_drawn_on_avatars() {
    let ctx = context();
    let (model, _rx) = rig("me");
    let core = model.lock();
    let before = shapes(&ctx, |ui| {
        Avatar::user(core.state(), &u("o")).paint(ui, core.state(), egui::pos2(40.0, 40.0), 48.0);
    });
    let owner = shapes(&ctx, |ui| {
        Avatar::user(core.state(), &u("o"))
            .badge(Some(Badge::Owner))
            .paint(ui, core.state(), egui::pos2(40.0, 40.0), 48.0);
    });
    let deputy = shapes(&ctx, |ui| {
        Avatar::user(core.state(), &u("d"))
            .badge(Some(Badge::Deputy))
            .paint(ui, core.state(), egui::pos2(40.0, 40.0), 48.0);
    });
    assert!(owner.len() > before.len(), "the key is an extra shape");
    assert!(has(&texts(&owner), glyphs::KEY));
    assert!(has(&texts(&deputy), glyphs::SHIELD));
    let rect = crate::avatar::layout::badge_rect(Badge::Owner, egui::pos2(40.0, 40.0), 48.0);
    assert!(rect.width() > 12.0 && rect.width() <= 16.0);
}

// ---- permission gating elsewhere -------------------------------------------------------------

fn locked() -> GroupSettings {
    GroupSettings {
        sign_admin_msg: true,
        set_topic_only: true,
        lock_create_post: true,
        lock_create_poll: true,
        lock_send_msg: true,
        ..GroupSettings::default()
    }
}

fn lock(model: &SharedModel) {
    model
        .lock()
        .apply(ClientEvent::GroupAdmin(AdminEvent::SettingsChanged {
            conv: conv(),
            settings: locked(),
        }));
}

#[test]
fn locked_switches_gate_pins_tools_and_sending_for_members_only() {
    use crate::group_tools::{GroupToolsUi, ToolKind, may_create};
    use zalor_model::group_admin::Action;
    for (me, admin) in [("me", false), ("d", true), ("o", true)] {
        let (model, _rx) = rig(me);
        let core = model.lock();
        // Nothing is locked before the settings are known.
        assert!(core.state().may(&conv(), Action::SendMessage));
        drop(core);
        lock(&model);
        let mut core = model.lock();
        let state = core.state();
        assert_eq!(state.may(&conv(), Action::SendMessage), admin, "{me}");
        for kind in [ToolKind::Poll, ToolKind::Note, ToolKind::Reminder] {
            assert_eq!(may_create(state, kind, &conv()), admin, "{me} {kind:?}");
        }
        assert_eq!(
            GroupToolsUi::default().open(&core, ToolKind::Poll, &conv()),
            admin
        );
        let pin = core
            .state_mut()
            .set_pinned_id(&conv(), &MsgId::new("s1"), true);
        assert_eq!(pin.is_some(), admin, "{me} pins");
        // A 1-1 chat has no such switches.
        assert!(core.state().may(&ConvId::new("u:7"), Action::SendMessage));
    }
}

#[test]
fn a_member_of_a_send_locked_group_sees_the_notice_instead_of_the_input() {
    let ctx = context();
    for (me, locked_out) in [("me", true), ("d", false)] {
        let (model, _rx) = rig(me);
        lock(&model);
        let core = model.lock();
        let mut composer = crate::composer::Composer::default();
        let shown = frame(&ctx, |ui| {
            composer.show(ui, core.state(), &conv());
        });
        assert_eq!(
            has(&shown, crate::i18n::t("composer.send_locked")),
            locked_out,
            "{me}: {shown:?}"
        );
    }
}

#[test]
fn a_picture_pasted_where_only_admins_write_says_so_and_only_in_that_chat() {
    let ctx = context();
    let (model, _rx) = rig("me");
    lock(&model);
    let core = model.lock();
    let mut composer = crate::composer::Composer::default();
    let note = crate::i18n::t("composer.paste_locked");
    let paste = egui::Event::PasteImage(std::sync::Arc::new(egui::ColorImage::filled(
        [4, 4],
        egui::Color32::RED,
    )));
    let mut shown = |events: Vec<egui::Event>, chat: &ConvId| {
        let input = egui::RawInput {
            events,
            ..egui::RawInput::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            composer.show(ui, core.state(), chat);
        });
        out.textures_delta.clear();
        let mut texts = Vec::new();
        for clipped in &out.shapes {
            if let Shape::Text(t) = &clipped.shape {
                texts.push(t.galley.job.text.clone());
            }
        }
        texts.iter().any(|t| t.contains(&*note))
    };
    assert!(!shown(Vec::new(), &conv()));
    assert!(shown(vec![paste], &conv()));
    assert!(shown(Vec::new(), &conv()), "it stays in its chat");
    assert!(!shown(Vec::new(), &ConvId::new("u:7")));
}

#[test]
fn highlighted_admin_messages_are_outlined_and_badged() {
    let ctx = context();
    crate::theme::apply(&ctx);
    let (model, _rx) = rig("me");
    model.lock().apply(ClientEvent::HistoryLoaded {
        conv: conv(),
        messages: vec![
            incoming(1, "o", 1_800_000_000_000, MessageBody::Text("owner".into())),
            incoming(
                2,
                "m1",
                1_800_000_100_000,
                MessageBody::Text("member".into()),
            ),
        ],
        has_older: false,
    });
    let outlines = |model: &SharedModel| {
        let core = model.lock();
        let mut log = crate::message_log::MessageLog::default();
        let border = crate::theme::LIGHT.admin_border;
        let mut n = 0;
        for _ in 0..2 {
            n = 0;
            for s in shapes(&ctx, |ui| {
                log.show(ui, core.state(), &conv());
            }) {
                if let Shape::Rect(r) = &s.shape
                    && r.stroke.color == border
                    && r.stroke.width > 0.0
                {
                    n += 1;
                }
            }
        }
        n
    };
    ctx.set_theme(egui::Theme::Light);
    assert_eq!(outlines(&model), 0, "off until the group turns it on");
    lock(&model);
    assert_eq!(outlines(&model), 1, "the owner's message only");
}

#[test]
fn every_dialog_fits_a_finger() {
    for (what, asked) in [
        ("group-admin-members", Request::Members(conv())),
        ("group-admin-settings", Request::Settings(conv())),
        ("group-admin-link", Request::Link(conv())),
        ("group-admin-join", Request::JoinLink(None)),
        ("group-admin-confirm", Request::Disband(conv())),
        ("group-admin-analyzer", Request::Analyzer(conv())),
        (
            "group-admin-storage",
            Request::Storage(conv(), StorageTab::Files),
        ),
    ] {
        let (model, _rx) = rig("o");
        let mut core = model.lock();
        core.apply(ClientEvent::GroupAdmin(AdminEvent::Loaded {
            conv: conv(),
            description: "Một lời giới thiệu nhóm khá dài để phải xuống dòng".into(),
            settings: GroupSettings::default(),
            link: None,
            pending: Vec::new(),
            blocked: Vec::new(),
            profiles: Vec::new(),
        }));
        let mut admin = GroupAdminUi::default();
        admin.open(&mut core, asked);
        crate::responsive_tests::fits_a_finger(what, |ui| admin.show(ui.ctx(), &mut core));
    }
}

/// The group dialog `request` opens, over a history with pictures, files and links.
fn dialog_of(request: &Request) -> impl FnMut(&mut egui::Ui) + use<> {
    let (model, commands) = rig("o");
    with_history(&model, time_fmt::now().millis());
    let mut admin = GroupAdminUi::default();
    admin.open(&mut model.lock(), request.clone());
    move |ui| {
        let _kept = &commands;
        admin.show(ui.ctx(), &mut model.lock());
    }
}

#[test]
fn the_menus_of_the_members_fit() {
    let menus = crate::menu_check::menus_fit("members", 1, || dialog_of(&Request::Members(conv())));
    crate::menu_check::assert_opens(&menus, "Remove from group");
}

#[test]
fn the_menus_of_the_shared_storage_fit() {
    for tab in [StorageTab::Media, StorageTab::Files, StorageTab::Links] {
        let menus = crate::menu_check::menus_fit("storage", 1, || {
            dialog_of(&Request::Storage(conv(), tab))
        });
        crate::menu_check::assert_opens(&menus, "Delete for me");
    }
}
