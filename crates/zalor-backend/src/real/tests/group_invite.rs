//! Finding people by phone number and adding one person to several groups
//! (docs/re/group-admin.md §8).

use zalo_client::api::contacts::FindUser;
use zalo_client::api::group_admin::AnalyzeGroup;
use zalo_client::api::group_invite::InviteMulti;
use zalo_client::api::message_actions::InviteMembers;
use zalo_client::http::Method;
use zalor_model::group_invite::{InviteProblem, ReportLine};
use zalor_model::{AdminCommand, AdminEvent, GroupMembers};

use super::*;

#[test]
fn a_phone_lookup_finds_people_and_their_invitation_says_phone() {
    let (mut h, _conn) = restored();
    h.http.push_ok(
        &url::<FindUser>(),
        200,
        &encrypted(&json!({"uid": "u8", "display_name": "Tám"})),
    );
    h.http
        .push_ok(&url::<FindUser>(), 200, &encrypted(&json!({})));
    let command = h
        .state
        .find_phones(vec!["0912345678".into(), "0987654321".into()])
        .unwrap();
    h.send(command);
    h.run_until("the lookup", |s, _| s.invites().lookup.is_some());
    let lookup = h.state.invites().lookup.clone().unwrap();
    assert_eq!(lookup.found, [UserId::new("u8")]);
    assert_eq!(lookup.missing, ["0987654321"]);
    assert_eq!(
        h.state.profile(&UserId::new("u8")).unwrap().display_name,
        "Tám"
    );
    let asked = h.requests_to(&url::<FindUser>(), 2);
    assert_eq!(params(&asked[0])["phone"], "84912345678");

    h.http.push_ok(
        &url::<InviteMembers>(),
        200,
        &encrypted(&json!({"error_data": {}})),
    );
    let add = h
        .state
        .add_members(&g1(), &[UserId::new("u8"), UserId::new("u3")])
        .unwrap();
    h.send(add);
    let sent = h.requests_to(&url::<InviteMembers>(), 1);
    assert_eq!(params(&sent[0])["memberTypes"], json!([85, -1]));
}

#[test]
fn adding_to_several_groups_reports_each_refusal() {
    let (mut h, _conn) = restored();
    h.http.push_ok(
        &url::<InviteMulti>(),
        200,
        &encrypted(&json!({"grid_message_map": {"g1": {"error_code": 178}}})),
    );
    let command = h.state.add_to_groups(&UserId::new("u8"), &[g1()]).unwrap();
    h.send(command);
    let sent = h.requests_to(&url::<InviteMulti>(), 1);
    assert_eq!(sent[0].method, Method::Get);
    let p = params(&sent[0]);
    assert_eq!(p["grids"], json!(["g1"]));
    assert_eq!(p["member"], "u8");
    assert_eq!(p["memberType"], -1);
    assert_eq!(p["srcInteraction"], 0);
    h.run_until("the report", |s, _| s.invites().report.is_some());
    assert_eq!(
        h.state.invites().report.clone().unwrap().lines,
        [ReportLine::Group(g1(), InviteProblem::AlreadyMember)]
    );
}

#[test]
fn the_community_analyzer_reads_the_days() {
    let (mut h, _conn) = restored();
    h.state.apply(ClientEvent::GroupMembersLoaded {
        conv: g1(),
        members: GroupMembers {
            members: vec![UserId::new(UID)],
            admins: vec![],
            owner: Some(UserId::new(UID)),
        },
        profiles: vec![],
    });
    // Not a community: the command does not leave.
    assert!(
        h.state
            .admin_command(AdminCommand::Analyze { conv: g1() })
            .is_none()
    );
    h.state
        .apply(ClientEvent::GroupAdmin(AdminEvent::Community {
            conv: g1(),
            community: true,
        }));
    let answer = json!({"data": [{"time": 1_797_786_000_000_i64, "totalmsg": 7,
                                  "useractive": "2", "userleft": 1}]})
    .to_string();
    h.http
        .push_ok(&url::<AnalyzeGroup>(), 200, &encrypted(&json!(answer)));
    let command = h
        .state
        .admin_command(AdminCommand::Analyze { conv: g1() })
        .unwrap();
    h.send(command);
    let sent = h.requests_to(&url::<AnalyzeGroup>(), 1);
    assert_eq!(params(&sent[0])["grid"], "g1");
    h.run_until("the figures", |s, _| {
        s.group_admin()
            .info(&g1())
            .is_some_and(|i| i.stats.is_some())
    });
    let days = h
        .state
        .group_admin()
        .info(&g1())
        .unwrap()
        .stats
        .clone()
        .unwrap();
    assert_eq!(
        (days[0].total, days[0].active_users, days[0].left_users),
        (7, 2, 1)
    );
}
