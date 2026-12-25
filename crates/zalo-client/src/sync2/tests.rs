//! Sync V2 orchestration against a fake phone: the 590 bodies are read back, the phone side of
//! the crypto is zalo-sync's own (`create_metadata_cipher`, `encrypt_message`), batch files are
//! framed and served from memory, and controls go through the realtime crate's parser.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::time::Duration;

use base64::Engine as _;
use rand_core::OsRng;
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use zalo_realtime::event::control_kind;
use zalo_realtime::{ControlKind, RequestError, Sync2Control};
use zalo_sync::chunks::SyncDeviceStatus;
use zalo_sync::history::{
    self, ConvType, Conversation, ConversationChunk, MessageChunk, MetaData, Partition,
};
use zalo_sync::keys::{KeyPair, PublicKey};
use zalo_sync::sync::{create_metadata_cipher, encrypt_message};

use super::*;
use crate::testing::TempDir;

const SELF_UID: &str = "100";
const SELF_GID: &str = "GSELF";
const PEER_GID: &str = "GPEER";
const PEER_UID: &str = "200";
const GROUP_GID: &str = "GGROUP";
const GROUP_ID: &str = "300";

fn b64(s: &str) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD.decode(s).unwrap()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    /// Prompt (3), confirm (4), message batch before the metadata batch.
    Happy,
    /// The phone rejects (6).
    Reject,
    /// Nothing comes back.
    Silent,
    /// The 590 answer carries `err 211`.
    NotSupported,
    /// Idle (2) first, then confirmed after the wake-up.
    IdleThenConfirm,
    /// Message requests: one partition fails on the phone (err 502).
    PartialFailure,
    /// The metadata batch fails, so the message batch cannot be opened.
    NoMetadata,
}

struct FakePhone {
    key: KeyPair,
    tx: mpsc::UnboundedSender<Sync2Control>,
    mode: Mode,
    requests: Mutex<Vec<(u16, Value)>>,
    files: Mutex<HashMap<String, Vec<u8>>>,
    ids: BTreeMap<String, String>,
}

fn control(act: &str, data: &Value) -> Sync2Control {
    match control_kind("transfer_sync2", act, data) {
        ControlKind::TransferSync2(c) => c,
        other => panic!("not a sync control: {other:?}"),
    }
}

fn frame(chunks: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    for c in chunks {
        out.extend((c.len() as u32).to_le_bytes());
        out.extend(c);
    }
    out
}

fn text(sender: &str, client_id: u64, global_id: i64, ts: u64, content: &str) -> history::Message {
    history::Message {
        sender_id: sender.into(),
        client_id,
        msg_status: 3,
        msg_type: 1,
        timestamp: ts,
        global_id,
        content: content.into(),
        meta: None,
    }
}

impl FakePhone {
    fn new(mode: Mode) -> (Self, mpsc::UnboundedReceiver<Sync2Control>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let ids = [
            (SELF_GID, SELF_UID),
            (PEER_GID, PEER_UID),
            (GROUP_GID, GROUP_ID),
        ]
        .into_iter()
        .map(|(a, b)| (a.to_owned(), b.to_owned()))
        .collect();
        (
            Self {
                key: KeyPair::generate(&mut OsRng),
                tx,
                mode,
                requests: Mutex::new(Vec::new()),
                files: Mutex::new(HashMap::new()),
                ids,
            },
            rx,
        )
    }

