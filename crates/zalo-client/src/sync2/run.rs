//! A whole run: dispose leftovers, the conversation list, the messages (up to
//! [`SyncOptions::max_partitions`] conversations per request), then the id lookup.
//!
//! Ported in outline from zca-js `src/apis/syncMessages.ts` @ `7d514b9c` (MIT, see README
//! "Third-party notices"): one identity key for the run, a fresh ephemeral key per request,
//! the conversation query `{partition:"", from, to: MAX_SAFE_INTEGER, limit: 2^31-1}`, message
//! queries `to = lastTs`, dedupe by `globalId` (or `c<clientId>` when it is 0), ids resolved in
//! chunks of 50. Differences: the leftover dispose and `tempKey` follow the official client;
//! files are downloaded before 591 (as ctdozlite does); a failure after the conversation list
//! keeps what arrived ([`SyncResult::incomplete`]).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use zalo_realtime::Sync2Control;
use zalo_sync::chunks::DisposeReason;
use zalo_sync::history;

use super::identity::SyncIdentity;
use super::session::{Ctx, SessionSpec, dispose, run_session};
use super::wire::{MAX_SAFE_INTEGER, Query, UNLIMITED};
use super::{RequestKind, SyncError, SyncEvent, SyncIo, SyncOptions};

/// `uid` of a mention that targets the whole group.
const MENTION_ALL: &str = "-1";
/// Ids per `/api/gid/decrypt` call.
const GID_CHUNK: usize = 50;

/// A part of the history the phone could not send.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchFailure {
    /// The partition (`oneone/<gid>`, `group/<gid>`), or empty when the batch named none.
    pub partition: String,
    /// The phone's `err` (see [`zalo_sync::chunks::batch_error_name`]); -1 when a batch had no
    /// file.
    pub code: i64,
}

zalo_redact::redacted_debug!(
    struct BatchFailure {}
);

/// One synced message, ids resolved where possible.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncedMessage {
    /// Server message id (`globalId`); `"0"` when the phone has none.
    pub msg_id: String,
    pub cli_msg_id: String,
    /// The sender's uid; `None` when it could not be resolved.
    pub uid_from: Option<String>,
    /// The sender's global id as the phone sent it.
    #[serde(default)]
    pub sender_gid: String,
    /// Milliseconds since the epoch.
    pub ts: u64,
    /// The phone's numeric message type ([`super::msg_type_name`]).
    pub msg_type: i32,
    /// `Sync2.Message.MessageStatus` (3 sent, 4 received, 5 seen, ...).
    pub status: i32,
    /// Text, or a JSON string for other types.
    pub content: String,
    /// Attachments, mentions and quote, as JSON (ids resolved where possible).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
}

zalo_redact::redacted_debug!(struct SyncedMessage { ts, msg_type, status });

impl SyncedMessage {
    /// The disappearing-message ttl in milliseconds (`meta.ttl`), 0 for none.
    pub fn ttl_ms(&self) -> i64 {
        self.meta
            .as_ref()
            .and_then(|m| m.get("ttl"))
            .and_then(Value::as_i64)
            .unwrap_or(0)
    }

    /// Whether the message disappeared: it is one of `ids` (keys), or its ttl ran out at
    /// `now_ms`.
    pub fn vanished(&self, ids: &[String], now_ms: u64) -> bool {
        let ttl = u64::try_from(self.ttl_ms()).unwrap_or(0);
        (ttl > 0 && now_ms >= self.ts.saturating_add(ttl)) || ids.contains(&self.key())
    }

    /// The dedupe key: the message id, or `c<cliMsgId>` without one.
    pub fn key(&self) -> String {
        if self.msg_id.is_empty() || self.msg_id == "0" {
            format!("c{}", self.cli_msg_id)
        } else {
            self.msg_id.clone()
        }
    }
}

/// One synced conversation.
#[derive(Clone, PartialEq, Eq)]
pub struct SyncedConversation {
    /// `oneone/<gid>` or `group/<gid>`.
    pub partition: String,
    /// The peer's or group's global id.
    pub global_id: String,
    pub group: bool,
    /// The peer uid or group id; `None` when it could not be resolved.
    pub thread_id: Option<String>,
    pub last_ts: u64,
    /// `"0"` when the phone has no global id for the last message.
    pub last_msg_id: String,
    pub responded_by_me: bool,
    /// Oldest first.
    pub messages: Vec<SyncedMessage>,
}

zalo_redact::redacted_debug!(struct SyncedConversation { group, last_ts, responded_by_me });

