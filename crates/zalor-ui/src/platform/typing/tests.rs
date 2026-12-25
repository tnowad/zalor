use egui::{Event, ImeEvent, Key, Modifiers, RawInput};

use super::TypingOrder;

fn press(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

/// What each frame gets of `events`, sent at once.
fn frames(events: Vec<Event>) -> Vec<Vec<Event>> {
    let ctx = egui::Context::default();
    ctx.add_plugin(TypingOrder::default());
    let mut first = Some(events);
    let mut seen = Vec::new();
    loop {
        let input = RawInput {
            events: first.take().unwrap_or_default(),
            ..RawInput::default()
        };
        let mut got = Vec::new();
        ctx.run_ui(input, |ui| got = ui.input(|i| i.events.clone()))
            .textures_delta
            .clear();
        if got.is_empty() {
            return seen;
        }
        seen.push(got);
    }
}

#[test]
fn a_frame_is_cut_only_where_order_matters() {
    let text = |t: &str| Event::Text(t.into());
    let back = press(Key::Backspace, Modifiers::NONE);
    let enter = press(Key::Enter, Modifiers::NONE);
    // Typing and correcting stays one frame: no delay.
    let edits = vec![text("a"), back.clone(), text("á"), back.clone(), text("à")];
    let got = frames(edits.clone());
    assert_eq!((got.len(), got[0].len()), (1, edits.len()));
    assert_eq!(
        frames(vec![text("a"), enter.clone(), text("b"), back.clone()]),
        [
            vec![text("a")],
            vec![enter.clone()],
            vec![text("b"), back.clone()]
        ]
    );
    let down = press(Key::ArrowDown, Modifiers::NONE);
    // Held keys are marked as repeats, so only their number is compared.
    let got = frames(vec![down.clone(), down, enter.clone()]);
    assert_eq!(got.iter().map(Vec::len).collect::<Vec<_>>(), [1, 1, 1]);
    // AltGr types; its key and letter are not parted.
    let altgr = Modifiers::COMMAND | Modifiers::ALT;
    let letter = vec![text("a"), press(Key::E, altgr), text("€")];
    assert_eq!(frames(letter.clone()), [letter]);
    // Nothing composed: Enter after a commit of nothing stays.
    let commit = Event::Ime(ImeEvent::Commit(String::new()));
    assert_eq!(
        frames(vec![commit.clone(), enter.clone()]),
        [vec![commit, enter]]
    );
}