    fn sent(&self, cmd: u16) -> Vec<Value> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(c, _)| *c == cmd)
            .map(|(_, b)| b.clone())
            .collect()
    }

    fn push(&self, act: &str, data: &Value) {
        self.tx.send(control(act, data)).unwrap();
    }

    fn status(&self, sync_id: &str, status: i64) {
        self.push(
            "transfer_status",
            &json!({"syncId": sync_id, "fromDevice": 0, "status": status}),
        );
    }

    /// The payload of a request: the conversation list or the queried partitions' messages.
    fn payload(&self, body: &Value) -> (Vec<u8>, Vec<String>) {
        let req = &body["req"];
        if req["type"] == "conversation" {
            let chunk = ConversationChunk {
                platform: 1,
                conversations: vec![
                    Conversation {
                        conv_id: PEER_GID.into(),
                        conv_type: ConvType::OneOne as i32,
                        responded_by_me: true,
                        last_ts: 2_000,
                        last_global_id: 12,
                        last_client_id: 2,
                    },
                    Conversation {
                        conv_id: GROUP_GID.into(),
                        conv_type: ConvType::Group as i32,
                        responded_by_me: false,
                        last_ts: 3_000,
                        last_global_id: 21,
                        last_client_id: 3,
                    },
                ],
            };
            return (history::encode_chunk(&chunk), vec![String::new()]);
        }
        let partitions: Vec<String> = req["queries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|q| q["partition"].as_str().unwrap().to_owned())
            .collect();
        let mut chunk = MessageChunk {
            platform: 1,
            partitions: Vec::new(),
        };
        for p in &partitions {
            if self.mode == Mode::PartialFailure && p.starts_with("group/") {
                continue;
            }
            let messages = if p.starts_with("oneone/") {
                vec![
                    text(PEER_GID, 1, 11, 1_000, "chào"),
                    text(SELF_GID, 2, 12, 2_000, "hi"),
                    // A duplicate of the first, as a re-sent batch would carry.
                    text(PEER_GID, 1, 11, 1_000, "chào"),
                ]
            } else {
                let mut photo = text(PEER_GID, 3, 21, 3_000, "");
                photo.msg_type = 3;
                photo.meta = Some(MetaData {
                    attachs: vec![history::Attach {
                        title: "ảnh".into(),
                        href: "https://f.test/p.jpg".into(),
                        ..history::Attach::default()
                    }],
                    mentions: vec![history::Mention {
                        uid: SELF_GID.into(),
                        pos: 0,
                        len: 2,
                        r#type: 0,
                    }],
                    ..MetaData::default()
                });
                vec![photo, text("GUNKNOWN", 4, 0, 2_500, "no global id")]
            };
            chunk.partitions.push(Partition {
                id: p.clone(),
                messages,
            });
        }
        (history::encode_chunk(&chunk), partitions)
    }

    /// Encrypts the payload to the requester and announces the files.
    fn answer(&self, body: &Value) {
        let sync_id = body["syncId"].as_str().unwrap();
        let ik = PublicKey::from_bytes(&b64(body["ik"].as_str().unwrap())).unwrap();
        let ek = PublicKey::from_bytes(&b64(body["ek"].as_str().unwrap())).unwrap();
        let (payload, partitions) = self.payload(body);
        let meta = create_metadata_cipher(&mut OsRng, &[], &self.key, &ik, &ek);
        let message = encrypt_message(&mut OsRng, &meta.session, &payload);
        let url =
            |idx: u32| format!("https://transfersync.test/api/{sync_id}/{idx}/download?sig=s");
        self.files
            .lock()
            .unwrap()
            .insert(url(0), frame(std::slice::from_ref(&meta.ciphertext)));
        self.files.lock().unwrap().insert(url(1), frame(&[message]));
        let scopes: Vec<Value> = partitions
            .iter()
            .map(|p| json!({"partition": p, "from": 0, "to": 5000}))
            .collect();
        match self.mode {
            Mode::Happy | Mode::PartialFailure | Mode::NoMetadata => {
                self.status(sync_id, 3);
                self.status(sync_id, 4);
            }
            Mode::IdleThenConfirm => self.status(sync_id, 2),
            Mode::Reject => return self.status(sync_id, 6),
            Mode::Silent | Mode::NotSupported => return,
        }
        if self.mode == Mode::IdleThenConfirm {
            // The rest comes after the wake-up (see `request`).
            return;
        }
        self.announce(sync_id, &scopes);
    }

    fn announce(&self, sync_id: &str, scopes: &[Value]) {
        let url =
            |idx: u32| format!("https://transfersync.test/api/{sync_id}/{idx}/download?sig=s");
        let failing = self.mode == Mode::PartialFailure && scopes.len() > 1;
        // Message batch first (arrival order is not guaranteed), then the metadata batch.
        self.push(
            "upload_batch",
            &json!({"syncId": sync_id, "idx": 1, "isLast": u8::from(!failing), "err": 0, "batchType": 1,
                   "msgUrl": url(1), "fromDevice": 0, "scopes": scopes}),
        );
        let meta_err = if self.mode == Mode::NoMetadata {
            102
        } else {
            0
        };
        self.push(
            "upload_batch",
            &json!({"syncId": sync_id, "idx": 0, "isLast": 0, "err": meta_err, "batchType": 2,
                   "msgUrl": url(0), "fromDevice": 0, "scopes": [{"partition": "metadata"}]}),
        );
        if failing {
            self.push(
                "transfer_error",
                &json!({"syncId": sync_id, "idx": 2, "isLast": true, "errorCode": 502,
                       "batchType": 1, "scopes": [{"partition": format!("group/{GROUP_GID}")}]}),
            );
        }
    }
}

impl SyncIo for FakePhone {
    async fn request(
        &self,
        cmd: u16,
        body: Value,
        _timeout: Duration,
    ) -> Result<Value, RequestError> {
        self.requests.lock().unwrap().push((cmd, body.clone()));
        match cmd {
            590 if self.mode == Mode::NotSupported => {
                Ok(json!({"reqId": "r", "err": 211, "ts": 1}))
            }
            590 => {
                self.answer(&body);
                Ok(json!({"reqId": "r", "err": 0, "ts": 1}))
            }
            592 => {
                let sync_id = body["syncId"].as_str().unwrap();
                self.status(sync_id, 1);
                self.status(sync_id, 4);
                let scopes = [json!({"partition": ""})];
                self.announce(sync_id, &scopes);
                Ok(json!({"reqId": "r"}))
            }
            _ => Ok(json!({"reqId": "r", "err": 0, "ts": 1})),
        }
    }

    async fn download(&self, url: &str, _timeout: Duration) -> Result<Vec<u8>, SyncError> {
        self.files
            .lock()
            .unwrap()
            .get(url)
            .cloned()
            .ok_or_else(|| SyncError::Download(format!("no file at {url}")))
    }

    async fn resolve_ids(&self, ids: &[String]) -> Result<BTreeMap<String, String>, SyncError> {
        assert!(ids.len() <= 50);
        Ok(ids
            .iter()
            .filter_map(|g| self.ids.get(g).map(|u| (g.clone(), u.clone())))
            .collect())
    }
}

fn options() -> SyncOptions {
    SyncOptions {
        from_ms: 500,
        device_name: "box".into(),
        temp_key: Some("TEMP".into()),
        download_retry_delay: Duration::ZERO,
        ..SyncOptions::default()
    }
}

