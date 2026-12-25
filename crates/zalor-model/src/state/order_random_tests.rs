//! The chat list is kept sorted in place ([`State::resort`]); here every kind of change is made
//! at random (fixed seeds) and the order is compared with a full sort after each one.

use std::cmp::Reverse;

use super::State;
use super::snapshot::Snapshot;
use crate::domain::{Account, Conversation, ConversationKind, IncomingMessage, MessageBody};
use crate::drafts::StoredDraft;
use crate::event::ClientEvent;
use crate::group_admin::AdminEvent;
use crate::ids::{ConvId, MsgId, Timestamp, UserId};
use crate::list_actions::ListEvent;
use crate::reactions::Reactions;
use crate::vanish::{TtlChange, VanishEvent};
use crate::{Command, RichText};

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        let x = self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 32;
        usize::try_from(x).unwrap() % n
    }

    fn flag(&mut self) -> bool {
        self.below(2) == 0
    }

    /// A small range, so that equal times are common.
    fn time(&mut self) -> Timestamp {
        Timestamp(i64::try_from(self.below(60)).unwrap() * 10)
    }
}

/// What the order has to be: every listed chat, sorted from nothing.
fn full_sort(s: &State) -> Vec<&str> {
    let mut all: Vec<&Conversation> = s
        .conversations
        .values()
        .filter(|c| !(c.last_message.is_none() && s.contacts.drafts.contains(&c.id)))
        .collect();
    all.sort_by_key(|c| {
        let reacted = s
            .list
            .reaction_lines
            .get(&c.id)
            .map(|l| l.bumped)
            .unwrap_or_default();
        let woke = s
            .arrangement
            .woken
            .get(&c.id)
            .map(|w| w.at)
            .unwrap_or_default();
        let time = c
            .last_activity
            .max(s.drafts.sort_time(&c.id))
            .max(reacted)
            .max(woke);
        (Reverse(c.pin_ts), Reverse(time), &c.id)
    });
    all.into_iter().map(|c| c.id.as_str()).collect()
}

fn next_vanish_plain(s: &State) -> Option<i64> {
    use crate::domain::DeliveryStatus as D;
    s.windows
        .values()
        .flat_map(crate::window::MessageWindow::iter)
        .filter(|m| !matches!(m.status, D::Pending | D::Failed { .. }))
        .filter_map(|m| {
            let ttl = s.message_ttl(m);
            (ttl > 0).then(|| m.ts.millis().saturating_add(ttl))
        })
        .min()
}

fn account(id: &str) -> Account {
    Account {
        user_id: UserId::new(id),
        display_name: id.into(),
        phone: None,
        avatar_url: None,
    }
}

fn peer(r: &mut Rng) -> UserId {
    UserId::new(format!("{}", r.below(10)))
}

fn conv_id(r: &mut Rng) -> ConvId {
    if r.below(4) == 0 {
        ConvId::new(format!("g:{}", r.below(4)))
    } else {
        crate::direct_conv_id(&peer(r))
    }
}

/// Mostly a chat that is there, so that the change does something.
fn some_conv(s: &State, r: &mut Rng) -> ConvId {
    let mut ids: Vec<&ConvId> = s.conversations.keys().collect();
    ids.sort();
    if ids.is_empty() || r.below(8) == 0 {
        conv_id(r)
    } else {
        ids[r.below(ids.len())].clone()
    }
}

fn server_ids(s: &State, conv: &ConvId) -> Vec<MsgId> {
    s.messages(conv)
        .map(|w| w.iter().filter_map(|m| m.server_id.clone()).collect())
        .unwrap_or_default()
}

fn some_msg(s: &State, r: &mut Rng, conv: &ConvId) -> MsgId {
    let ids = server_ids(s, conv);
    if ids.is_empty() {
        MsgId::new(format!("{}", r.below(1000)))
    } else {
        ids[r.below(ids.len())].clone()
    }
}