/// What a run produced.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct SyncResult {
    /// Newest activity first.
    pub conversations: Vec<SyncedConversation>,
    /// Parts the phone failed to send; the rest is usable.
    pub failures: Vec<BatchFailure>,
    /// Set when the run stopped after the conversation list; what arrived before is kept.
    pub incomplete: Option<String>,
    /// The identity keys (public) the phone signed the sync with, each once. The official
    /// client does not check them (`docs/re/sync-v2-flow.md` §1.3).
    pub sender_keys: Vec<Vec<u8>>,
}

zalo_redact::redacted_debug!(
    struct SyncResult {}
);

impl SyncResult {
    pub fn message_count(&self) -> usize {
        self.conversations.iter().map(|c| c.messages.len()).sum()
    }

    /// Conversations whose id could not be resolved (they cannot be shown or stored).
    pub fn unresolved(&self) -> usize {
        self.conversations
            .iter()
            .filter(|c| c.thread_id.is_none())
            .count()
    }
}

/// One sync run. Fill the fields and call [`Self::run`].
pub struct SyncRun<'a, I> {
    pub io: &'a I,
    /// The `transfer_sync2` controls of the realtime connection (all of them; other `syncId`s
    /// are ignored).
    pub controls: &'a mut mpsc::UnboundedReceiver<Sync2Control>,
    pub identity: &'a mut SyncIdentity,
    pub options: &'a SyncOptions,
    /// `true` cancels the run (cmd 591 reason 0).
    pub cancel: Option<watch::Receiver<bool>>,
}

/// The partition of a conversation, and whether it is a group.
fn split_partition(partition: &str) -> Option<(bool, &str)> {
    if let Some(gid) = partition.strip_prefix("group/") {
        Some((true, gid))
    } else {
        partition.strip_prefix("oneone/").map(|gid| (false, gid))
    }
}

impl<I: SyncIo> SyncRun<'_, I> {
    /// Runs the sync. Progress goes to `on_event`.
    pub async fn run(
        self,
        mut on_event: impl FnMut(SyncEvent) + Send,
    ) -> Result<SyncResult, SyncError> {
        let options = self.options;
        let mut ctx = Ctx {
            io: self.io,
            controls: self.controls,
            identity: self.identity,
            options,
            cancel: self.cancel,
            on_event: &mut on_event,
        };
        dispose_leftovers(&mut ctx).await;

        let mut temp_key = options.temp_key.clone().unwrap_or_default();
        let mut ussidx = 0;

        // ---- conversations ----
        let (convs, mut failures, mut sender_keys) =
            list_conversations(&mut ctx, std::mem::take(&mut temp_key)).await?;
        ussidx += 1;

        // ---- messages ----
        let mut messages: Messages = BTreeMap::new();
        let mut incomplete = None;
        if options.messages && !convs.is_empty() {
            let queries = message_queries(&convs, options.from_ms);
            let per = options.max_partitions.max(1);
            let mut count = 0;
            for (n, group) in queries.chunks(per).enumerate() {
                let result = run_session(
                    &mut ctx,
                    SessionSpec {
                        kind: RequestKind::Messages,
                        priority: options.message_priority,
                        queries: group.to_vec(),
                        ussidx,
                        temp_key: String::new(),
                    },
                )
                .await;
                ussidx += 1;
                let out = match result {
                    Ok(out) => out,
                    Err(e) => {
                        log::warn!("sync2: message request {n} failed: {e}");
                        incomplete = Some(e.to_string());
                        break;
                    }
                };
                failures.extend(out.failures);
                for key in out.sender_keys {
                    if !sender_keys.contains(&key) {
                        sender_keys.push(key);
                    }
                }
                count += add_messages(&mut messages, &out.chunks)?;
                ctx.emit(SyncEvent::MessagesProgress {
                    done: ((n + 1) * per).min(queries.len()),
                    total: queries.len(),
                    messages: count,
                });
            }
        }

        // ---- ids ----
        let wanted = wanted_ids(&convs, &messages);
        ctx.emit(SyncEvent::ResolvingIds {
            count: wanted.len(),
        });
        let mut ids = BTreeMap::new();
        for chunk in wanted.chunks(GID_CHUNK) {
            match ctx.io.resolve_ids(chunk).await {
                Ok(found) => ids.extend(found),
                Err(e) => {
                    log::warn!("sync2: resolving ids failed: {e}");
                    incomplete.get_or_insert_with(|| e.to_string());
                    break;
                }
            }
        }
        log::debug!("sync2: resolved {}/{} id(s)", ids.len(), wanted.len());

        let mut result = build_result(&convs, messages, &ids, failures, incomplete);
        result.sender_keys = sender_keys;
        ctx.emit(SyncEvent::Finished {
            conversations: result.conversations.len(),
            messages: result.message_count(),
            failures: result.failures.len(),
        });
        Ok(result)
    }
}

