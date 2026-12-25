//! Roles and permissions, the commands' checks and the events of group administration.

use crate::group_admin::LinkPreview;
use crate::group_admin::*;
use crate::*;

const G: &str = "g:9";

fn u(id: &str) -> UserId {
    UserId::new(id)
}

fn conv() -> ConvId {
    ConvId::new(G)
}

/// A group of five: `o` owns it, `d` is a deputy, `m1`, `m2` and the account `me` are members.
fn state(me: &str) -> State {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: u(me),
        display_name: "Tôi".into(),
        phone: None,
        avatar_url: None,
    }));
    s.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
        conv(),
        ConversationKind::Group { member_count: 5 },
        "Team",
    )]));
    let ids = ["o", "d", "m1", "m2", "me"];
    s.apply(ClientEvent::GroupMembersLoaded {
        conv: conv(),
        members: GroupMembers {
            members: ids.iter().map(|i| u(i)).collect(),
            admins: vec![u("d")],
            owner: Some(u("o")),
        },
        profiles: vec![Profile {
            user_id: u("m1"),
            display_name: "Minh".into(),
            avatar_url: None,
        }],
    });
    s
}

fn roster(s: &State) -> GroupMembers {
    s.composer().members(&conv()).cloned().unwrap()
}

fn count(s: &State) -> u32 {
    match s.conversation(&conv()).unwrap().kind {
        ConversationKind::Group { member_count } => member_count,
        ConversationKind::Direct { .. } => unreachable!(),
    }
}

#[test]
fn roles_come_from_the_roster() {
    let s = state("me");
    assert_eq!(s.role_of(&conv(), &u("o")), Role::Owner);
    assert_eq!(s.role_of(&conv(), &u("d")), Role::Deputy);
    assert_eq!(s.role_of(&conv(), &u("m1")), Role::Member);
    assert_eq!(s.role_of(&conv(), &u("stranger")), Role::Member);
    assert_eq!(s.my_role(&conv()), Role::Member);
    assert_eq!(state("d").my_role(&conv()), Role::Deputy);
    assert_eq!(state("o").my_role(&conv()), Role::Owner);
    assert_eq!(
        Role::of(None, &u("o")),
        Role::Member,
        "no roster, no rights"
    );
}

#[test]
fn settings_decide_what_members_may_do() {
    let open = GroupSettings::default();
    let locked = GroupSettings {
        block_name: true,
        set_topic_only: true,
        lock_create_post: true,
        lock_create_poll: true,
        lock_send_msg: true,
        lock_view_member: true,
        ..GroupSettings::default()
    };
    let restricted = [
        Action::ChangeInfo,
        Action::PinMessage,
        Action::CreateNote,
        Action::CreatePoll,
        Action::SendMessage,
        Action::ViewMembers,
    ];
    for action in restricted {
        assert!(Role::Member.may(action, &open), "{action:?} open");
        assert!(!Role::Member.may(action, &locked), "{action:?} locked");
        for admin in [Role::Owner, Role::Deputy] {
            assert!(admin.may(action, &locked), "{admin:?} {action:?}");
        }
    }
    // One switch at a time.
    let only_send = GroupSettings {
        lock_send_msg: true,
        ..open
    };
    assert!(!Role::Member.may(Action::SendMessage, &only_send));
    assert!(Role::Member.may(Action::CreatePoll, &only_send));
    // Managing the group is for admins whatever the settings; disbanding for the owner.
    assert!(!Role::Member.may(Action::Manage, &open));
    assert!(Role::Deputy.may(Action::Manage, &open));
    assert!(Role::Owner.may(Action::Disband, &open));
    assert!(!Role::Deputy.may(Action::Disband, &open));
    assert!(!Role::Member.may(Action::Disband, &open));
}

#[test]
fn who_may_manage_whom() {
    use Manage::*;
    use Role::*;
    for what in [Remove, MakeDeputy, RemoveDeputy, TransferOwner] {
        for actor in [Owner, Deputy, Member] {
            assert!(!actor.may_manage(what, Owner), "nobody manages the owner");
        }
    }
    assert!(Owner.may_manage(Remove, Member) && Owner.may_manage(Remove, Deputy));
    assert!(Deputy.may_manage(Remove, Member));
    assert!(!Deputy.may_manage(Remove, Deputy));
    assert!(!Member.may_manage(Remove, Member));
    assert!(Owner.may_manage(MakeDeputy, Member));
    assert!(!Owner.may_manage(MakeDeputy, Deputy));
    assert!(Owner.may_manage(RemoveDeputy, Deputy));
    assert!(!Owner.may_manage(RemoveDeputy, Member));
    assert!(!Deputy.may_manage(MakeDeputy, Member));
    assert!(!Deputy.may_manage(RemoveDeputy, Deputy));
    assert!(Owner.may_manage(TransferOwner, Deputy) && Owner.may_manage(TransferOwner, Member));
    assert!(!Deputy.may_manage(TransferOwner, Member));
}

