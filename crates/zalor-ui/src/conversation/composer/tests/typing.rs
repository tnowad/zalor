//! What input methods send, played at the composer as it is in the app: with the input ordered by
//! [`crate::platform::typing`]. Each test says whose sequence it is.

use egui::text::{CCursor, CCursorRange};
use egui::text_edit::TextEditState;

use super::*;
use crate::platform::typing::TypingOrder;

impl Rig {
    fn typing() -> Self {
        let rig = Self::new();
        rig.ctx.add_plugin(TypingOrder::default());
        rig
    }

    /// One batch of input, then as many empty frames as it takes to apply all of it.
    fn batch(&mut self, conv: &str, events: Vec<Event>) -> Vec<ComposerOutput> {
        let mut out = self.frame(conv, events);
        for _ in 0..8 {
            out.extend(self.frame(conv, vec![]));
        }
        out
    }

    fn caret(&self, at: usize) {
        let mut state = TextEditState::load(&self.ctx, input_id()).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(CCursorRange::one(CCursor::new(at))));
        state.store(&self.ctx, input_id());
    }

    fn select(&self, from: usize, to: usize) {
        let mut state = TextEditState::load(&self.ctx, input_id()).unwrap_or_default();
        state.cursor.set_char_range(Some(CCursorRange::two(
            CCursor::new(from),
            CCursor::new(to),
        )));
        state.store(&self.ctx, input_id());
    }
}

fn typed(t: &str) -> Event {
    Event::Text(t.into())
}

fn commit(t: &str) -> Event {
    Event::Ime(ImeEvent::Commit(t.into()))
}

fn press(k: Key) -> Event {
    key(k, Modifiers::NONE)
}

fn sent_texts(out: &[ComposerOutput]) -> Vec<String> {
    out.iter()
        .filter_map(|o| match o {
            ComposerOutput::Send { text, .. } => Some(text.text.clone()),
            _ => None,
        })
        .collect()
}

/// `UniKey` and `EVKey` take letters back and type new ones, as fast as they can.
#[test]
fn backspaces_and_new_letters_in_one_frame() {
    let mut rig = Rig::typing();
    rig.batch("u:2", vec![]);
    // "tieengs" in Telex, as the letters and their corrections arrive.
    rig.batch(
        "u:2",
        vec![
            typed("t"),
            typed("i"),
            typed("e"),
            press(Key::Backspace),
            typed("ê"),
            typed("n"),
            typed("g"),
            press(Key::Backspace),
            press(Key::Backspace),
            press(Key::Backspace),
            typed("ế"),
            typed("n"),
            typed("g"),
        ],
    );
    assert_eq!(rig.text("u:2"), "tiếng");
}

/// A fast typist, or a key forwarded by ibus-bamboo: the word and Enter in one frame.
#[test]
fn enter_right_behind_the_letters_sends_all_of_them() {
    let mut rig = Rig::typing();
    rig.batch("u:2", vec![]);
    let out = rig.batch(
        "u:2",
        vec![
            typed("chà"),
            press(Key::Backspace),
            typed("ào"),
            press(Key::Enter),
            typed("x"),
        ],
    );
    assert_eq!(sent_texts(&out), ["chào"]);
    assert_eq!(
        rig.text("u:2"),
        "x",
        "what came after Enter is the next one"
    );
}

/// ibus and fcitx with preedit: Enter commits the word and is passed on.
#[test]
fn enter_while_composing_finishes_the_word_and_nothing_else() {
    let mut rig = Rig::typing();
    rig.batch("u:2", vec![]);
    rig.batch("u:2", vec![preedit("chao")]);
    rig.batch("u:2", vec![preedit("chào")]);
    let out = rig.batch("u:2", vec![preedit(""), commit("chào"), press(Key::Enter)]);
    assert!(sent_texts(&out).is_empty());
    assert_eq!(rig.text("u:2"), "chào", "no line break either");
    // The next Enter sends.
    let out = rig.batch("u:2", vec![press(Key::Enter)]);
    assert_eq!(sent_texts(&out), ["chào"]);
    // Also when the input method passes Enter on without committing first.
    rig.batch("u:2", vec![preedit("ơi")]);
    let out = rig.batch("u:2", vec![press(Key::Enter)]);
    assert!(sent_texts(&out).is_empty());
}

#[test]
fn a_composition_taken_back_letter_by_letter_leaves_enter_alone() {
    let mut rig = Rig::typing();
    rig.batch("u:2", vec![typed("ơi ")]);
    rig.batch("u:2", vec![preedit("a")]);
    rig.batch("u:2", vec![preedit("")]);
    let out = rig.batch("u:2", vec![press(Key::Enter)]);
    assert_eq!(sent_texts(&out), ["ơi "]);
}