async fn run(
    phone: &FakePhone,
    controls: &mut mpsc::UnboundedReceiver<Sync2Control>,
    identity: &mut SyncIdentity,
    options: &SyncOptions,
    cancel: Option<watch::Receiver<bool>>,
) -> (Result<SyncResult, SyncError>, Vec<SyncEvent>) {
    let mut events = Vec::new();
    let result = SyncRun {
        io: phone,
        controls,
        identity,
        options,
        cancel,
    }
    .run(|e| events.push(e))
    .await;
    (result, events)
}

fn reasons(phone: &FakePhone) -> Vec<i64> {
    phone
        .sent(591)
        .iter()
        .map(|b| b["reason"].as_i64().expect("integer reason"))
        .collect()
}

#[tokio::test]
async fn full_run_decrypts_maps_and_disposes() {
    let (phone, mut controls) = FakePhone::new(Mode::Happy);
    let mut identity = SyncIdentity::ephemeral(SELF_UID);
    let (result, events) = run(&phone, &mut controls, &mut identity, &options(), None).await;
    let result = result.unwrap();

    // Requests: conversation list, then one message request for both partitions.
    let sent = phone.sent(590);
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0]["req"]["type"], "conversation");
    assert_eq!(sent[0]["req"]["queries"][0]["partition"], "");
    assert_eq!(sent[0]["req"]["queries"][0]["from"], 500);
    assert_eq!(sent[0]["tempKey"], "TEMP");
    assert_eq!(sent[1]["tempKey"], "");
    assert_eq!(sent[0]["ussidx"], 0);
    assert_eq!(sent[1]["ussidx"], 1);
    assert_eq!(sent[1]["req"]["type"], "message");
    assert_eq!(sent[1]["req"]["priority"], 2);
    assert_eq!(sent[0]["deviceName"], "box");
    assert_eq!(sent[0]["toDevice"], 0);
    // Same identity key on both requests, a fresh ephemeral key per request.
    assert_eq!(sent[0]["ik"], sent[1]["ik"]);
    assert_ne!(sent[0]["ek"], sent[1]["ek"]);
    assert_eq!(b64(sent[0]["ik"].as_str().unwrap()).len(), 33);
    assert_ne!(sent[0]["syncId"], sent[1]["syncId"]);
    assert_eq!(sent[0]["syncId"].as_str().unwrap().len(), 32);
    let queries = sent[1]["req"]["queries"].as_array().unwrap();
    assert_eq!(queries.len(), 2);
    assert!(
        queries
            .iter()
            .any(|q| q["partition"] == format!("oneone/{PEER_GID}") && q["to"] == 2000)
    );
    // One successful dispose per request, and nothing left pending.
    assert_eq!(reasons(&phone), vec![1, 1]);
    assert_eq!(phone.sent(591)[0]["syncId"], sent[0]["syncId"]);
    assert!(identity.pending().is_empty());

    assert!(events.contains(&SyncEvent::ApprovalNeeded));
    assert!(events.contains(&SyncEvent::Phone(SyncDeviceStatus::Confirmed)));
    assert!(events.contains(&SyncEvent::ConversationsListed { total: 2 }));
    assert!(matches!(
        events.last(),
        Some(SyncEvent::Finished {
            conversations: 2,
            messages: 4,
            failures: 0
        })
    ));

    // Newest first: the group (3000), then the 1-1 chat (2000).
    assert_eq!(result.conversations.len(), 2);
    let group = &result.conversations[0];
    assert!(group.group);
    assert_eq!(group.thread_id.as_deref(), Some(GROUP_ID));
    let dm = &result.conversations[1];
    assert_eq!(dm.thread_id.as_deref(), Some(PEER_UID));
    assert_eq!(dm.partition, format!("oneone/{PEER_GID}"));
    // The duplicate is gone; oldest first.
    let texts: Vec<&str> = dm.messages.iter().map(|m| m.content.as_str()).collect();
    assert_eq!(texts, ["chào", "hi"]);
    assert_eq!(dm.messages[1].uid_from.as_deref(), Some(SELF_UID));
    assert_eq!(result.message_count(), 4);
    assert_eq!(result.unresolved(), 0);
    assert!(result.incomplete.is_none());
    // The key the phone signed with is handed on to be checked, once.
    assert_eq!(
        result.sender_keys,
        vec![phone.key.public.to_bytes().to_vec()]
    );

    // The unknown sender stays unresolved; the message without a global id is keyed by cliMsgId.
    let anon = group.messages.iter().find(|m| m.msg_id == "0").unwrap();
    assert_eq!(anon.uid_from, None);
    assert_eq!(anon.key(), "c4");
    // Mentions inside meta are resolved.
    let photo = group.messages.iter().find(|m| m.msg_id == "21").unwrap();
    assert_eq!(photo.meta.as_ref().unwrap()["mentions"][0]["uid"], SELF_UID);
}

#[tokio::test]
async fn rejection_on_the_phone_fails_and_disposes() {
    let (phone, mut controls) = FakePhone::new(Mode::Reject);
    let mut identity = SyncIdentity::ephemeral(SELF_UID);
    let (result, events) = run(&phone, &mut controls, &mut identity, &options(), None).await;
    assert!(matches!(
        result,
        Err(SyncError::Phone(SyncDeviceStatus::UserReject))
    ));
    assert!(events.contains(&SyncEvent::Phone(SyncDeviceStatus::UserReject)));
    assert_eq!(reasons(&phone), vec![0]);
    assert!(identity.pending().is_empty());
}

