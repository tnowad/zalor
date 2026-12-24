//! Group calls.

use super::*;

// ---- screen sharing in group calls (`docs/re/calls.md` §9.8, §10.5 "Screen") ----------------

pub(super) fn screen_source() -> zalor_model::ScreenSource {
    zalor_model::ScreenSource::Monitor {
        id: 1,
        name: "Screen 1".into(),
    }
}

pub(super) fn sharing_event(on: bool) -> impl Fn(&ClientEvent) -> bool {
    move |e| {
        matches!(
            e,
            ClientEvent::CallUpdate(zalor_model::CallUpdate::Sharing { on: o, .. }) if *o == on
        )
    }
}

impl Rig {
    /// Dials a group call with video and waits until its media is up and the camera previews.
    pub(super) async fn group_call(&mut self) -> u32 {
        self.inputs
            .send(CallInput::Group(GroupInput::Dial {
                conv: ConvId::new("g:5"),
                info: GroupInfo {
                    group_id: "5".into(),
                    name: "Team".into(),
                    avatar: String::new(),
                    max_users: 8,
                },
                invitees: vec![Invitee {
                    zalo_id: "100".into(),
                    name: "An".into(),
                    avatar: String::new(),
                }],
                video: true,
            }))
            .unwrap();
        // 12434 goes out once the SFU took our InitZRTP.
        assert!(wait_for(self, 10, |r| r.signals.ids().contains(&12434)).await);
        let feed = self.feed.clone();
        assert!(
            wait_for(self, 10, |_| feed.latest(VideoSource::Local).1.is_some()).await,
            "the camera previews"
        );
        let sent = self.signals.sent();
        let first = sent.iter().find(|(id, _)| *id == 12433).unwrap();
        let call_id = u32::try_from(first.1["callId"].as_u64().unwrap()).unwrap();
        // The member answers, so leaving is a real hang-up (12438), not a cancel.
        self.inputs
            .send(CallInput::Control {
                act: "group_answer".into(),
                data: json!({"id": call_id, "userId": PEER_UID}),
                ts: None,
            })
            .unwrap();
        call_id
    }

