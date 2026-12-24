//! The activities choice of friend requests, and the earlier profile pictures.

use zalo_client::api::contacts::{BlockFeed, SendFriendRequest};
use zalo_client::api::profile_media::{ListAvatarHistory, ReuseAvatar};

use super::*;

#[test]
fn an_unticked_box_hides_the_activities_after_the_request() {
    let (mut h, _conn) = restored();
    let who = UserId::new("u8");
    h.http
        .push_ok(&url::<SendFriendRequest>(), 200, &encrypted(&json!({})));
    h.http
        .push_ok(&url::<BlockFeed>(), 200, &encrypted(&json!({})));
    h.state.set_hide_activities_from(&who, true);
    let command = h.state.send_friend_request(&who, "hi").unwrap();
    h.send(command);
    let block = h.requests_to(&url::<BlockFeed>(), 1);
    assert_eq!(params(&block[0])["fid"], "u8");
    assert_eq!(params(&block[0])["isBlockFeed"], 1);
    h.run_until("the diary mark", |s, _| s.contacts().is_feed_blocked(&who));
}

#[test]
fn earlier_pictures_page_and_one_is_reused() {
    let (mut h, _conn) = restored();
    h.http.push_ok(
        &url::<ListAvatarHistory>(),
        200,
        &encrypted(&json!({"albumId": "3", "hasMore": 1, "nextPhotoId": "20",
            "photos": [{"photoId": "21", "thumbnail": "t", "url": "u"}]})),
    );
    h.http.push_ok(
        &url::<ListAvatarHistory>(),
        200,
        &encrypted(
            &json!({"albumId": "3", "hasMore": 0, "photos": [{"photoId": "19", "url": "v"}]}),
        ),
    );
    let first = h.state.load_avatar_history(true).unwrap();
    h.send(first);
    h.run_until("the first page", |s, _| {
        s.my_profile().avatar_history().loaded
    });
    let more = h.state.load_avatar_history(false).unwrap();
    h.send(more);
    h.run_until("the second page", |s, _| {
        s.my_profile().avatar_history().photos.len() == 2
    });
    assert!(
        h.state.load_avatar_history(false).is_none(),
        "no third page"
    );
    let asked = h.requests_to(&url::<ListAvatarHistory>(), 2);
    let second = params(&asked[1]);
    assert_eq!(second["page"], 1);
    assert_eq!(second["albumId"], "3");
    assert_eq!(second["photoId"], "20");

    h.http
        .push_ok(&url::<ReuseAvatar>(), 200, &encrypted(&json!({})));
    let reuse = h.state.reuse_avatar("19".into());
    h.send(reuse);
    let sent = h.requests_to(&url::<ReuseAvatar>(), 1);
    assert_eq!(params(&sent[0])["photoId"], "19");
    assert_eq!(params(&sent[0])["isPostSocial"], 0);
}