fn incoming(r: &mut Rng, sender: UserId) -> IncomingMessage {
    IncomingMessage {
        server_id: MsgId::new(format!("{}", r.below(1_000_000))),
        local_id: None,
        sender,
        ts: r.time(),
        body: MessageBody::Text("xin chào".into()),
        reactions: Reactions::default(),
    }
}

fn row(r: &mut Rng) -> Conversation {
    let id = conv_id(r);
    let kind = match id.as_str().strip_prefix("u:") {
        Some(p) => ConversationKind::Direct {
            peer: UserId::new(p),
        },
        None => ConversationKind::Group { member_count: 3 },
    };
    let mut c = Conversation::new(id, kind, "chat");
    c.last_activity = r.time();
    if r.flag() {
        c.last_message = Some(crate::domain::Preview {
            sender: peer(r),
            text: "hi".into(),
            ts: c.last_activity,
        });
    }
    if r.below(4) == 0 {
        c.pin_ts = Some(i64::try_from(r.below(5)).unwrap());
    }
    c.unread = u32::try_from(r.below(3)).unwrap();
    c
}

const KINDS: usize = 32;

/// One random change. `tickets` are the list actions waiting for an answer, `saved` a cache
/// written earlier.
#[allow(clippy::too_many_lines)] // one arm per kind of change
fn step(
    s: &mut State,
    r: &mut Rng,
    tickets: &mut Vec<u64>,
    saved: &mut Option<Snapshot>,
    kind: usize,
) {
    let conv = some_conv(s, r);
    let now = r.time();
    let mut ticket = |command: Option<Command>| {
        use crate::list_actions::ListCommand as L;
        if let Some(Command::List(
            L::Pin { ticket, .. }
            | L::Hide { ticket, .. }
            | L::Delete { ticket, .. }
            | L::MarkUnread { ticket, .. }
            | L::Archive { ticket, .. },
        )) = command
        {
            tickets.push(ticket);
        }
    };
    match kind {
        0 => {
            let sender = if r.below(3) == 0 {
                UserId::new("me")
            } else {
                peer(r)
            };
            let message = incoming(r, sender);
            s.apply(ClientEvent::MessageReceived { conv, message });
        }
        1 => {
            let messages = (0..r.below(4))
                .map(|_| {
                    let sender = peer(r);
                    incoming(r, sender)
                })
                .collect();
            s.apply(ClientEvent::HistoryLoaded {
                conv,
                messages,
                has_older: r.flag(),
            });
        }
        2 => {
            let msg = some_msg(s, r, &conv);
            s.apply(ClientEvent::MessageDeleted { conv, msg });
        }
        3 => {
            let msg = some_msg(s, r, &conv);
            s.apply(ClientEvent::MessageRecalled { conv, msg });
        }
        4 => {
            let msg = some_msg(s, r, &conv);
            s.apply(ClientEvent::NoticeUpdated {
                conv,
                msg,
                text: "đổi".into(),
            });
        }
        5 => {
            let msg = some_msg(s, r, &conv);
            let user = peer(r);
            s.apply(ClientEvent::ReactionChanged {
                conv,
                msg,
                user,
                emoji: r.flag().then(|| "❤️".into()),
                action: r.flag().then(|| format!("a{}", r.below(50))),
            });
        }
        6 => {
            // An own send, then its answer (or none).
            if let Some(Command::SendText { local_id, .. }) = s.send_text(&conv, "gửi", now) {
                match r.below(3) {
                    0 => drop(s.apply(ClientEvent::SendAcked {
                        conv,
                        local_id,
                        server_id: MsgId::new(format!("s{}", r.below(1_000_000))),
                        ts: r.time(),
                    })),
                    1 => drop(s.apply(ClientEvent::SendFailed {
                        conv,
                        local_id,
                        reason: "no".into(),
                    })),
                    _ => {}
                }
            }
        }
        7 => ticket(s.pin_conversation(&conv, r.flag(), now)),
        8 => {
            s.apply(ClientEvent::List(ListEvent::PinsChanged {
                convs: vec![conv, conv_id(r)],
                pinned: r.flag(),
                at: now,
            }));
        }
        9 => ticket(s.hide_conversation(&conv, r.flag())),
        10 => {
            let (hide, unhide) = (vec![conv], vec![conv_id(r)]);
            s.apply(ClientEvent::List(ListEvent::HiddenChanged { hide, unhide }));
        }
        11 => ticket(s.mark_unread(&conv, r.flag())),
        12 => drop(s.mark_conversation_read(&conv)),
        13 => drop(s.open_conversation(&conv)),
        14 => ticket(s.archive_conversation(&conv, r.flag())),
        15 => ticket(s.delete_conversation(&conv)),
        16 => {
            if !tickets.is_empty() {
                let ticket = tickets.remove(r.below(tickets.len()));
                let error = r.flag().then(|| "no".to_owned());
                s.apply(ClientEvent::List(ListEvent::Settled { ticket, error }));
            }
        }
        17 => {
            let text = ["", "nháp", "  "][r.below(3)];
            let draft = r.flag().then(|| (RichText::plain(text), None));
            s.save_draft(&conv, draft, now);
        }
        18 => {
            let draft = StoredDraft {
                older: None,
                text: RichText::plain("cũ"),
                quote: None,
                time: now,
                images: Vec::new(),
            };
            s.apply(ClientEvent::DraftsLoaded(vec![(conv, draft)]));
        }
        19 => {
            let list = (0..r.below(4)).map(|_| row(r)).collect();
            s.apply(ClientEvent::ConversationsLoaded(list));
        }
        20 => {
            let list = (0..r.below(3)).map(|_| row(r)).collect();
            s.apply(ClientEvent::ConversationsDiscovered(list));
        }
        21 => drop(s.open_direct(&peer(r), None, None)),
        22 => drop(s.apply(ClientEvent::GroupAdmin(AdminEvent::Left { conv }))),
        23 => {
            if r.flag() {
                *saved = s.snapshot(5);
            } else if let Some(snapshot) = saved.clone() {
                s.apply(ClientEvent::Restored(Box::new(snapshot)));
            }
        }
        24 => {
            let id = if r.flag() { "me" } else { "other" };
            s.apply(ClientEvent::LoggedIn(account(id)));
        }
        25 => {
            // Rarely, or the state would hardly ever fill up.
            if r.below(5) == 0 {
                s.apply(ClientEvent::LoggedOut { reason: None });
                s.apply(ClientEvent::LoggedIn(account("me")));
            }
        }
        26 => {
            let change = TtlChange {
                conv,
                ttl_ms: 100,
                actor: peer(r),
                ts: now,
                sub_act: 0,
                show_line: r.flag(),
            };
            s.apply(ClientEvent::Vanish(VanishEvent::Changed(change)));
        }
        27 => {
            let ids = server_ids(s, &conv)
                .into_iter()
                .map(|id| (id, 50))
                .collect();
            s.apply(ClientEvent::Vanish(VanishEvent::MessageTtls(ids)));
        }
        28 => drop(s.sweep_vanished(r.time().millis())),
        29 => {
            s.snooze_chat(&conv, now);
        }
        30 => drop(s.take_due_snoozes(r.time())),
        _ => {
            s.apply(ClientEvent::UnreadCleared { conv });
        }
    }
}

#[test]
fn any_change_leaves_the_order_of_a_full_sort() {
    let mut done = [0usize; KINDS];
    for seed in 1..=300u64 {
        let mut r = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(account("me")));
        s.apply(ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
        let (mut tickets, mut saved) = (Vec::new(), None);
        for n in 0..600 {
            let kind = r.below(KINDS);
            step(&mut s, &mut r, &mut tickets, &mut saved, kind);
            done[kind] += 1;
            let order: Vec<&str> = s.conversations().map(|c| c.id.as_str()).collect();
            assert_eq!(order, full_sort(&s), "seed {seed}, step {n}, change {kind}");
            // What is remembered of each window, against every message of all of them.
            assert_eq!(
                s.next_vanish_ms(),
                next_vanish_plain(&s),
                "seed {seed}, step {n}, change {kind}"
            );
        }
    }
    assert!(done.iter().all(|&n| n > 0), "{done:?}");
}