#[test]
fn commands_are_checked_against_the_role() {
    let kick = |users: &[&str]| AdminCommand::Remove {
        conv: conv(),
        users: users.iter().map(|i| u(i)).collect(),
    };
    // An owner removes anyone but themselves-as-owner.
    let mut owner = state("o");
    assert!(owner.admin_command(kick(&["d", "m1"])).is_some());
    assert!(owner.admin_command(kick(&["o"])).is_none());
    assert!(owner.admin_command(kick(&[])).is_none(), "nobody to remove");
    // A deputy removes members, not deputies or the owner, even in a mixed list.
    let mut deputy = state("d");
    assert!(deputy.admin_command(kick(&["m1", "m2"])).is_some());
    assert!(deputy.admin_command(kick(&["m1", "o"])).is_none());
    assert_eq!(
        deputy.group_admin().failure().map(|f| f.reason.as_str()),
        Some(NOT_ALLOWED)
    );
    // A member does nothing.
    let mut member = state("me");
    for c in [
        kick(&["m1"]),
        AdminCommand::Block {
            conv: conv(),
            users: vec![u("m1")],
        },
        AdminCommand::SetDeputy {
            conv: conv(),
            user: u("m1"),
            deputy: true,
        },
        AdminCommand::UpdateSettings {
            conv: conv(),
            settings: GroupSettings::default(),
        },
        AdminCommand::EnableLink { conv: conv() },
        AdminCommand::Disband { conv: conv() },
    ] {
        assert!(member.admin_command(c.clone()).is_none(), "{c:?}");
    }
    // Everybody may load, leave and join by link.
    for c in [
        AdminCommand::Load { conv: conv() },
        AdminCommand::Leave {
            conv: conv(),
            silent: true,
        },
        AdminCommand::JoinLink {
            link: "https://zalo.me/g/x".into(),
        },
    ] {
        assert_eq!(
            member.admin_command(c.clone()),
            Some(Command::GroupAdmin(c))
        );
    }
}

#[test]
fn owner_only_commands() {
    let promote = |user: &str, deputy| AdminCommand::SetDeputy {
        conv: conv(),
        user: u(user),
        deputy,
    };
    let mut owner = state("o");
    assert!(owner.admin_command(promote("m1", true)).is_some());
    assert!(
        owner.admin_command(promote("d", true)).is_none(),
        "already one"
    );
    assert!(owner.admin_command(promote("d", false)).is_some());
    assert!(
        owner.admin_command(promote("m1", false)).is_none(),
        "not one"
    );
    let hand = |user: &str| AdminCommand::TransferOwner {
        conv: conv(),
        user: u(user),
    };
    assert!(owner.admin_command(hand("d")).is_some());
    assert!(owner.admin_command(hand("o")).is_none(), "to yourself");
    assert!(
        owner
            .admin_command(AdminCommand::Disband { conv: conv() })
            .is_some()
    );
    let mut deputy = state("d");
    assert!(deputy.admin_command(promote("m1", true)).is_none());
    assert!(deputy.admin_command(hand("m1")).is_none());
    assert!(
        deputy
            .admin_command(AdminCommand::Disband { conv: conv() })
            .is_none()
    );
    // But a deputy runs the settings, the link and the requests.
    for c in [
        AdminCommand::UpdateSettings {
            conv: conv(),
            settings: GroupSettings {
                join_appr: true,
                ..GroupSettings::default()
            },
        },
        AdminCommand::EnableLink { conv: conv() },
        AdminCommand::DisableLink { conv: conv() },
        AdminCommand::Review {
            conv: conv(),
            users: vec![u("5")],
            approve: true,
        },
        AdminCommand::Unblock {
            conv: conv(),
            users: vec![u("5")],
        },
    ] {
        assert!(deputy.admin_command(c.clone()).is_some(), "{c:?}");
    }
}