#[tokio::test(start_paused = true)]
async fn silent_phone_times_out() {
    let (phone, mut controls) = FakePhone::new(Mode::Silent);
    let mut identity = SyncIdentity::ephemeral(SELF_UID);
    let (result, _) = run(&phone, &mut controls, &mut identity, &options(), None).await;
    assert!(matches!(
        result,
        Err(SyncError::Timeout(TimeoutKind::Confirm))
    ));
    assert_eq!(reasons(&phone), vec![2]);
}

#[tokio::test]
async fn code_211_is_not_supported_and_needs_no_dispose() {
    let (phone, mut controls) = FakePhone::new(Mode::NotSupported);
    let mut identity = SyncIdentity::ephemeral(SELF_UID);
    let (result, _) = run(&phone, &mut controls, &mut identity, &options(), None).await;
    assert!(matches!(result, Err(SyncError::NotSupported)));
    assert!(phone.sent(591).is_empty());
    assert!(identity.pending().is_empty());
}

#[tokio::test]
async fn idle_phone_gets_one_wake_up() {
    let (phone, mut controls) = FakePhone::new(Mode::IdleThenConfirm);
    let mut identity = SyncIdentity::ephemeral(SELF_UID);
    let opts = SyncOptions {
        messages: false,
        ..options()
    };
    let (result, events) = run(&phone, &mut controls, &mut identity, &opts, None).await;
    let result = result.unwrap();
    assert_eq!(result.conversations.len(), 2);
    assert!(result.conversations.iter().all(|c| c.messages.is_empty()));
    let wake = phone.sent(592);
    assert_eq!(wake.len(), 1);
    assert_eq!(wake[0]["toDevice"], 0);
    assert!(events.contains(&SyncEvent::WakeUpSent));
    // Only the conversation request when messages are off.
    assert_eq!(phone.sent(590).len(), 1);
}

#[tokio::test]
async fn failed_partition_is_reported_and_the_rest_kept() {
    let (phone, mut controls) = FakePhone::new(Mode::PartialFailure);
    let mut identity = SyncIdentity::ephemeral(SELF_UID);
    let (result, _) = run(&phone, &mut controls, &mut identity, &options(), None).await;
    let result = result.unwrap();
    assert_eq!(
        result.failures,
        vec![BatchFailure {
            partition: format!("group/{GROUP_GID}"),
            code: 502
        }]
    );
    let dm = result.conversations.iter().find(|c| !c.group).unwrap();
    assert_eq!(dm.messages.len(), 2);
    assert_eq!(reasons(&phone), vec![1, 1]);
}

#[tokio::test]
async fn missing_metadata_fails_the_request() {
    let (phone, mut controls) = FakePhone::new(Mode::NoMetadata);
    let mut identity = SyncIdentity::ephemeral(SELF_UID);
    let (result, _) = run(&phone, &mut controls, &mut identity, &options(), None).await;
    assert!(matches!(result, Err(SyncError::MissingSessionKeys)));
    assert_eq!(reasons(&phone), vec![2]);
}

#[tokio::test]
async fn leftovers_are_disposed_as_outdated_first() {
    let dir = TempDir::new("sync2-leftover");
    let path = dir.path().join(IDENTITY_FILE);
    let mut identity = SyncIdentity::load_or_create(&path, SELF_UID).unwrap();
    identity.add_pending("OLDSESSION");
    let ik = identity.public_key().to_bytes();
    drop(identity);
    let mut identity = SyncIdentity::load_or_create(&path, SELF_UID).unwrap();
    assert_eq!(identity.pending(), ["OLDSESSION"]);
    assert_eq!(
        identity.public_key().to_bytes(),
        ik,
        "the key survives a restart"
    );

    let (phone, mut controls) = FakePhone::new(Mode::Reject);
    let (_, events) = run(&phone, &mut controls, &mut identity, &options(), None).await;
    let disposed = phone.sent(591);
    assert_eq!(disposed[0]["syncId"], "OLDSESSION");
    assert_eq!(disposed[0]["reason"], 3);
    assert!(events.contains(&SyncEvent::CleanedUp { sessions: 1 }));
    assert!(identity.pending().is_empty());
    assert!(
        SyncIdentity::load_or_create(&path, SELF_UID)
            .unwrap()
            .pending()
            .is_empty()
    );
}

#[tokio::test]
async fn cancel_disposes_with_user_cancel() {
    let (phone, mut controls) = FakePhone::new(Mode::Silent);
    let mut identity = SyncIdentity::ephemeral(SELF_UID);
    let (tx, rx) = watch::channel(false);
    tx.send(true).unwrap();
    let (result, _) = run(&phone, &mut controls, &mut identity, &options(), Some(rx)).await;
    assert!(matches!(result, Err(SyncError::Cancelled)));
    assert_eq!(reasons(&phone), vec![0]);
}

#[tokio::test]
async fn closed_controls_end_the_run() {
    let (phone, mut controls) = FakePhone::new(Mode::Silent);
    controls.close();
    let mut identity = SyncIdentity::ephemeral(SELF_UID);
    let (result, _) = run(&phone, &mut controls, &mut identity, &options(), None).await;
    assert!(matches!(result, Err(SyncError::ControlsClosed)));
}

