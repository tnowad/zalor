//! What a heavy account costs, counted in allocations so that the result is the same on every
//! machine: nothing per message or per search may copy the whole chat list.
#![allow(unsafe_code)] // the counting allocator

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use zalor_model::{
    Account, ClientEvent, ConvId, Conversation, ConversationKind, IncomingMessage, ListEvent,
    MessageBody, MsgId, Preview, Profile, Reactions, State, Timestamp, UserId,
};

struct Counting;

thread_local! {
    static ALLOCS: Cell<u64> = const { Cell::new(0) };
}

// SAFETY: forwards to the system allocator; the counter does not touch the memory.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOCS.try_with(|n| n.set(n.get() + 1));
        // SAFETY: the caller's contract.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: the caller's contract.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

fn allocations(f: impl FnOnce()) -> u64 {
    let before = ALLOCS.get();
    f();
    ALLOCS.get() - before
}

const CHATS: usize = 2_000;
const PEOPLE: usize = 4_000;

fn id(i: usize) -> ConvId {
    ConvId::new(format!("u:{i}"))
}

fn heavy() -> State {
    let mut s = State::new();
    s.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    s.apply(ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
    s.apply(ClientEvent::ProfilesLoaded(
        (0..PEOPLE)
            .map(|i| Profile {
                user_id: UserId::new(format!("u{i}")),
                display_name: format!("Người dùng {i}"),
                avatar_url: None,
            })
            .collect(),
    ));
    s.apply(ClientEvent::ConversationsLoaded(
        (0..CHATS)
            .map(|i| {
                let kind = ConversationKind::Direct {
                    peer: UserId::new(format!("u{i}")),
                };
                let mut c = Conversation::new(id(i), kind, format!("Chat {i}"));
                let ts = Timestamp(i64::try_from(CHATS - i).unwrap() * 1_000);
                c.last_activity = ts;
                c.last_message = Some(Preview {
                    sender: UserId::new("u1"),
                    text: "hi".into(),
                    ts,
                });
                c
            })
            .collect(),
    ));
    s
}

fn received(conv: usize, n: usize) -> ClientEvent {
    ClientEvent::MessageReceived {
        conv: id(conv),
        message: IncomingMessage {
            server_id: MsgId::new(format!("m{n}")),
            local_id: None,
            sender: UserId::new("u1"),
            ts: Timestamp(100_000_000 + i64::try_from(n).unwrap()),
            body: MessageBody::Text("xin chào".into()),
            reactions: Reactions::default(),
        },
    }
}

/// A message moves its chat to the top without copying the ids of the others.
#[test]
fn a_message_does_not_copy_the_chat_list() {
    let mut s = heavy();
    let spent = allocations(|| {
        for n in 0..100 {
            s.apply(received(1_900 - n, n));
        }
    });
    assert!(spent < 100 * 100, "{spent} allocations for 100 messages");
    let order: Vec<&str> = s.conversations().take(2).map(|c| c.id.as_str()).collect();
    assert_eq!(order, ["u:1801", "u:1802"]);
    assert_eq!(s.conversations().len(), CHATS);
}

/// A search that finds nothing costs a few allocations per name, not a chat list per person.
#[test]
fn a_search_folds_each_name_once() {
    let s = heavy();
    let spent = allocations(|| {
        assert!(zalor_model::search::search(&s, "khong co gi").is_empty());
    });
    let names = u64::try_from(PEOPLE + CHATS).unwrap();
    assert!(spent < 3 * names, "{spent} allocations for {names} names");
}

/// Each loaded message costs a search one allocation, its folded text.
#[test]
fn a_search_copies_no_message() {
    let mut s = heavy();
    for n in 0..2_000 {
        s.apply(received(n % 100, n));
    }
    let empty = heavy();
    let search = |s: &State| {
        allocations(|| {
            assert!(
                zalor_model::search::search(s, "khong co gi")
                    .messages
                    .is_empty()
            );
        })
    };
    let (without, with) = (search(&empty), search(&s));
    assert!(
        with - without < 3_000,
        "{without} without messages, {with} with 2000"
    );
}
