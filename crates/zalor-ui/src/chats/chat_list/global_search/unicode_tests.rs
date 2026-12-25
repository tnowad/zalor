//! Whatever is typed, and whatever was received: no cut inside a letter, on the whole way from
//! the box to the drawn results.

use zalor_model::search::{Query, snippet};
use zalor_model::{
    Account, ClientEvent, ConvId, Conversation, ConversationKind, IncomingMessage, MessageBody,
    MsgId, Reactions, State, Timestamp, UserId,
};

use crate::chat_list::ChatList;

const PIECES: &[&str] = &[
    "a",
    "b",
    "đ",
    "Đ",
    "ệ",
    "e\u{323}\u{302}",
    "\u{301}",
    "İ",
    "ﬃ",
    "ß",
    "ǅ",
    "한",
    "漢",
    "😀",
    "👨\u{200d}👩\u{200d}👧",
    "\u{200b}",
    "\u{feff}",
    " ",
    " ",
    "\u{a0}",
    "\u{3000}",
    "\u{2003}",
    "\t",
    ":",
    ":",
    "\"",
    "\"",
    "/",
    "-",
    "@",
    "from",
    "từ",
    "in",
    "trong",
    "type",
    "loại",
    "before",
    "trước",
    "is",
    "unread",
    "file",
    "link",
    "today",
    "1/2/2026",
    "http://x.vn",
    "cáo",
    "bao",
    "an",
];

struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        usize::try_from(self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 40).unwrap() % n
    }

    fn text(&mut self, most: usize) -> String {
        (0..1 + self.below(most))
            .map(|_| PIECES[self.below(PIECES.len())])
            .collect()
    }
}

#[test]
fn any_text_typed_and_received_is_searched_and_drawn() {
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    let mut state = State::new();
    state.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    let name = random.text(12);
    state.apply(ClientEvent::ConversationsLoaded(vec![Conversation::new(
        ConvId::new("g"),
        ConversationKind::Group { member_count: 3 },
        name,
    )]));
    for n in 0..60 {
        state.apply(ClientEvent::MessageReceived {
            conv: ConvId::new("g"),
            message: IncomingMessage {
                server_id: MsgId::new(n.to_string()),
                local_id: None,
                sender: UserId::new("lan"),
                ts: Timestamp(1_700_000_000_000 + i64::from(n)),
                body: MessageBody::Text(random.text(60)),
                reactions: Reactions::default(),
            },
        });
    }
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    crate::theme::apply(&ctx);
    let mut list = ChatList::default();
    let mut time = 0.0;
    let fixed = [
        "a\u{a0}b",
        "from:\u{3000}an",
        "a\u{2003}type:fi",
        "\u{a0}\"x\u{3000}in:\"nh",
    ];
    for round in 0..600 {
        let typed = fixed
            .get(round)
            .map_or_else(|| random.text(14), |&t| t.to_owned());
        let parsed = zalor_model::search_syntax::parse(&typed);
        for term in &parsed.terms {
            let _ = zalor_model::search_syntax::without(&typed, &term.raw);
        }
        let _ = crate::typed::suggestions(&state, &typed);
        if let Some(query) = Query::new(&typed) {
            let other = random.text(80);
            for text in [other.as_str(), typed.as_str()] {
                let (line, marks) = snippet(text, &query);
                for mark in marks.into_iter().chain(query.ranges(&line)) {
                    assert!(
                        line.get(mark.clone()).is_some(),
                        "{typed:?} {line:?} {mark:?}"
                    );
                }
            }
        }
        list.search = typed;
        for _ in 0..3 {
            time += 0.2;
            let input = egui::RawInput {
                time: Some(time),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                list.show(ui, &state);
            });
            out.textures_delta.clear();
        }
    }
}