#[test]
fn collector_ignores_other_sessions_and_dedupes() {
    let opts = SyncOptions::default();
    let now = tokio::time::Instant::now();
    let mut c = session::Collector::new("S1", RequestKind::Messages, &opts, now);
    let mut ev = Vec::new();
    let other = control("transfer_status", &json!({"syncId": "S2", "status": 4}));
    assert_eq!(c.on_control(other, now, &mut ev), session::Step::Ignored);
    let pc = control(
        "transfer_status",
        &json!({"syncId": "S1", "status": 4, "fromDevice": 2}),
    );
    assert_eq!(c.on_control(pc, now, &mut ev), session::Step::Ignored);
    assert!(ev.is_empty());
    let batch = |idx: i64, last: &str| {
        control(
            "upload_batch",
            &json!({"syncId": "S1", "idx": idx, "isLast": last, "err": 0, "batchType": 1, "msgUrl": "u"}),
        )
    };
    assert_eq!(
        c.on_control(batch(0, "0"), now, &mut ev),
        session::Step::Continue
    );
    assert_eq!(c.timer, TimeoutKind::Batch);
    assert_eq!(
        c.on_control(batch(0, "0"), now, &mut ev),
        session::Step::Continue
    );
    assert_eq!(c.batches.len(), 1);
    // A numeric-string isLast counts.
    assert_eq!(
        c.on_control(batch(1, "1"), now, &mut ev),
        session::Step::Fulfilled
    );
    let fatal = control("transfer_status", &json!({"syncId": "S1", "status": "8"}));
    assert_eq!(
        c.on_control(fatal, now, &mut ev),
        session::Step::Failed(SyncDeviceStatus::Busy)
    );
}

#[test]
fn wire_bodies() {
    assert_eq!(
        wire::dispose_body("S", zalo_sync::chunks::DisposeReason::OutDated),
        json!({"syncId": "S", "toDevice": 0, "reason": 3})
    );
    assert_eq!(
        wire::wake_up_body("S"),
        json!({"syncId": "S", "toDevice": 0})
    );
    assert_eq!(
        wire::answer_code(&json!({"reqId": "x", "err": 0, "ts": 1})),
        0
    );
    assert_eq!(wire::answer_code(&json!({"err": "211"})), 211);
    assert!(matches!(
        wire::check_request_answer(&json!({"err": 5})),
        Err(SyncError::Refused(5))
    ));
    assert_eq!(
        wire::url_shape("https://transfersync.zaloapp.com/api/TOKEN/download?key=k&sig=s"),
        "https://transfersync.zaloapp.com/<3 segment(s)>?<query>"
    );
    let id = wire::new_sync_id();
    assert_eq!(id.len(), 32);
    assert!(id.bytes().all(|b| b.is_ascii_alphanumeric()));
}

// ---- mapping ----------------------------------------------------------------------------------

fn dm() -> SyncedConversation {
    SyncedConversation {
        partition: format!("oneone/{PEER_GID}"),
        global_id: PEER_GID.into(),
        group: false,
        thread_id: Some(PEER_UID.into()),
        last_ts: 2_000,
        last_msg_id: "12".into(),
        responded_by_me: true,
        messages: Vec::new(),
    }
}

fn synced(uid: Option<&str>, sender_gid: &str, msg_type: i32, content: &str) -> SyncedMessage {
    SyncedMessage {
        msg_id: "11".into(),
        cli_msg_id: "1".into(),
        uid_from: uid.map(str::to_owned),
        sender_gid: sender_gid.into(),
        ts: 1_000,
        msg_type,
        status: 4,
        content: content.into(),
        meta: None,
    }
}

#[test]
fn one_to_one_messages_map_to_the_group_msg_shape() {
    let conv = dm();
    let peer = to_group_msg(
        &conv,
        &synced(Some(PEER_UID), PEER_GID, 1, "chào"),
        SELF_UID,
    );
    assert_eq!(peer.msg_id.as_str(), "11");
    assert_eq!(peer.cli_msg_id.as_str(), "1");
    assert_eq!(peer.uid_from.as_str(), PEER_UID);
    assert_eq!(peer.id_to.as_str(), SELF_UID);
    assert_eq!(peer.msg_type, "webchat");
    assert_eq!(peer.text(), Some("chào"));
    assert_eq!(peer.ts_ms(), Some(1_000));

    // Unresolved senders: in a 1-1 chat anyone but the peer is us.
    let own = to_group_msg(&conv, &synced(None, SELF_GID, 1, "hi"), SELF_UID);
    assert_eq!(own.uid_from.as_str(), SELF_UID);
    assert_eq!(own.id_to.as_str(), PEER_UID);
    let peer = to_group_msg(&conv, &synced(None, PEER_GID, 1, "x"), SELF_UID);
    assert_eq!(peer.uid_from.as_str(), PEER_UID);

    let mut no_id = synced(Some(PEER_UID), PEER_GID, 1, "x");
    no_id.msg_id = "0".into();
    assert_eq!(to_group_msg(&conv, &no_id, SELF_UID).msg_id.as_str(), "c1");
}

