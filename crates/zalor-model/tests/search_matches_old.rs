//! Global and stored search against the implementation they had before they were sped up (copied
//! below from 47c569d), on generated Vietnamese data with a fixed seed: the same results in the
//! same order.

use zalor_model::list_actions::{ListEvent, StoredHit};
use zalor_model::search::{
    ConvCount, MAX_MESSAGE_HITS, MessageHit, NameHit, Query, SearchJob, SearchResults,
    search_filtered, searchable_text, snippet,
};
use zalor_model::search_filter::{FileType, Filter};
use zalor_model::{
    Account, Attachment, AttachmentKind, ClientEvent, ContactCard, ConvId, Conversation,
    ConversationKind, IncomingMessage, LinkPreview, Location, MessageBody, MsgId, Poll, Profile,
    Reactions, State, Timestamp, UserId, direct_conv_id,
};

// ---- the implementation of 47c569d --------------------------------------------------------------

/// Letters that fold to the same base letter, by base.
const FOLD_TABLE: &[(&str, char)] = &[
    ("àáạảãâầấậẩẫăằắặẳẵäåāąǎ", 'a'),
    ("èéẹẻẽêềếệểễëēėęě", 'e'),
    ("ìíịỉĩîïīįǐ", 'i'),
    ("òóọỏõôồốộổỗơờớợởỡöøōőǒ", 'o'),
    ("ùúụủũưừứựửữûüūůűųǔ", 'u'),
    ("ỳýỵỷỹÿŷ", 'y'),
    ("đď", 'd'),
    ("çćčĉċ", 'c'),
    ("ñńňņ", 'n'),
    ("śšşŝ", 's'),
    ("źžż", 'z'),
    ("ğĝġ", 'g'),
    ("ťţ", 't'),
    ("łĺľļ", 'l'),
    ("řŕŗ", 'r'),
];

/// The base letter of `c` with its marks removed, lower-cased, or `None` for a combining mark
/// (which belongs to the letter before it). Covers Vietnamese and the Latin letters of Latin-1
/// and Latin Extended-A; any other character only changes case.
fn old_fold_char(c: char) -> Option<char> {
    if ('\u{300}'..='\u{36f}').contains(&c) {
        return None;
    }
    let lower = c.to_lowercase().next().unwrap_or(c);
    FOLD_TABLE
        .iter()
        .find(|(letters, _)| letters.contains(lower))
        .map_or(Some(lower), |(_, base)| Some(*base))
}

fn old_score(q: &Query, text: &str) -> Option<u32> {
    let folded: String = text.chars().filter_map(old_fold_char).collect();
    let joined = q.tokens().join(" ");
    let words = || folded.split(|c: char| !c.is_alphanumeric());
    if folded.split_whitespace().collect::<Vec<_>>().join(" ") == joined {
        return Some(100);
    }
    if !q.tokens().iter().all(|t| folded.contains(t.as_str())) {
        return None;
    }
    if folded.starts_with(joined.as_str()) {
        Some(80)
    } else if words().any(|w| w.starts_with(q.tokens()[0].as_str()))
        && folded.contains(joined.as_str())
    {
        Some(65)
    } else if folded.contains(joined.as_str()) {
        Some(50)
    } else if q
        .tokens()
        .iter()
        .all(|t| words().any(|w| w.starts_with(t.as_str())))
    {
        Some(40)
    } else {
        Some(25)
    }
}