#[test]
fn composing_in_the_middle_of_a_word_and_over_a_selection() {
    let mut rig = Rig::typing();
    rig.batch("u:2", vec![typed("ngon ngữ")]);
    // After the "o" of "ngon".
    rig.caret(3);
    rig.batch("u:2", vec![press(Key::Backspace), preedit("ô")]);
    rig.batch("u:2", vec![commit("ôn")]);
    rig.batch("u:2", vec![press(Key::Delete)]);
    assert_eq!(rig.text("u:2"), "ngôn ngữ");
    rig.select(5, 8);
    rig.batch("u:2", vec![preedit("t")]);
    rig.batch("u:2", vec![preedit("từ"), commit("từ")]);
    assert_eq!(rig.text("u:2"), "ngôn từ");
}

#[test]
fn undo_waits_for_the_word() {
    let mut rig = Rig::typing();
    rig.batch("u:2", vec![typed("xin ")]);
    rig.batch("u:2", vec![preedit("chao")]);
    rig.batch("u:2", vec![key(Key::Z, Modifiers::COMMAND)]);
    rig.batch("u:2", vec![preedit("chào")]);
    rig.batch("u:2", vec![commit("chào")]);
    assert_eq!(rig.text("u:2"), "xin chào");
}

/// Letters with Ctrl reach the composer only after what was typed before them.
#[test]
fn a_shortcut_right_behind_the_letters_acts_on_all_of_them() {
    let mut rig = Rig::typing();
    rig.batch("u:2", vec![]);
    rig.batch(
        "u:2",
        vec![
            typed("đậm"),
            key(Key::A, Modifiers::COMMAND),
            key(Key::B, Modifiers::COMMAND),
        ],
    );
    assert_eq!(rig.text("u:2"), "đậm");
    let styles = rig.composer.drafts[&ConvId::new("u:2")].styles();
    assert!(styles.iter().all(|s| s.bold), "{styles:?}");
}

#[test]
fn a_mention_is_picked_for_the_whole_query() {
    let mut rig = Rig::typing();
    rig.batch("g:1", vec![]);
    // Composing: the list's keys are the input method's.
    rig.batch("g:1", vec![typed("@")]);
    rig.batch("g:1", vec![preedit("bì")]);
    let out = rig.batch("g:1", vec![commit("bình"), press(Key::Enter)]);
    assert!(sent_texts(&out).is_empty());
    assert_eq!(rig.text("g:1"), "@bình");
    // Enter behind the last letters picks who they say, and sends nothing.
    let out = rig.batch(
        "g:1",
        vec![press(Key::Backspace), typed("h"), press(Key::Enter)],
    );
    assert!(sent_texts(&out).is_empty());
    assert_eq!(rig.text("g:1"), "@Trần Bình ");
}

#[test]
fn emoji_search_takes_the_committed_word() {
    let mut rig = Rig::typing();
    rig.batch("u:2", vec![typed(":")]);
    rig.batch("u:2", vec![preedit("cuoi")]);
    let out = rig.batch("u:2", vec![commit("cười"), press(Key::Enter)]);
    assert!(sent_texts(&out).is_empty());
    assert_eq!(rig.text("u:2"), ":cười");
}

#[test]
fn another_chat_in_the_middle_of_a_word_takes_nothing_of_it() {
    let mut rig = Rig::typing();
    rig.batch("g:1", vec![typed("chung ")]);
    rig.batch("g:1", vec![preedit("vuô")]);
    rig.batch("u:2", vec![]);
    assert_eq!(rig.text("u:2"), "");
    assert_eq!(rig.text("g:1"), "chung vuô");
}

#[test]
fn line_breaks_keep_their_place_among_the_letters() {
    let mut rig = Rig::typing();
    rig.batch("u:2", vec![]);
    rig.batch(
        "u:2",
        vec![
            typed("một"),
            key(Key::Enter, Modifiers::SHIFT),
            typed("hai"),
            key(Key::Enter, Modifiers::SHIFT),
            typed("ba"),
        ],
    );
    assert_eq!(rig.text("u:2"), "một\nhai\nba");
}

/// Laban Key and Gboard reach egui through zalor's bridge as deletions around the cursor.
#[test]
fn deleting_around_the_cursor() {
    let mut rig = Rig::typing();
    rig.batch("u:2", vec![typed("xin chao ban")]);
    rig.caret(8);
    rig.batch(
        "u:2",
        vec![
            Event::Ime(ImeEvent::DeleteSurroundingBytes {
                before_bytes: 2,
                after_bytes: 0,
            }),
            typed("ào"),
        ],
    );
    assert_eq!(rig.text("u:2"), "xin chào ban");
}