#[test]
fn group_and_rich_messages_map() {
    let conv = SyncedConversation {
        partition: format!("group/{GROUP_GID}"),
        global_id: GROUP_GID.into(),
        group: true,
        thread_id: Some(GROUP_ID.into()),
        ..dm()
    };
    let mut photo = synced(None, "GUNKNOWN", 3, "");
    photo.meta = Some(json!({"attachs": [{"title": "ảnh", "href": "https://f.test/p.jpg"}]}));
    let g = to_group_msg(&conv, &photo, SELF_UID);
    assert_eq!(g.id_to.as_str(), GROUP_ID);
    assert_eq!(g.uid_from.as_str(), "GUNKNOWN");
    assert_eq!(g.msg_type, "chat.photo");
    assert_eq!(g.preview(), "[chat.photo] ảnh");
    let link = synced(Some(PEER_UID), PEER_GID, 21, r#"{"title":"t","href":"h"}"#);
    assert_eq!(
        to_group_msg(&conv, &link, SELF_UID).preview(),
        "[chat.link] t"
    );
    assert_eq!(msg_type_name(99), "sync.99");
    assert_eq!(msg_type_name(0), "webchat");
}

// ---- store ------------------------------------------------------------------------------------

#[test]
fn store_merges_lists_and_is_private() {
    let dir = TempDir::new("sync2-store");
    let store = HistoryStore::open(dir.path().join("history").join(SELF_UID));
    assert!(store.list().unwrap().conversations.is_empty());
    assert_eq!(store.load(false, PEER_UID).unwrap(), None);

    let mut conv = dm();
    conv.messages = vec![synced(Some(PEER_UID), PEER_GID, 1, "a")];
    let unresolved = SyncedConversation {
        thread_id: None,
        ..dm()
    };
    let result = SyncResult {
        conversations: vec![conv.clone(), unresolved],
        ..SyncResult::default()
    };
    assert_eq!(store.save(&result, 5).unwrap(), (1, 1));

    // A second sync with the same message and a newer one merges.
    let mut newer = synced(Some(SELF_UID), SELF_GID, 1, "b");
    newer.msg_id = "13".into();
    newer.ts = 2_500;
    conv.messages.push(newer);
    conv.last_ts = 2_500;
    let result = SyncResult {
        conversations: vec![conv],
        ..SyncResult::default()
    };
    assert_eq!(store.save(&result, 6).unwrap(), (1, 1));

    let stored = store.load(false, PEER_UID).unwrap().unwrap();
    assert_eq!(stored.messages.len(), 2);
    assert_eq!(stored.messages[1].content, "b");
    assert_eq!((stored.last_ts, stored.synced_at), (2_500, 6));
    assert_eq!(stored.to_synced().thread_id.as_deref(), Some(PEER_UID));
    assert_eq!(store.list().unwrap().conversations.len(), 1);
    assert_eq!(store.load(true, PEER_UID).unwrap(), None);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let file = store.dir().join(format!("u_{PEER_UID}.json"));
        let mode = std::fs::metadata(file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let mode = std::fs::metadata(store.dir()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }
    store.clear().unwrap();
    assert!(store.list().unwrap().conversations.is_empty());
    store.clear().unwrap();
}

fn with_ids(mut m: SyncedMessage, msg_id: &str, cli: &str, ts: u64) -> SyncedMessage {
    m.msg_id = msg_id.into();
    m.cli_msg_id = cli.into();
    m.ts = ts;
    m
}

#[test]
fn recall_rows_are_their_own_target() {
    // The phone's shape (live run): the recalled message itself, as type 36, with an empty
    // content and the original's attachment.
    let mut row = with_ids(synced(Some(PEER_UID), PEER_GID, 36, ""), "11", "1", 1_000);
    row.meta =
        Some(json!({"attachs": [{"href": "https://f/x.jpg", "params": "{\"original_type\":3}"}]}));
    let text = with_ids(
        synced(Some(PEER_UID), PEER_GID, 0, "still here"),
        "12",
        "2",
        2_000,
    );
    let mut msgs = vec![row, text.clone()];
    apply_recalls(&mut msgs);
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0].msg_type, RECALLED_MSG_TYPE);
    assert!(msgs[0].content.is_empty());
    assert_eq!(msgs[0].meta, None);
    assert_eq!(msgs[1], text);

    let g = to_group_msg(&dm(), &msgs[0], SELF_UID);
    assert_eq!(g.msg_id.as_str(), "11");
    assert_eq!(g.preview(), RECALLED_TEXT);
    assert!(!g.preview().contains("chat.undo"));
    assert_eq!(g.extra.get("recalled"), Some(&json!(true)));
    // An unprocessed row (an older history file) shows the same way.
    let raw = with_ids(
        synced(Some(PEER_UID), PEER_GID, 36, "secret"),
        "13",
        "3",
        3_000,
    );
    assert_eq!(to_group_msg(&dm(), &raw, SELF_UID).preview(), RECALLED_TEXT);
    assert_eq!(
        to_group_msg(&dm(), &msgs[1], SELF_UID)
            .extra
            .get("recalled"),
        None
    );
}