/// `search` with the messages narrowed by sender and date (and, for files, type). The
/// filter applies before the hits are capped, so a narrow filter still finds old messages.
/// Contacts and groups are not filtered, as in the original.
fn old_search(state: &State, raw: &str, filter: &Filter) -> SearchResults {
    let Some(q) = Query::new(raw) else {
        return SearchResults::default();
    };
    let mut out = SearchResults::default();

    // Contacts: every known person, and a person's row without a profile.
    let mut seen: Vec<UserId> = Vec::new();
    for p in state.profiles() {
        let chat = state.direct_conversation(&p.user_id).cloned();
        if state.is_hidden(&chat.unwrap_or_else(|| direct_conv_id(&p.user_id))) {
            continue;
        }
        if let Some(score) = old_score(&q, &p.display_name) {
            seen.push(p.user_id.clone());
            out.contacts.push(NameHit {
                conv: state.direct_conversation(&p.user_id).cloned(),
                user: Some(p.user_id.clone()),
                name: p.display_name.clone(),
                avatar_url: p.avatar_url.clone(),
                ranges: q.ranges(&p.display_name),
                score,
            });
        }
    }
    for c in state.conversations().filter(|c| !state.is_hidden(&c.id)) {
        let Some(score) = old_score(&q, &c.name) else {
            continue;
        };
        let hit = NameHit {
            conv: Some(c.id.clone()),
            user: match &c.kind {
                ConversationKind::Direct { peer } => Some(peer.clone()),
                ConversationKind::Group { .. } => None,
            },
            name: c.name.clone(),
            avatar_url: c.avatar_url.clone(),
            ranges: q.ranges(&c.name),
            score,
        };
        match &c.kind {
            ConversationKind::Group { .. } => out.groups.push(hit),
            ConversationKind::Direct { peer } if !seen.contains(peer) => out.contacts.push(hit),
            ConversationKind::Direct { .. } => {}
        }
    }
    let by_score = |a: &NameHit, b: &NameHit| b.score.cmp(&a.score).then(a.name.cmp(&b.name));
    out.contacts.sort_by(by_score);
    out.groups.sort_by(by_score);

    (out.messages, out.per_conv) = message_hits(state, &q, filter);
    out
}

fn message_hits(state: &State, q: &Query, filter: &Filter) -> (Vec<MessageHit>, Vec<ConvCount>) {
    let mut hits: Vec<MessageHit> = Vec::new();
    let mut push =
        |conv: &ConvId, conv_name: &str, id: MsgId, sender: &UserId, ts, body: &MessageBody| {
            // Stored hits come from the synced store, hidden chats and all.
            if state.is_hidden(conv)
                || body.is_notice()
                || !filter.allows(sender, ts)
                || !filter.allows_mentions(body)
                || filter.conv.as_ref().is_some_and(|c| c != conv)
            {
                return;
            }
            let file_name = match body {
                MessageBody::Attachment(a) if a.kind == AttachmentKind::File => {
                    Some(a.name.clone())
                }
                _ => None,
            };
            // The type narrows files only; it hides every other message.
            if filter.file_type.is_some()
                && !file_name.as_deref().is_some_and(|n| filter.allows_file(n))
            {
                return;
            }
            let Some(text) = searchable_text(body) else {
                return;
            };
            let Some(score) = old_score(q, &text) else {
                return;
            };
            let (snippet, ranges) = snippet(&text, q);
            hits.push(MessageHit {
                conv: conv.clone(),
                conv_name: conv_name.to_owned(),
                sender_name: state.display_name(sender).to_owned(),
                outgoing: state.account().is_some_and(|a| &a.user_id == sender),
                msg: id,
                sender: sender.clone(),
                snippet,
                ranges,
                ts,
                score,
                file_name,
                place: matches!(body, MessageBody::Location(_)),
            });
        };
    for c in state.conversations().filter(|c| !state.is_hidden(&c.id)) {
        let Some(window) = state.messages(&c.id) else {
            continue;
        };
        for m in window.iter() {
            if let Some(id) = &m.server_id {
                push(&c.id, &c.name, id.clone(), &m.sender, m.ts, &m.body);
            }
        }
    }
    if let Some((stored_query, stored)) = state.stored_hits()
        && Query::new(stored_query).as_ref() == Some(q)
    {
        for h in stored {
            let m = &h.message;
            let known = state
                .messages(&h.conv)
                .is_some_and(|w| w.by_server_id(&m.server_id).is_some());
            if known {
                continue;
            }
            let name = state.conversation(&h.conv).map_or("", |c| c.name.as_str());
            push(&h.conv, name, m.server_id.clone(), &m.sender, m.ts, &m.body);
        }
    }
    let mut counts: Vec<ConvCount> = Vec::new();
    for h in &hits {
        match counts.iter_mut().find(|c| c.conv == h.conv) {
            Some(c) => c.count += 1,
            None => counts.push(ConvCount {
                conv: h.conv.clone(),
                name: h.conv_name.clone(),
                count: 1,
            }),
        }
    }
    counts.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
    // Best match first, then newest.
    hits.sort_by(|a, b| b.score.cmp(&a.score).then(b.ts.cmp(&a.ts)));
    hits.truncate(MAX_MESSAGE_HITS);
    (hits, counts)
}

// ---- generated data -----------------------------------------------------------------------------

/// The letters are the same folded as before the ASCII shortcut.
#[test]
fn every_character_folds_as_before() {
    for c in (0..=u32::from(char::MAX)).filter_map(char::from_u32) {
        assert_eq!(zalor_model::text::fold_char(c), old_fold_char(c), "{c:?}");
    }
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        usize::try_from(self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 32).unwrap() % n
    }
}