type Messages = BTreeMap<String, BTreeMap<String, history::Message>>;
type Conversations = BTreeMap<String, history::Conversation>;

/// The first request of a run: the conversation list, keyed by partition.
async fn list_conversations<I: SyncIo>(
    ctx: &mut Ctx<'_, I>,
    temp_key: String,
) -> Result<(Conversations, Vec<BatchFailure>, Vec<Vec<u8>>), SyncError> {
    let options = ctx.options;
    let out = run_session(
        ctx,
        SessionSpec {
            kind: RequestKind::Conversations,
            priority: options.conversation_priority,
            queries: vec![Query {
                partition: String::new(),
                from: options.from_ms,
                to: MAX_SAFE_INTEGER,
                limit: UNLIMITED,
            }],
            ussidx: 0,
            temp_key,
        },
    )
    .await?;
    let mut convs = Conversations::new();
    for chunk in &out.chunks {
        // The phone's bytes: a panic fails the sync, which says so.
        let decoded = zalo_redact::catching(|| history::parse_conversation_chunk(chunk))
            .map_err(|_| SyncError::Decode("conversation chunk: unreadable".into()))?
            .map_err(|e| SyncError::Decode(format!("conversation chunk: {e}")))?;
        for c in decoded.conversations {
            convs.insert(c.partition(), c);
        }
    }
    log::debug!("sync2: {} conversation(s) listed", convs.len());
    ctx.emit(SyncEvent::ConversationsListed { total: convs.len() });
    Ok((convs, out.failures, out.sender_keys))
}

/// One query per conversation, up to its last message (zca-js: `to = lastTs`).
fn message_queries(convs: &Conversations, from: u64) -> Vec<Query> {
    convs
        .iter()
        .map(|(partition, c)| Query {
            partition: partition.clone(),
            from,
            to: if c.last_ts == 0 {
                MAX_SAFE_INTEGER
            } else {
                c.last_ts
            },
            limit: UNLIMITED,
        })
        .collect()
}

/// Decodes message chunks into `messages` (per partition, deduplicated by `globalId`, or
/// `c<clientId>` without one). Returns how many messages were new.
fn add_messages(messages: &mut Messages, chunks: &[Vec<u8>]) -> Result<usize, SyncError> {
    let mut count = 0;
    for chunk in chunks {
        // The phone's bytes: a panic fails the sync, which says so.
        let decoded = zalo_redact::catching(|| history::parse_message_chunk(chunk))
            .map_err(|_| SyncError::Decode("message chunk: unreadable".into()))?
            .map_err(|e| SyncError::Decode(format!("message chunk: {e}")))?;
        for p in decoded.partitions {
            let entry = messages.entry(p.id).or_default();
            for m in p.messages {
                let key = if m.global_id == 0 {
                    format!("c{}", m.client_id)
                } else {
                    m.global_id.to_string()
                };
                if entry.insert(key, m).is_none() {
                    count += 1;
                }
            }
        }
    }
    Ok(count)
}

/// Every global id the result needs resolved: conversations, senders, quote owners, mentions.
fn wanted_ids(convs: &Conversations, messages: &Messages) -> Vec<String> {
    let mut wanted: BTreeSet<String> = BTreeSet::new();
    wanted.extend(convs.values().map(|c| c.conv_id.clone()));
    wanted.extend(
        messages
            .keys()
            .filter_map(|p| split_partition(p).map(|(_, g)| g.to_owned())),
    );
    for m in messages.values().flat_map(BTreeMap::values) {
        wanted.insert(m.sender_id.clone());
        if let Some(meta) = &m.meta {
            if let Some(q) = &meta.quote {
                wanted.insert(q.owner_id.clone());
            }
            wanted.extend(
                meta.mentions
                    .iter()
                    .filter(|x| x.uid != MENTION_ALL)
                    .map(|x| x.uid.clone()),
            );
        }
    }
    wanted.remove("");
    wanted.into_iter().collect()
}

