//! The history of a large account: 1,000,000 messages, a quarter of them in one group.
//!
//! `ZALOR_SCALE_DIR=<folder on a real disk> cargo test -p zalor-backend --release
//! scale_history -- --ignored --nocapture` prints the times.

use std::time::Instant;

use zalor_model::{Reactions, Timestamp, UserId};

use super::*;

const TOTAL: u32 = 1_000_000;
const BIG: u32 = 250_000;
const CHATS: u32 = 5000;

fn put(conv: &ConvId, id: u32) -> HistoryOp {
    HistoryOp::Put {
        conv: conv.clone(),
        message: Box::new(IncomingMessage {
            server_id: MsgId::new(id.to_string()),
            local_id: None,
            sender: UserId::new("1"),
            ts: Timestamp(i64::from(id) * 1000),
            body: MessageBody::Text("một tin nhắn thử, không có gì đặc biệt".to_owned()),
            reactions: Reactions::default(),
        }),
        ttl: 0,
        plain: false,
    }
}

fn timed<R>(what: &str, f: impl FnOnce() -> R) -> R {
    let start = Instant::now();
    let out = f();
    eprintln!(
        "scale {what:<40} {:>10.3} ms",
        start.elapsed().as_secs_f64() * 1000.0
    );
    out
}

#[test]
#[ignore = "writes a million messages; for a release build"]
fn scale_history() {
    let dir = std::env::var_os("ZALOR_SCALE_DIR").expect("ZALOR_SCALE_DIR");
    let dir = PathBuf::from(dir);
    let history = History::open(&dir, "me").unwrap();
    let big = ConvId::new("g:big");
    let small = |i: u32| ConvId::new(format!("u:{i}"));
    if !history.exists() {
        timed("write 1,000,000 messages", || {
            for start in (0..BIG).step_by(10_000) {
                let ops: Vec<_> = (start..start + 10_000).map(|i| put(&big, i)).collect();
                history.apply(&ops).unwrap();
            }
            let each = (TOTAL - BIG) / CHATS;
            for chats in (0..CHATS).collect::<Vec<_>>().chunks(100) {
                let ops: Vec<_> = chats
                    .iter()
                    .flat_map(|&c| {
                        let id = BIG + c * each;
                        (id..id + each).map(move |i| put(&small(c), i))
                    })
                    .collect();
                history.apply(&ops).unwrap();
            }
        });
    }
    let page = |conv: &ConvId, before: Option<u32>| {
        let before = before.map(|b| MsgId::new(b.to_string()));
        history
            .page(conv, before.as_ref(), 30, 0)
            .unwrap()
            .messages
            .len()
    };
    timed("open a small chat", || page(&small(17), None));
    timed("open the big chat", || page(&big, None));
    timed("scroll back one page", || page(&big, Some(BIG - 30)));
    timed("a page half way back", || page(&big, Some(BIG / 2)));
    timed("a page at the very start", || page(&big, Some(100)));
    timed("20 pages scrolling back", || {
        for n in 0..20 {
            page(&big, Some(BIG - 1000 - n * 30));
        }
    });
    let one = |conv: &ConvId, id: u32| history.apply(&[put(conv, id)]).unwrap();
    timed("one message into a small chat", || {
        one(&small(18), TOTAL + 1)
    });
    timed("one message into the big chat", || one(&big, TOTAL + 2));
    timed("size", || history.size());
    timed("enforce, nothing due", || {
        let _ = history.enforce(Limits::default(), 0).unwrap();
    });
    timed("conversations", || history.convs().unwrap().0.len());
}