/// Precomposed and decomposed spellings, upper case, đ, repeats that make ties, and names that
/// differ only in accents.
const WORDS: &[&str] = &[
    "Nguyễn",
    "Nguye\u{302}\u{303}n",
    "NGUYỄN",
    "nguyen",
    "Đỗ",
    "đỗ",
    "Do\u{302}\u{303}",
    "ĐÀ",
    "Nẵng",
    "Na\u{306}\u{303}ng",
    "báo",
    "cáo",
    "ba\u{301}o",
    "Gia",
    "Đình",
    "lan",
    "Lân",
    "a",
    "an",
    "123",
    "İ",
    "ß",
    "😀",
    "-",
    "x.pdf",
];

fn words(r: &mut Rng, max: usize) -> String {
    let n = r.below(max + 1);
    let mut out = String::new();
    for i in 0..n {
        if i > 0 {
            out.push_str([" ", " ", "  ", "\n", ", "][r.below(5)]);
        }
        out.push_str(WORDS[r.below(WORDS.len())]);
    }
    out
}

fn user(r: &mut Rng) -> UserId {
    UserId::new(format!("{}", r.below(30)))
}

fn conv_id(r: &mut Rng) -> ConvId {
    match r.below(10) {
        // A second 1-1 chat with somebody: the first in list order counts.
        0 => ConvId::new(format!("dup:{}", r.below(10))),
        1 | 2 => ConvId::new(format!("g:{}", r.below(8))),
        _ => direct_conv_id(&user(r)),
    }
}

fn row(r: &mut Rng) -> Conversation {
    let id = conv_id(r);
    let s = id.as_str();
    let kind = if let Some(p) = s.strip_prefix("u:").or_else(|| s.strip_prefix("dup:")) {
        ConversationKind::Direct {
            peer: UserId::new(p),
        }
    } else {
        ConversationKind::Group { member_count: 3 }
    };
    let mut c = Conversation::new(id, kind, words(r, 3));
    c.last_activity = Timestamp(i64::try_from(r.below(50)).unwrap());
    c
}

fn message(r: &mut Rng) -> IncomingMessage {
    let text = words(r, 12);
    let body = match r.below(10) {
        0 => MessageBody::Attachment(Attachment {
            kind: AttachmentKind::File,
            name: if r.below(4) == 0 { " ".into() } else { text },
            ..Attachment::default()
        }),
        1 => MessageBody::Attachment(Attachment {
            kind: AttachmentKind::Image {
                width: 1,
                height: 1,
            },
            name: text,
            ..Attachment::default()
        }),
        2 => MessageBody::Link(LinkPreview {
            title: text,
            description: words(r, 3),
            url: "https://example.invalid/bao".into(),
            ..LinkPreview::default()
        }),
        3 => MessageBody::Contact(ContactCard {
            name: text,
            detail: words(r, 2),
            ..ContactCard::default()
        }),
        4 => MessageBody::Location(Location {
            label: text,
            ..Location::default()
        }),
        5 => MessageBody::Poll(Poll {
            question: text,
            ..Poll::default()
        }),
        6 => MessageBody::Todo(text),
        7 => MessageBody::Notice(text),
        _ => MessageBody::Text(text),
    };
    IncomingMessage {
        server_id: MsgId::new(format!("{}", r.below(5000))),
        local_id: None,
        sender: user(r),
        ts: Timestamp(i64::try_from(r.below(40)).unwrap()),
        body,
        reactions: Reactions::default(),
    }
}

fn query(r: &mut Rng) -> String {
    let mut q = words(r, 3);
    match r.below(6) {
        0 => q = q.to_uppercase(),
        1 => q = q.chars().take(2).collect(),
        2 => q = q.chars().skip(1).collect(),
        3 => q = format!("  {q}  "),
        4 => q = q.chars().filter_map(old_fold_char).collect(),
        _ => {}
    }
    q
}

fn filter(r: &mut Rng) -> Filter {
    let mut f = Filter::default();
    match r.below(6) {
        0 => f.sender = Some(user(r)),
        1 => f.from = Some(Timestamp(20)),
        2 => f.to = Some(Timestamp(20)),
        3 => f.conv = Some(conv_id(r)),
        4 => f.file_type = Some(FileType::Pdf),
        _ => {}
    }
    f
}