    /// The 12044 requests so far (`status`, `data`).
    pub(super) fn shares(&self) -> Vec<(i64, String)> {
        self.signals
            .sent()
            .into_iter()
            .filter(|(id, _)| *id == 12044)
            .map(|(_, p)| {
                (
                    p["status"].as_i64().unwrap(),
                    p["data"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    }

    /// The width of our local picture, when there is one.
    pub(super) fn local_width(&self) -> Option<u32> {
        self.feed.latest(VideoSource::Local).1.map(|p| p.width)
    }
}

/// 12044 names a share UID: a second peer (own socket, share `InitZRTP`, `ZaviPing`) carries the
/// screen under that SSRC while the camera goes on on the main peer; stopping sends status 0
/// with the share UID and `EndCall` on the share peer, and brings the camera preview back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn group_screen_share_opens_a_share_peer_next_to_the_camera() {
    let mut rig = Rig::new().await;
    let call_id = rig.group_call().await;
    let main = rig.sfu.main_peer().expect("the call joined the SFU");
    assert_ne!(rig.local_width(), Some(320), "the camera, not a screen");

    rig.inputs
        .send(CallInput::ShareScreen(Some(screen_source())))
        .unwrap();
    rig.until(sharing_event(true)).await;
    assert!(wait_for(&mut rig, 5, |r| !r.shares().is_empty()).await);
    let sent = rig.signals.sent();
    let ask = sent.iter().find(|(id, _)| *id == 12044).unwrap();
    assert_eq!(ask.1["status"], 1);
    assert_eq!(ask.1["userId"], MY_UID);
    assert_eq!(ask.1["hostCall"], MY_UID);
    assert_eq!(ask.1["callId"], call_id);
    assert_eq!(ask.1["data"], "{\"shareScreenId\":0}\n");

    // The share peer: its own socket, the share InitZRTP under the share UID, then ZaviPing
    // and the screen's video under the share SSRC.
    let sfu = rig.sfu.clone();
    assert!(wait_for(&mut rig, 10, |_| sfu.share_peer().is_some()).await);
    let share = sfu.share_peer().unwrap();
    assert_ne!(share, main, "a socket of its own");
    assert!(sfu.seen().contains(&Seen::Init {
        from: share,
        uid: SHARE_ID,
        share: true
    }));
    assert!(wait_for(&mut rig, 10, |_| sfu.video(share, SHARE_ID) > 3).await);
    assert!(sfu.seen().contains(&Seen::Ping {
        from: share,
        uid: SHARE_ID
    }));
    // The screen is what we see of ourselves, and the camera goes on, on the main peer.
    let feed = rig.feed.clone();
    assert!(
        wait_for(&mut rig, 10, |_| feed
            .latest(VideoSource::Local)
            .1
            .is_some_and(|p| p.width == 320))
        .await
    );
    let camera = sfu.video(main, MY_UID);
    assert!(
        wait_for(&mut rig, 10, |_| sfu.video(main, MY_UID) > camera + 5).await,
        "the camera keeps its own stream"
    );
    // Nothing of the screen on the main peer, nothing of the camera on the share peer.
    assert!(!sfu.seen().iter().any(|s| matches!(s,
            Seen::Video { from, ssrc } if (*from == main && *ssrc == SHARE_ID)
                || (*from == share && *ssrc == MY_UID))));

    // Stop: 12044 status 0 naming the share UID, EndCall on the share peer, the camera preview.
    rig.inputs.send(CallInput::ShareScreen(None)).unwrap();
    rig.until(sharing_event(false)).await;
    assert!(wait_for(&mut rig, 5, |r| r.shares().len() == 2).await);
    assert_eq!(
        rig.shares()[1],
        (0, format!("{{\"shareScreenId\":{SHARE_ID}}}\n"))
    );
    assert!(
        wait_for(&mut rig, 5, |_| sfu.seen().contains(&Seen::EndCall {
            from: share,
            uid: SHARE_ID
        }))
        .await
    );
    let feed = rig.feed.clone();
    assert!(
        wait_for(&mut rig, 10, |_| feed
            .latest(VideoSource::Local)
            .1
            .is_some_and(|p| p.width != 320))
        .await,
        "the camera preview is back"
    );
    // The share peer is quiet for good.
    let after = sfu.video(share, SHARE_ID);
    wait_for(&mut rig, 1, |_| false).await;
    assert_eq!(sfu.video(share, SHARE_ID), after);

    // Sharing again opens a new peer; hanging up while sharing stops it first.
    rig.inputs
        .send(CallInput::ShareScreen(Some(screen_source())))
        .unwrap();
    assert!(wait_for(&mut rig, 5, |r| r.shares().len() == 3).await);
    let sfu2 = rig.sfu.clone();
    assert!(
        wait_for(&mut rig, 10, |_| {
            sfu2.seen()
                .iter()
                .filter(|s| matches!(s, Seen::Init { share: true, .. }))
                .count()
                == 2
        })
        .await
    );
    rig.inputs.send(CallInput::HangUp).unwrap();
    rig.until(is_ended).await;
    assert!(wait_for(&mut rig, 5, |r| r.shares().len() == 4).await);
    let ids = rig.signals.ids();
    let stop = ids.iter().rposition(|i| *i == 12044).unwrap();
    let end = ids.iter().position(|i| *i == 12438).unwrap();
    assert!(
        stop < end,
        "the share is stopped before the call ends: {ids:?}"
    );
}

/// 12044 fails or names no `shareScreenId`: no share peer is opened and the screen replaces the
/// camera on our own stream, as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn group_screen_share_without_a_share_id_goes_on_the_camera_stream() {
    for answer in [json!({}), json!({"data": "{\"shareScreenId\":0}\n"})] {
        let mut rig = Rig::new().await;
        *rig.signals.share_answer.lock().unwrap() = answer;
        rig.group_call().await;
        let main = rig.sfu.main_peer().unwrap();
        rig.inputs
            .send(CallInput::ShareScreen(Some(screen_source())))
            .unwrap();
        rig.until(sharing_event(true)).await;
        assert!(wait_for(&mut rig, 5, |r| r.shares().len() == 1).await);
        let feed = rig.feed.clone();
        assert!(
            wait_for(&mut rig, 10, |_| feed
                .latest(VideoSource::Local)
                .1
                .is_some_and(|p| p.width == 320))
            .await,
            "the screen is previewed"
        );
        // The screen's frames go up on the main peer, under our own SSRC.
        let sfu = rig.sfu.clone();
        let before = sfu.video(main, MY_UID);
        assert!(wait_for(&mut rig, 10, |_| sfu.video(main, MY_UID) > before + 5).await);
        assert!(sfu.share_peer().is_none(), "no share peer was opened");
        // Stopping has nothing to tell the server (12044 never named a share), and the camera
        // is back.
        rig.inputs.send(CallInput::ShareScreen(None)).unwrap();
        rig.until(sharing_event(false)).await;
        let feed = rig.feed.clone();
        assert!(
            wait_for(&mut rig, 10, |_| feed
                .latest(VideoSource::Local)
                .1
                .is_some_and(|p| p.width != 320))
            .await
        );
        wait_for(&mut rig, 1, |_| false).await;
        assert_eq!(rig.shares().len(), 1);
        rig.inputs.send(CallInput::HangUp).unwrap();
        rig.until(is_ended).await;
    }
}

/// The SFU refuses the share peer: 12044 is stopped (it did name a share) and the screen goes on
/// the camera stream.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn group_screen_share_falls_back_when_the_sfu_refuses_the_share_peer() {
    let mut rig = Rig::new().await;
    rig.sfu.refuse_share.store(true, Ordering::Relaxed);
    rig.group_call().await;
    let main = rig.sfu.main_peer().unwrap();
    rig.inputs
        .send(CallInput::ShareScreen(Some(screen_source())))
        .unwrap();
    rig.until(sharing_event(true)).await;
    let sfu = rig.sfu.clone();
    assert!(wait_for(&mut rig, 10, |_| sfu.share_peer().is_some()).await);
    // Told the server the share is over, since we do not use the peer it named.
    assert!(wait_for(&mut rig, 5, |r| r.shares().len() == 2).await);
    assert_eq!(
        rig.shares()[1],
        (0, format!("{{\"shareScreenId\":{SHARE_ID}}}\n"))
    );
    let before = sfu.video(main, MY_UID);
    assert!(wait_for(&mut rig, 10, |_| sfu.video(main, MY_UID) > before + 5).await);
    let share = sfu.share_peer().unwrap();
    assert_eq!(sfu.video(share, SHARE_ID), 0, "nothing on the refused peer");
    rig.inputs.send(CallInput::ShareScreen(None)).unwrap();
    rig.until(sharing_event(false)).await;
    wait_for(&mut rig, 1, |_| false).await;
    assert_eq!(rig.shares().len(), 2, "no second stop");
    rig.inputs.send(CallInput::HangUp).unwrap();
    rig.until(is_ended).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn members_added_to_a_group_call_are_rung_with_12435() {
    let mut rig = Rig::new().await;
    let call_id = rig.group_call().await;
    rig.inputs
        .send(CallInput::Group(GroupInput::Invite {
            invitees: vec![UserId::new("900")],
        }))
        .unwrap();
    assert!(wait_for(&mut rig, 5, |r| r.signals.ids().contains(&12435)).await);
    let sent = rig.signals.sent();
    let add = sent.iter().find(|(id, _)| *id == 12435).unwrap();
    assert_eq!(add.1["callId"], call_id);
    assert_eq!(add.1["partners"], "[\"900\"]\n");
}

/// An invitation the queue delivers again after a restart does not ring.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_group_invitation_does_not_ring() {
    use zalo_call::group::{GroupCallSetting, GroupControl, GroupInvite};
    use zalo_call::signal::RelayServer;
    let mut rig = Rig::new().await;
    let invite = |call_id: u32, age_ms: i64| {
        let (act, data) = GroupControl::Request(Box::new(GroupInvite {
            call_id,
            host_call: 111,
            group_id: "5".into(),
            receiver_uid: 222,
            kind: CallKind::Voice,
            setting: GroupCallSetting {
                servers: vec![RelayServer {
                    rtp_addr: "127.0.0.1:9".into(),
                    rtcp_addr: "127.0.0.1:9".into(),
                    rtp_ipv6: String::new(),
                    rtcp_ipv6: String::new(),
                }],
                session: "S".repeat(40),
                zrtc_config: json!({}),
            },
            members: Vec::new(),
            ping_interval_ms: None,
            group_name: "Team".into(),
            group_avatar: String::new(),
            inviter_name: "Host".into(),
        }))
        .to_act_data();
        CallInput::Control {
            act,
            data,
            ts: Some(wall_ms() - age_ms),
        }
    };
    rig.inputs.send(invite(1_500_000_001, 120_000)).unwrap();
    rig.inputs.send(invite(1_500_000_002, 0)).unwrap();
    let incoming = |e: &ClientEvent| match e {
        ClientEvent::CallUpdate(zalor_model::CallUpdate::GroupIncoming { call_id, .. }) => {
            Some(*call_id)
        }
        _ => None,
    };
    let seen = rig.until(|e| incoming(e).is_some()).await;
    let rung: Vec<u32> = seen.iter().filter_map(incoming).collect();
    assert_eq!(rung, [1_500_000_002]);
}

/// The wall clock in milliseconds, as the call task reads it.
fn wall_ms() -> i64 {
    super::super::wall_ms()
}