#[test]
fn renaming_follows_the_name_lock() {
    let rename = AdminCommand::Rename {
        conv: conv(),
        name: "Mới".into(),
    };
    let mut s = state("me");
    assert!(s.admin_command(rename.clone()).is_some(), "open by default");
    s.apply(ClientEvent::GroupAdmin(AdminEvent::SettingsChanged {
        conv: conv(),
        settings: GroupSettings {
            block_name: true,
            ..GroupSettings::default()
        },
    }));
    assert!(s.admin_command(rename).is_none());
    assert!(!s.may(&conv(), Action::ChangeInfo));
    assert!(s.may(&conv(), Action::CreatePoll));
}

#[test]
fn non_groups_and_signed_out_are_refused() {
    let mut s = state("o");
    s.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
        ConvId::new("u:1"),
        ConversationKind::Direct { peer: u("1") },
        "An",
    )]));
    assert!(
        s.admin_command(AdminCommand::Load {
            conv: ConvId::new("u:1")
        })
        .is_none()
    );
    assert!(
        State::new()
            .admin_command(AdminCommand::Load { conv: conv() })
            .is_none()
    );
}

#[test]
fn loading_fills_the_store_and_the_names() {
    let mut s = state("o");
    assert!(s.group_admin().info(&conv()).is_none());
    s.apply(ClientEvent::GroupAdmin(AdminEvent::Loaded {
        conv: conv(),
        description: "Chuyện nhóm".into(),
        settings: GroupSettings {
            join_appr: true,
            ..GroupSettings::default()
        },
        link: Some(GroupLink {
            enabled: true,
            url: Some("https://zalo.me/g/abc".into()),
            expires: None,
        }),
        pending: vec![JoinRequest {
            user: u("p1"),
            name: "Phương".into(),
            avatar_url: None,
        }],
        blocked: vec![],
        profiles: vec![Profile {
            user_id: u("p1"),
            display_name: "Phương".into(),
            avatar_url: None,
        }],
    }));
    let info = s.group_admin().info(&conv()).unwrap();
    assert!(info.loaded && info.settings.join_appr);
    assert_eq!(info.description, "Chuyện nhóm");
    assert_eq!(info.pending.len(), 1);
    assert_eq!(
        info.link.as_ref().unwrap().url.as_deref(),
        Some("https://zalo.me/g/abc")
    );
    assert_eq!(s.display_name(&u("p1")), "Phương");
}

#[test]
fn role_events_edit_the_roster() {
    let mut s = state("me");
    let ev = |e| ClientEvent::GroupAdmin(e);
    s.apply(ev(AdminEvent::RoleChanged {
        conv: conv(),
        users: vec![u("m1"), u("o")],
        deputy: true,
    }));
    assert_eq!(s.role_of(&conv(), &u("m1")), Role::Deputy);
    assert_eq!(
        s.role_of(&conv(), &u("o")),
        Role::Owner,
        "the owner stays the owner"
    );
    s.apply(ev(AdminEvent::RoleChanged {
        conv: conv(),
        users: vec![u("d"), u("m1")],
        deputy: false,
    }));
    assert_eq!(s.role_of(&conv(), &u("d")), Role::Member);
    assert!(roster(&s).admins.is_empty());
    // The account itself, promoted by the owner on another device.
    s.apply(ev(AdminEvent::RoleChanged {
        conv: conv(),
        users: vec![u("me")],
        deputy: true,
    }));
    assert_eq!(s.my_role(&conv()), Role::Deputy);
    assert!(s.may(&conv(), Action::Manage));
}

#[test]
fn transferring_ownership_swaps_the_roles() {
    let mut s = state("o");
    s.apply(ClientEvent::GroupAdmin(AdminEvent::OwnerChanged {
        conv: conv(),
        owner: u("d"),
    }));
    let r = roster(&s);
    assert_eq!(r.owner, Some(u("d")));
    assert!(r.admins.is_empty(), "the new owner is no deputy");
    assert!(r.members.contains(&u("o")));
    assert_eq!(s.my_role(&conv()), Role::Member);
    assert!(!s.may(&conv(), Action::Disband));
    // Repeating it changes nothing.
    s.apply(ClientEvent::GroupAdmin(AdminEvent::OwnerChanged {
        conv: conv(),
        owner: u("d"),
    }));
    assert_eq!(roster(&s).members.len(), 5);
}

