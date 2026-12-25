//! What somebody new sees in the real window: the two hints where they belong, and an empty
//! chat list that says why it is empty. With `ZALOR_SNAPSHOT_DIR` set, the pictures are saved.

use egui::{Rect, Shape, pos2, vec2};
use zalor_model::{ConnectionState, Preview};

use super::*;
use crate::i18n::t;
use crate::snapshot_tests::{Canvas, Textures};

const SIZES: [[u16; 2]; 3] = [[320, 568], [360, 800], [1280, 800]];

struct Window {
    rig: Rig,
    ctx: egui::Context,
    size: [u16; 2],
    time: f64,
    textures: Textures,
    shapes: Vec<egui::epaint::ClippedShape>,
    _marks: tempfile::TempDir,
}

impl Window {
    fn new(size: [u16; 2]) -> Self {
        let marks = tempfile::tempdir().expect("a folder");
        // Signed in before, and this version's news already told.
        for (name, text) in [
            (crate::diagnostics::welcome::WELCOMED, "1".to_owned()),
            (
                crate::diagnostics::welcome::SEEN_VERSION,
                crate::diagnostics::welcome::mark(),
            ),
        ] {
            crate::diagnostics::save_in(marks.path(), name, &text);
        }
        let mut rig = Rig::new();
        rig.app.keep_marks_in(marks.path().to_owned());
        rig.signed_in();
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        Self {
            rig,
            ctx,
            size,
            time: 0.0,
            textures: Textures::default(),
            shapes: Vec::new(),
            _marks: marks,
        }
    }

    fn screen(&self) -> Rect {
        let [w, h] = self.size.map(f32::from);
        Rect::from_min_size(pos2(0.0, 0.0), vec2(w, h))
    }

    fn settle(&mut self) {
        for _ in 0..8 {
            self.rig.pump();
            self.time += 0.05;
            let input = egui::RawInput {
                screen_rect: Some(self.screen()),
                time: Some(self.time),
                ..Default::default()
            };
            let mut out = self.ctx.run_ui(input, |ui| self.rig.app.draw(ui));
            self.textures.apply(
                out.textures_delta
                    .set
                    .iter()
                    .map(|(id, ds)| (id, ds.as_slice())),
            );
            out.textures_delta.clear();
            self.shapes = out.shapes;
        }
    }

    /// Whether `words` are painted, every line of them inside the window.
    fn says(&self, key: &'static str) -> bool {
        fn find(shape: &Shape, words: &str) -> Option<Rect> {
            match shape {
                Shape::Text(t) if t.galley.text() == words && !t.galley.elided => {
                    Some(t.galley.rect.translate(t.pos.to_vec2()))
                }
                Shape::Vec(v) => v.iter().find_map(|s| find(s, words)),
                _ => None,
            }
        }
        let at = self.shapes.iter().find_map(|s| find(&s.shape, t(key)));
        if let Some(at) = at {
            assert!(
                self.screen().expand(0.5).contains_rect(at),
                "{key} runs out of {:?}: {at:?}",
                self.size
            );
        }
        at.is_some()
    }

    fn save(&self, name: &str) {
        let Some(dir) = std::env::var_os("ZALOR_SNAPSHOT_DIR") else {
            return;
        };
        let primitives = self.ctx.tessellate(self.shapes.clone(), 1.0);
        let [w, h] = self.size;
        let fill = crate::theme::palette_of(false).surface;
        let mut canvas = Canvas::new([usize::from(w), usize::from(h)], fill);
        canvas.draw(&primitives, &self.textures);
        canvas.save(&std::path::Path::new(&dir).join(format!("words-{name}-{w}x{h}.png")));
    }
}

fn one_chat() -> ClientEvent {
    let mut chat = Conversation::new(
        ConvId::new("u:lan"),
        ConversationKind::Direct {
            peer: UserId::new("lan"),
        },
        "Lan",
    );
    chat.last_activity = Timestamp(1_700_000_000_000);
    chat.last_message = Some(Preview {
        sender: UserId::new("lan"),
        text: "Mai đi cà phê không?".into(),
        ts: chat.last_activity,
    });
    ClientEvent::ConversationsLoaded(vec![chat])
}

/// The hint's words for the pointer in use.
fn hint(of: &[&'static str; 2], window: &Window) -> bool {
    of.iter().any(|key| window.says(key))
}

#[test]
fn each_hint_shows_in_its_place() {
    let chats = ["words.hint_chats", "words.hint_chats_touch"];
    let message = ["words.hint_message", "words.hint_message_touch"];
    for size in SIZES {
        let mut window = Window::new(size);
        window.rig.events.send(one_chat());
        window.settle();
        assert!(hint(&chats, &window), "{size:?}");
        window.save("hint-list");
        {
            let model = window.rig.app.model();
            let commands = model
                .lock()
                .state_mut()
                .open_conversation(&ConvId::new("u:lan"));
            drop(commands);
        }
        window.settle();
        assert!(hint(&message, &window), "{size:?}");
        window.save("hint-chat");
    }
}

#[test]
fn an_empty_list_says_why() {
    for size in SIZES {
        for (connection, key, name) in [
            (
                ConnectionState::Connecting,
                "words.chats_loading",
                "loading",
            ),
            (ConnectionState::Offline, "words.chats_offline", "offline"),
        ] {
            let mut window = Window::new(size);
            // Reported as connecting first: a client's first word is not "offline".
            window
                .rig
                .events
                .send(ClientEvent::Connection(ConnectionState::Connecting));
            window.rig.events.send(ClientEvent::Connection(connection));
            window.settle();
            assert!(window.says(key), "{size:?} {name}");
            window.save(name);
        }
    }
}