#[test]
fn recall_rows_naming_a_target_recall_it_and_go_away() {
    let target = with_ids(
        synced(Some(PEER_UID), PEER_GID, 0, "oops"),
        "11",
        "1",
        1_000,
    );
    let by_gid = with_ids(
        synced(
            Some(PEER_UID),
            PEER_GID,
            36,
            r#"{"deleteMsg":1,"globalMsgId":"11","cliMsgId":"1"}"#,
        ),
        "20",
        "9",
        2_000,
    );
    let mut msgs = vec![target.clone(), by_gid.clone()];
    apply_recalls(&mut msgs);
    assert_eq!(msgs.len(), 1, "the recall row is not shown");
    assert_eq!(msgs[0].msg_id, "11");
    assert_eq!(msgs[0].msg_type, RECALLED_MSG_TYPE);
    assert!(msgs[0].content.is_empty());

    // By client id when there is no global id (number form too).
    let by_cli = with_ids(
        synced(Some(PEER_UID), PEER_GID, 36, r#"{"cliMsgId":1}"#),
        "21",
        "8",
        2_000,
    );
    let mut msgs = vec![target.clone(), by_cli];
    apply_recalls(&mut msgs);
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].msg_type, RECALLED_MSG_TYPE);

    // A target outside the window: the row stays, as a recalled placeholder.
    let mut msgs = vec![by_gid];
    apply_recalls(&mut msgs);
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].msg_id, "20");
    assert_eq!(
        to_group_msg(&dm(), &msgs[0], SELF_UID).preview(),
        RECALLED_TEXT
    );
}