fn change(s: &mut State, r: &mut Rng) {
    let shown: Vec<ConvId> = s.conversations().map(|c| c.id.clone()).collect();
    let conv = if shown.is_empty() || r.below(5) == 0 {
        conv_id(r)
    } else {
        shown[r.below(shown.len())].clone()
    };
    let msg = s
        .messages(&conv)
        .and_then(|w| w.iter().nth(r.below(w.len().max(1))))
        .and_then(|m| m.server_id.clone())
        .unwrap_or_else(|| MsgId::new("0"));
    let event = match r.below(14) {
        0 => ClientEvent::ProfilesLoaded(
            (0..r.below(8))
                .map(|_| Profile {
                    user_id: user(r),
                    display_name: words(r, 3),
                    avatar_url: None,
                })
                .collect(),
        ),
        1 => ClientEvent::ConversationsLoaded((0..r.below(5)).map(|_| row(r)).collect()),
        2 | 3 => ClientEvent::HistoryLoaded {
            conv,
            messages: (0..r.below(12)).map(|_| message(r)).collect(),
            has_older: true,
        },
        4 => ClientEvent::MessageReceived {
            conv,
            message: message(r),
        },
        5 => ClientEvent::MessageDeleted { conv, msg },
        6 => ClientEvent::MessageRecalled { conv, msg },
        7 => ClientEvent::NoticeUpdated {
            conv,
            msg,
            text: words(r, 4),
        },
        8 => ClientEvent::List(ListEvent::HiddenChanged {
            hide: vec![conv],
            unhide: vec![conv_id(r), conv_id(r)],
        }),
        9 => {
            // Hits from the synced history, some of them for messages that are loaded too.
            let hits = (0..r.below(20))
                .map(|_| {
                    let mut m = message(r);
                    if r.below(3) == 0 {
                        m.server_id = msg.clone();
                    }
                    StoredHit {
                        conv: if r.below(2) == 0 {
                            conv.clone()
                        } else {
                            conv_id(r)
                        },
                        message: m,
                    }
                })
                .collect();
            ClientEvent::List(ListEvent::StoredHits {
                query: query(r),
                hits,
            })
        }
        10 if r.below(4) == 0 => ClientEvent::LoggedIn(account(["me", "1"][r.below(2)])),
        11 if r.below(8) == 0 => ClientEvent::LoggedOut { reason: None },
        _ => ClientEvent::ConversationsLoaded(vec![row(r)]),
    };
    s.apply(event);
    if s.account().is_none() {
        s.apply(ClientEvent::LoggedIn(account("me")));
    }
}

fn account(id: &str) -> Account {
    Account {
        user_id: UserId::new(id),
        display_name: id.into(),
        phone: None,
        avatar_url: None,
    }
}

#[test]
fn search_finds_what_it_found_before_in_the_same_order() {
    let (mut searches, mut contacts, mut groups, mut messages, mut stored) = (0, 0, 0, 0, 0);
    for seed in 1..=30u64 {
        let mut r = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let mut s = State::new();
        s.apply(ClientEvent::LoggedIn(account("me")));
        s.apply(ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
        for n in 0..400 {
            change(&mut s, &mut r);
            // Half the searches repeat the stored hits' query, so that they take part.
            let raw = match s.stored_hits() {
                Some((q, _)) if r.below(2) == 0 => q.to_owned(),
                _ => query(&mut r),
            };
            let filter = if r.below(3) == 0 {
                filter(&mut r)
            } else {
                Filter::default()
            };
            let new = search_filtered(&s, &raw, &filter);
            let old = old_search(&s, &raw, &filter);
            assert!(
                new == old,
                "seed {seed}, step {n}, query {raw:?}, {filter:?}"
            );
            // A slice at a time finds the same.
            let mut job = SearchJob::new(&s, &raw, filter.clone());
            let sliced = loop {
                if let Some(results) = job.step(&s, 7) {
                    break results;
                }
            };
            assert!(
                sliced == old,
                "sliced: seed {seed}, step {n}, query {raw:?}"
            );
            searches += 1;
            contacts += new.contacts.len();
            groups += new.groups.len();
            messages += new.messages.len();
            stored += usize::from(
                s.stored_hits()
                    .is_some_and(|(q, h)| q == raw && !h.is_empty())
                    && !new.messages.is_empty(),
            );
        }
    }
    // The data does exercise every part.
    assert!(
        contacts > 4_000 && groups > 400 && messages > 20_000 && stored > 400,
        "{searches} searches: {contacts} contacts, {groups} groups, {messages} messages, \
         {stored} with stored hits"
    );
}