#[test]
fn removed_and_blocked_people_leave_the_roster() {
    let mut s = state("o");
    let ev = |e| ClientEvent::GroupAdmin(e);
    s.apply(ev(AdminEvent::MembersRemoved {
        conv: conv(),
        users: vec![u("m2")],
        blocked: false,
    }));
    assert_eq!(count(&s), 4);
    assert!(!roster(&s).members.contains(&u("m2")));
    assert!(s.group_admin().info(&conv()).unwrap().blocked.is_empty());
    s.apply(ev(AdminEvent::MembersRemoved {
        conv: conv(),
        users: vec![u("m1"), u("d")],
        blocked: true,
    }));
    assert_eq!(count(&s), 2);
    assert!(
        roster(&s).admins.is_empty(),
        "a removed deputy is no deputy"
    );
    let info = s.group_admin().info(&conv()).unwrap();
    let blocked: Vec<&str> = info.blocked.iter().map(|b| b.user.as_str()).collect();
    assert_eq!(blocked, ["m1", "d"]);
    assert_eq!(info.blocked[0].name, "Minh");
    // Removing the same person twice is not a second subtraction.
    s.apply(ev(AdminEvent::MembersRemoved {
        conv: conv(),
        users: vec![u("m1")],
        blocked: true,
    }));
    assert_eq!(count(&s), 2);
    assert_eq!(s.group_admin().info(&conv()).unwrap().blocked.len(), 2);
    s.apply(ev(AdminEvent::Unblocked {
        conv: conv(),
        users: vec![u("m1")],
    }));
    assert_eq!(s.group_admin().info(&conv()).unwrap().blocked.len(), 1);
    assert!(!s.group_admin().info(&conv()).unwrap().removed);
}

#[test]
fn being_removed_is_remembered() {
    let mut s = state("me");
    s.apply(ClientEvent::GroupAdmin(AdminEvent::MembersRemoved {
        conv: conv(),
        users: vec![u("me")],
        blocked: false,
    }));
    assert!(s.group_admin().info(&conv()).unwrap().removed);
    assert!(
        s.conversation(&conv()).is_some(),
        "the chat stays, read-only"
    );
}

#[test]
fn joins_add_to_the_roster_once() {
    let mut s = state("o");
    let joined = |users: &[&str]| {
        ClientEvent::GroupAdmin(AdminEvent::MembersJoined {
            conv: conv(),
            users: users.iter().map(|i| u(i)).collect(),
            profiles: vec![Profile {
                user_id: u("n1"),
                display_name: "Nam".into(),
                avatar_url: None,
            }],
        })
    };
    s.apply(joined(&["n1", "m1"]));
    assert_eq!(count(&s), 6, "m1 was a member already");
    assert!(roster(&s).members.contains(&u("n1")));
    assert_eq!(s.display_name(&u("n1")), "Nam");
    s.apply(joined(&["n1"]));
    assert_eq!(count(&s), 6);
}

#[test]
fn settings_link_and_requests_follow_the_controls() {
    let mut s = state("o");
    let ev = |e| ClientEvent::GroupAdmin(e);
    s.apply(ev(AdminEvent::SettingsChanged {
        conv: conv(),
        settings: GroupSettings {
            lock_send_msg: true,
            ..GroupSettings::default()
        },
    }));
    assert!(s.group_settings(&conv()).lock_send_msg);
    s.apply(ev(AdminEvent::LinkChanged {
        conv: conv(),
        link: GroupLink {
            enabled: true,
            url: Some("https://zalo.me/g/new".into()),
            expires: None,
        },
    }));
    s.apply(ev(AdminEvent::LinkChanged {
        conv: conv(),
        link: GroupLink::default(),
    }));
    assert!(
        !s.group_admin()
            .info(&conv())
            .unwrap()
            .link
            .as_ref()
            .unwrap()
            .enabled
    );
    let request = |id: &str, name: &str| JoinRequest {
        user: u(id),
        name: name.into(),
        avatar_url: None,
    };
    s.apply(ev(AdminEvent::JoinRequested {
        conv: conv(),
        requests: vec![request("p1", ""), request("p2", "Phúc")],
    }));
    s.apply(ev(AdminEvent::JoinRequested {
        conv: conv(),
        requests: vec![request("p1", "Phương")],
    }));
    let pending = &s.group_admin().info(&conv()).unwrap().pending;
    assert_eq!(pending.len(), 2, "no duplicates");
    assert_eq!(pending[0].name, "Phương", "a name fills a blank");
    s.apply(ev(AdminEvent::RequestsReviewed {
        conv: conv(),
        users: vec![u("p1")],
        approve: true,
    }));
    assert_eq!(s.group_admin().info(&conv()).unwrap().pending.len(), 1);
}