#[test]
fn store_applies_recalls_across_syncs() {
    let dir = TempDir::new("sync2-recall");
    let store = HistoryStore::open(dir.path().join("history").join(SELF_UID));
    let save = |msgs: Vec<SyncedMessage>| {
        let mut conv = dm();
        conv.messages = msgs;
        let result = SyncResult {
            conversations: vec![conv],
            ..SyncResult::default()
        };
        store.save(&result, 5).unwrap()
    };
    let a = with_ids(synced(Some(PEER_UID), PEER_GID, 0, "a"), "11", "1", 1_000);
    let b = with_ids(synced(Some(SELF_UID), SELF_GID, 0, "b"), "12", "2", 1_500);
    assert_eq!(save(vec![a.clone(), b.clone()]), (1, 2));

    // A later sync brings `a` recalled (same ids, type 36) and a recall row for `b`.
    let a_recalled = with_ids(synced(Some(PEER_UID), PEER_GID, 36, ""), "11", "1", 1_000);
    let undo_b = with_ids(
        synced(Some(SELF_UID), SELF_GID, 36, r#"{"globalMsgId":"12"}"#),
        "30",
        "3",
        3_000,
    );
    save(vec![a_recalled, undo_b]);
    let stored = store.load(false, PEER_UID).unwrap().unwrap();
    let ids: Vec<_> = stored.messages.iter().map(|m| m.msg_id.as_str()).collect();
    assert_eq!(ids, ["11", "12"]);
    assert!(
        stored
            .messages
            .iter()
            .all(|m| m.msg_type == RECALLED_MSG_TYPE && m.content.is_empty())
    );

    // A recall is final: an older copy of the original does not bring the text back.
    save(vec![a]);
    let stored = store.load(false, PEER_UID).unwrap().unwrap();
    assert_eq!(stored.messages[0].msg_type, RECALLED_MSG_TYPE);
    assert!(stored.messages[0].content.is_empty());
    assert!(
        store
            .list()
            .unwrap()
            .conversations
            .iter()
            .flat_map(|c| &c.messages)
            .all(|m| m.content.is_empty())
    );
}

#[test]
fn identity_is_per_account_and_private() {
    let dir = TempDir::new("sync2-identity");
    let path = dir.path().join(IDENTITY_FILE);
    let a = SyncIdentity::load_or_create(&path, "1").unwrap();
    let again = SyncIdentity::load_or_create(&path, "1").unwrap();
    assert_eq!(a.public_key().to_bytes(), again.public_key().to_bytes());
    let other = SyncIdentity::load_or_create(&path, "2").unwrap();
    assert_ne!(a.public_key().to_bytes(), other.public_key().to_bytes());
    assert!(!format!("{a:?}").contains(
        &base64::engine::general_purpose::STANDARD.encode(a.key_pair().private.to_bytes())
    ));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    SyncIdentity::remove(&path).unwrap();
    SyncIdentity::remove(&path).unwrap();
}

#[test]
fn controls_and_temp_keys_are_picked_from_realtime_events() {
    use zalo_realtime::classify;
    let events = classify(
        601,
        0,
        json!({"controls": [
            {"content": {"act_type": "transfer_sync2", "act": "transfer_status",
                "data": "{\"syncId\":\"s\",\"fromDevice\":0,\"status\":3}"}},
            {"content": {"act_type": "transfer_msg", "act": "transfer_after_login",
                "data": "{\"temp_key\":\"TK\",\"imei\":null,\"pc\":1}", "ts": 1_000}},
            {"content": {"act_type": "transfer_msg", "act": "transfer_after_login",
                "data": "{\"temp_key\":\"OTHER\",\"imei\":\"someone-else\",\"pc\":1}"}},
        ]}),
    );
    assert!(matches!(
        sync_control(&events[0]),
        Some(Sync2Control::Status(_))
    ));
    assert_eq!(sync_control(&events[1]), None);
    assert_eq!(temp_key(&events[1], "me", 2_000).as_deref(), Some("TK"));
    assert_eq!(
        temp_key(&events[1], "me", 1_000 + TEMP_KEY_MAX_AGE_MS + 1),
        None
    );
    assert_eq!(temp_key(&events[2], "me", 2_000), None);
    assert_eq!(temp_key(&events[0], "me", 2_000), None);
}

#[test]
fn synced_conversations_join_the_chat_list() {
    use crate::compose::{ChatRow, FetchedNames, Names, empty_row};
    let row = |group: bool, id: &str, ts: Option<u64>| ChatRow {
        ts,
        preview: "server".into(),
        unread: Some(1),
        ..empty_row(group, id, &format!("name {id}"))
    };
    let stored = |group: bool, id: &str, ts: u64| StoredConversation {
        version: 1,
        group,
        thread_id: id.into(),
        partition: String::new(),
        global_id: format!("G{id}"),
        last_ts: ts,
        synced_at: 0,
        responded_by_me: false,
        messages: vec![SyncedMessage {
            ts,
            ..synced(Some(id), &format!("G{id}"), 1, "synced")
        }],
    };
    let mut rows = vec![row(true, "g", Some(5_000)), row(false, "a", Some(100))];
    // A group the list knows with no activity yet: synced with `lastTs` but no messages.
    rows.push(row(true, "quiet", None));
    let mut names = Names::new();
    names.insert_fetched(&FetchedNames {
        users: [("n".to_owned(), "Năm".to_owned())].into(),
        ..FetchedNames::default()
    });
    let mut quiet = stored(true, "quiet", 2_000);
    quiet.messages.clear();
    let mut answered = stored(false, "r", 1_000);
    answered.responded_by_me = true;
    // A 1-1 conversation synced without messages gets no row (a known one keeps its own).
    let mut empty = stored(false, "e", 6_000);
    empty.messages.clear();
    merge_synced_rows(
        &mut rows,
        &[
            stored(false, "a", 3_000),
            stored(true, "g", 10),
            stored(false, "n", 4_000),
            quiet,
            answered,
            empty,
        ],
        SELF_UID,
        &names,
    );
    let ids: Vec<_> = rows.iter().map(|r| (r.id.as_str(), r.ts)).collect();
    assert_eq!(
        ids,
        [
            ("g", Some(5_000)),
            ("n", Some(4_000)),
            ("a", Some(3_000)),
            ("quiet", Some(2_000)),
            ("r", Some(1_000)),
        ]
    );
    // The newer synced message replaces the old preview; the newer server one is kept.
    assert_eq!(rows[2].preview, "synced");
    assert_eq!(rows[2].unread, Some(1));
    assert_eq!(rows[0].preview, "server");
    // A new row is named from the known names.
    assert_eq!(rows[1].name, "Năm");
    assert_eq!(rows[1].from, "Năm");
    // `lastTs` alone moves the time but leaves the preview alone.
    assert_eq!(rows[3].preview, "server");
    assert!(rows[4].responded_by_me);
    assert!(!rows[1].responded_by_me);
}

// ---- disappearing messages --------------------------------------------------------------------

#[test]
fn expired_synced_messages_are_pruned_by_ttl_and_by_id() {
    let dir = TempDir::new("sync2-vanish");
    let store = HistoryStore::open(dir.path().join("history").join(SELF_UID));
    let mut timed = with_ids(
        synced(Some(PEER_UID), PEER_GID, 1, "timed"),
        "21",
        "1",
        1_000,
    );
    timed.meta = Some(serde_json::json!({"ttl": 3_600_000}));
    assert_eq!(timed.ttl_ms(), 3_600_000);
    let plain = with_ids(
        synced(Some(PEER_UID), PEER_GID, 1, "plain"),
        "22",
        "2",
        1_100,
    );
    let named = with_ids(
        synced(Some(PEER_UID), PEER_GID, 1, "named"),
        "23",
        "3",
        1_200,
    );
    let mut conv = dm();
    conv.messages = vec![timed.clone(), plain, named];
    conv.last_ts = 1_200;
    let result = SyncResult {
        conversations: vec![conv],
        ..SyncResult::default()
    };
    store.save(&result, 5).unwrap();

    // The converted message carries the ttl (it is what the model's expiry reads).
    assert_eq!(to_group_msg(&dm(), &timed, SELF_UID).ttl, 3_600_000);
    // Alive until ttl after its time; the others have no ttl.
    assert_eq!(store.prune_all_vanished(1_000 + 3_600_000 - 1).unwrap(), 0);
    assert_eq!(
        store.load(false, PEER_UID).unwrap().unwrap().messages.len(),
        3
    );
    assert_eq!(store.prune_all_vanished(1_000 + 3_600_000).unwrap(), 1);
    let left: Vec<_> = store
        .load(false, PEER_UID)
        .unwrap()
        .unwrap()
        .messages
        .iter()
        .map(|m| m.content.clone())
        .collect();
    assert_eq!(left, ["plain", "named"]);
    // The model names what it removed by key.
    assert_eq!(
        store
            .prune_vanished(false, PEER_UID, &["23".to_owned()], 0)
            .unwrap(),
        1
    );
    assert_eq!(
        store.load(false, PEER_UID).unwrap().unwrap().messages.len(),
        1
    );
    assert_eq!(store.prune_vanished(true, "nobody", &[], 0).unwrap(), 0);

    // Recalled: the line stays without its text. Deleted for this account: it goes.
    assert!(store.retract(false, PEER_UID, "22", true).unwrap());
    assert!(!store.retract(false, PEER_UID, "22", true).unwrap());
    let left = store.load(false, PEER_UID).unwrap().unwrap().messages;
    assert_eq!((left.len(), left[0].content.as_str()), (1, ""));
    assert!(store.retract(false, PEER_UID, "22", false).unwrap());
    assert!(!store.retract(false, PEER_UID, "22", false).unwrap());
    assert!(
        store
            .load(false, PEER_UID)
            .unwrap()
            .unwrap()
            .messages
            .is_empty()
    );
}