/// Disposes the `syncId`s an earlier run left open (reason 3, `OutDated`).
async fn dispose_leftovers<I: SyncIo>(ctx: &mut Ctx<'_, I>) {
    let leftovers = ctx.identity.pending().to_vec();
    if leftovers.is_empty() {
        return;
    }
    for id in &leftovers {
        dispose(ctx, id, DisposeReason::OutDated).await;
    }
    let left = ctx.identity.pending().len();
    ctx.emit(SyncEvent::CleanedUp {
        sessions: leftovers.len().saturating_sub(left),
    });
}

fn meta_json(meta: &history::MetaData, ids: &BTreeMap<String, String>) -> Option<Value> {
    let resolve = |gid: &str| ids.get(gid).cloned().unwrap_or_else(|| gid.to_owned());
    let mut o = serde_json::Map::new();
    if !meta.attachs.is_empty() {
        o.insert(
            "attachs".into(),
            meta.attachs
                .iter()
                .map(|a| {
                    let mut v = json!({
                        "type": a.r#type, "title": a.title, "href": a.href, "thumb": a.thumb,
                        "description": a.description, "params": a.params, "action": a.action,
                    });
                    // Stickers name themselves by `id`/`catId`; albums count with `childnumber`.
                    for (key, n) in [
                        ("id", a.id),
                        ("catId", a.cat_id),
                        ("childnumber", a.child_number),
                    ] {
                        if n != 0 {
                            v[key] = json!(n);
                        }
                    }
                    v
                })
                .collect(),
        );
    }
    if !meta.mentions.is_empty() {
        o.insert(
            "mentions".into(),
            meta.mentions
                .iter()
                .map(|m| {
                    let uid = if m.uid == MENTION_ALL {
                        m.uid.clone()
                    } else {
                        resolve(&m.uid)
                    };
                    json!({"uid": uid, "pos": m.pos, "len": m.len, "type": m.r#type})
                })
                .collect(),
        );
    }
    if let Some(q) = &meta.quote {
        o.insert(
            "quote".into(),
            json!({
                "ownerId": resolve(&q.owner_id), "msg": q.msg, "ts": q.ts,
                "globalMsgId": q.global_msg_id.to_string(), "cliMsgId": q.cli_msg_id.to_string(),
                "attach": q.attach,
            }),
        );
    }
    if meta.ttl != 0 {
        o.insert("ttl".into(), json!(meta.ttl));
    }
    (!o.is_empty()).then_some(Value::Object(o))
}

fn build_result(
    convs: &Conversations,
    mut messages: Messages,
    ids: &BTreeMap<String, String>,
    failures: Vec<BatchFailure>,
    incomplete: Option<String>,
) -> SyncResult {
    // Partitions with messages but no conversation entry still count.
    let mut partitions: BTreeSet<String> = convs.keys().cloned().collect();
    partitions.extend(messages.keys().cloned());
    let mut out = Vec::new();
    for partition in partitions {
        let Some((group, gid)) = split_partition(&partition) else {
            log::debug!("sync2: unexpected partition shape, skipped");
            continue;
        };
        let conv = convs.get(&partition);
        let mut msgs: Vec<SyncedMessage> = messages
            .remove(&partition)
            .unwrap_or_default()
            .into_values()
            .map(|m| SyncedMessage {
                msg_id: m.global_id.to_string(),
                cli_msg_id: m.client_id.to_string(),
                uid_from: ids.get(&m.sender_id).cloned(),
                sender_gid: m.sender_id.clone(),
                ts: m.timestamp,
                msg_type: m.msg_type,
                status: m.msg_status,
                content: m.content,
                meta: m.meta.as_ref().and_then(|x| meta_json(x, ids)),
            })
            .collect();
        msgs.sort_by(|a, b| a.ts.cmp(&b.ts).then_with(|| a.key().cmp(&b.key())));
        super::convert::apply_recalls(&mut msgs);
        let last_ts = conv
            .map(|c| c.last_ts)
            .filter(|t| *t != 0)
            .or_else(|| msgs.last().map(|m| m.ts))
            .unwrap_or(0);
        out.push(SyncedConversation {
            global_id: gid.to_owned(),
            group,
            thread_id: ids.get(gid).cloned(),
            last_ts,
            last_msg_id: conv.map_or_else(|| "0".to_owned(), |c| c.last_global_id.to_string()),
            responded_by_me: conv.is_some_and(|c| c.responded_by_me),
            messages: msgs,
            partition,
        });
    }
    out.sort_by_key(|c| std::cmp::Reverse(c.last_ts));
    SyncResult {
        conversations: out,
        failures,
        incomplete,
        sender_keys: Vec::new(),
    }
}