#[test]
fn renames_and_avatars_reach_the_chat_list() {
    let mut s = state("o");
    let before = s.conversation(&conv()).unwrap().rev;
    s.apply(ClientEvent::GroupAdmin(AdminEvent::Renamed {
        conv: conv(),
        name: "Đội mới".into(),
    }));
    s.apply(ClientEvent::GroupAdmin(AdminEvent::AvatarChanged {
        conv: conv(),
        url: Some("https://cdn/a.jpg".into()),
    }));
    let c = s.conversation(&conv()).unwrap();
    assert_eq!(c.name, "Đội mới");
    assert_eq!(c.avatar_url.as_deref(), Some("https://cdn/a.jpg"));
    assert!(c.rev > before);
}

#[test]
fn leaving_removes_the_chat_and_a_disband_marks_it() {
    let mut s = state("me");
    s.apply(ClientEvent::GroupAdmin(AdminEvent::Disbanded {
        conv: conv(),
    }));
    assert!(s.group_admin().info(&conv()).unwrap().disbanded);
    assert!(
        s.conversation(&conv()).is_some(),
        "the chat stays with its line"
    );
    s.apply(ClientEvent::GroupAdmin(AdminEvent::Left { conv: conv() }));
    assert!(s.conversation(&conv()).is_none());
    assert!(s.group_admin().info(&conv()).is_none());
    assert!(s.chat_list(ChatTab::Focused).is_empty());
}

#[test]
fn join_by_link_and_failures_are_kept_until_taken() {
    let mut s = state("me");
    let ev = |e| ClientEvent::GroupAdmin(e);
    s.apply(ev(AdminEvent::LinkPreviewed(LinkPreview {
        link: "https://zalo.me/g/x".into(),
        name: "Nhóm lạ".into(),
        members: 12,
        ..LinkPreview::default()
    })));
    assert_eq!(s.group_admin().join_preview().unwrap().members, 12);
    s.apply(ev(AdminEvent::Joined {
        link: "https://zalo.me/g/x".into(),
        outcome: JoinOutcome::Waiting,
    }));
    assert!(s.group_admin().join_preview().is_none());
    assert_eq!(
        s.group_admin().join_outcome().map(|o| o.1),
        Some(JoinOutcome::Waiting)
    );
    s.apply(ev(AdminEvent::Failed(AdminFailure {
        conv: Some(conv()),
        what: AdminWhat::Settings,
        reason: "boom".into(),
    })));
    let f = s.take_admin_failure();
    assert_eq!(
        f.map(|f| (f.what, f.reason)),
        Some((AdminWhat::Settings, "boom".into()))
    );
    assert!(s.take_admin_failure().is_none());
}

#[test]
fn link_parsing() {
    for ok in [
        "https://zalo.me/g/abcxyz",
        "  http://zalo.me/g/abcxyz/ ",
        "zalo.me/g/abcxyz?x=1",
        "https://www.zalo.me/g/abcxyz#top",
    ] {
        assert_eq!(
            parse_group_link(ok).as_deref(),
            Some("https://zalo.me/g/abcxyz"),
            "{ok}"
        );
    }
    for bad in [
        "",
        "https://zalo.me/",
        "https://example.com/g/abc",
        "zalo.me/g/",
        "zalo.me/g/a b",
    ] {
        assert_eq!(parse_group_link(bad), None, "{bad}");
    }
}

