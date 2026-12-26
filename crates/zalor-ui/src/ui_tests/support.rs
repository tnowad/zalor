//! What the headless tests share: a signed-in model with chats in it, and reading a frame's
//! painted words.

use std::sync::mpsc;

use egui::{Event, Pos2, Shape};
use zalor_model::{
    ClientEvent, Command, ConvId, Conversation, ConversationKind, IncomingMessage, MessageBody,
    MsgId, Profile, Reactions, Timestamp, UserId,
};

use crate::model::SharedModel;
use crate::perf_tests::Bench;

/// The `#[test]`s of a long loop, run side by side: `shards!(name: shard_0 shard_1)` makes the
/// tests `name::shard_0` and `name::shard_1` of `fn name(shard, count)`, which takes every
/// `count`-th case from the `shard`-th on (`skip(shard).step_by(count)`). The numbers come from
/// the names listed, so no shard is left out and a case added to the list lands in one.
macro_rules! shards {
    ($run:ident: $($shard:ident)+) => {
        mod $run {
            #[allow(non_camel_case_types)]
            enum Shard {
                $($shard),+
            }
            const COUNT: usize = [$(Shard::$shard),+].len();
            $(
                #[test]
                fn $shard() {
                    super::$run(Shard::$shard as usize, COUNT);
                }
            )+
        }
    };
}
pub(crate) use shards;

/// A name too long for any one line.
pub(crate) const LONG: &str = "Nguyễn Thị Phương Thảo ở lớp đại học có một cái tên rất dài";

/// Signed in, with a group `g:1` and a 1-1 chat `u:2` of long names, each holding a message of
/// the other side (`m1`) and one of mine (`m2`).
pub(crate) fn chats() -> (SharedModel, mpsc::Receiver<Command>) {
    let (model, commands) = crate::responsive_tests::signed_in_model();
    {
        let mut core = model.lock();
        core.apply(ClientEvent::ProfilesLoaded(vec![Profile {
            user_id: UserId::new("2"),
            display_name: LONG.into(),
            avatar_url: None,
        }]));
        core.apply(ClientEvent::ConversationsLoaded(vec![
            Conversation::new(
                ConvId::new("g:1"),
                ConversationKind::Group { member_count: 3 },
                LONG,
            ),
            Conversation::new(
                ConvId::new("u:2"),
                ConversationKind::Direct {
                    peer: UserId::new("2"),
                },
                LONG,
            ),
        ]));
        for conv in ["g:1", "u:2"] {
            let message = |n: i64, sender: &str, text: &str| IncomingMessage {
                server_id: MsgId::new(format!("m{n}")),
                local_id: None,
                sender: UserId::new(sender),
                ts: Timestamp(1_700_000_000_000 + n),
                body: MessageBody::Text(text.into()),
                reactions: Reactions::default(),
            };
            core.apply(ClientEvent::HistoryLoaded {
                conv: ConvId::new(conv),
                messages: vec![
                    message(
                        1,
                        "2",
                        "Một tin nhắn đủ dài để phải xuống dòng ở màn hình hẹp",
                    ),
                    message(
                        2,
                        "me",
                        "https://example.com/a-long-link-without-any-space-in-it",
                    ),
                ],
                has_older: false,
            });
        }
    }
    (model, commands)
}

/// The painted words of a frame with the centre of each, in paint order.
pub(crate) fn painted(output: &egui::FullOutput) -> Vec<(String, Pos2)> {
    fn walk(shape: &Shape, out: &mut Vec<(String, Pos2)>) {
        match shape {
            Shape::Text(t) => out.push((
                t.galley.text().to_owned(),
                t.pos + t.galley.rect.center().to_vec2(),
            )),
            Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for s in &output.shapes {
        walk(&s.shape, &mut out);
    }
    out
}

/// The painted words of a frame.
pub(crate) fn texts(output: &egui::FullOutput) -> Vec<String> {
    painted(output).into_iter().map(|(t, _)| t).collect()
}

/// The centre of the first painted text equal to `want`.
pub(crate) fn text_at(output: &egui::FullOutput, want: &str) -> Option<Pos2> {
    painted(output)
        .into_iter()
        .find(|(t, _)| t == want)
        .map(|(_, at)| at)
}

/// `n` frames with no input; the last one's output.
pub(crate) fn frames(bench: &mut Bench, n: usize) -> egui::FullOutput {
    let mut last = None;
    for _ in 0..n {
        last = Some(bench.run(Vec::new()).0);
    }
    last.expect("at least one frame")
}

/// A press and release of the primary button at `pos`, and the frames after it: modals and
/// drawers measure themselves on their first one.
pub(crate) fn click_at(bench: &mut Bench, pos: Pos2) -> egui::FullOutput {
    let button = |pressed| Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    bench.run(vec![Event::PointerMoved(pos), button(true)]);
    bench.run(vec![button(false)]);
    frames(bench, 3)
}

/// [`click_at`] the first painted text equal to `label`.
pub(crate) fn click(bench: &mut Bench, label: &str) -> egui::FullOutput {
    let output = frames(bench, 1);
    let pos = text_at(&output, label)
        .unwrap_or_else(|| panic!("{label:?} not painted: {:?}", texts(&output)));
    click_at(bench, pos)
}