#[test]
fn admins_delete_others_messages_by_rank_and_age() {
    let received = |s: &mut State, id: &str, sender: &str| {
        s.apply(ClientEvent::MessageReceived {
            conv: conv(),
            message: IncomingMessage {
                server_id: MsgId::new(id),
                local_id: None,
                sender: u(sender),
                ts: Timestamp(10_000),
                body: MessageBody::Text("x".into()),
                reactions: Reactions::default(),
            },
        });
        s.messages(&conv())
            .and_then(|w| w.by_server_id(&MsgId::new(id)))
            .map(|m| m.uid)
            .unwrap()
    };
    for (me, allowed) in [
        ("o", [true, true]),
        ("d", [true, false]),
        ("m2", [false, false]),
    ] {
        let mut s = state(me);
        let by_member = received(&mut s, "1", "m1");
        let by_owner_or_deputy = received(&mut s, "2", if me == "o" { "d" } else { "o" });
        let can = |s: &State, uid| s.can_delete_for_all(&conv(), uid, 11_000);
        assert_eq!(
            [can(&s, by_member), can(&s, by_owner_or_deputy)],
            allowed,
            "{me}"
        );
        assert!(!s.can_delete_for_all(&conv(), by_member, 10_000 + 1_800_000));
        let command = s.delete_for_all(&conv(), by_member, 11_000);
        assert_eq!(
            command,
            allowed[0].then(|| Command::DeleteMessage {
                conv: conv(),
                msg: MsgId::new("1"),
                only_me: false,
            })
        );
    }
}

#[test]
fn a_community_that_hides_its_members_keeps_calls_for_admins() {
    for (me, restricted) in [("m1", true), ("d", false), ("o", false)] {
        let mut s = state(me);
        s.apply(ClientEvent::GroupAdmin(crate::AdminEvent::Community {
            conv: conv(),
            community: true,
        }));
        s.apply(ClientEvent::GroupAdmin(
            crate::AdminEvent::SettingsChanged {
                conv: conv(),
                settings: crate::group_admin::GroupSettings {
                    lock_view_member: true,
                    ..Default::default()
                },
            },
        ));
        assert_eq!(s.community_restricted(&conv()), restricted, "{me}");
        // A restricted member rings the owner and the deputy, nobody else.
        let Some(Command::Call(crate::CallCommand::StartGroupCall { invitees, .. })) =
            s.start_group_call(&conv(), false)
        else {
            panic!("{me}: no call");
        };
        if restricted {
            let mut invitees: Vec<&str> = invitees.iter().map(crate::UserId::as_str).collect();
            invitees.sort_unstable();
            assert_eq!(invitees, ["d", "o"]);
        }
    }
}

/// "Ring again": a few times at most, not after a block, and in a community with a hidden member
/// list only the owner and the deputies.
#[test]
fn ringing_again_is_limited() {
    use crate::{CallMember, CallMemberOutcome as O, CallMemberState as S, CallUpdate};
    let failed = |uid: u32, user: &str, why| CallMember {
        uid,
        user: Some(UserId::new(user)),
        name: user.into(),
        avatar_url: None,
        state: S::Failed(why),
        muted: false,
        camera_on: false,
        speaking: false,
    };
    let members = || {
        vec![
            failed(1, "d", O::Declined),
            failed(2, "m2", O::Declined),
            failed(3, "o", O::Blocked),
        ]
    };
    for restricted in [false, true] {
        let mut s = state("m1");
        if restricted {
            s.apply(ClientEvent::GroupAdmin(crate::AdminEvent::Community {
                conv: conv(),
                community: true,
            }));
            s.apply(ClientEvent::GroupAdmin(
                crate::AdminEvent::SettingsChanged {
                    conv: conv(),
                    settings: crate::group_admin::GroupSettings {
                        lock_view_member: true,
                        ..Default::default()
                    },
                },
            ));
        }
        s.apply(ClientEvent::CallUpdate(CallUpdate::GroupStarted {
            call_id: 70,
            conv: conv(),
            title: "g".into(),
            video: false,
        }));
        let list = || {
            ClientEvent::CallUpdate(CallUpdate::Members {
                call_id: 70,
                members: members(),
            })
        };
        s.apply(list());
        s.apply(ClientEvent::CallPhase {
            call_id: 70,
            phase: crate::CallPhase::Connected,
            at: crate::Timestamp(1),
        });
        let (d, m2, o) = (UserId::new("d"), UserId::new("m2"), UserId::new("o"));
        assert!(s.can_ring_again(&d));
        assert_eq!(s.can_ring_again(&m2), !restricted);
        assert!(!s.can_ring_again(&o), "they blocked us");
        assert_eq!(
            s.invite_to_group_call(std::slice::from_ref(&m2)).is_some(),
            !restricted,
            "nobody else is rung"
        );
        for _ in 0..3 {
            s.apply(list());
            assert!(s.invite_to_group_call(std::slice::from_ref(&d)).is_some());
        }
        s.apply(list());
        assert!(!s.can_ring_again(&d));
        assert!(s.invite_to_group_call(std::slice::from_ref(&d)).is_none());
    }
}
