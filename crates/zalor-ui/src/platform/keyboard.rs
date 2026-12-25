//! What a text field takes, for the Android soft keyboard (`ime_bridge`). Elsewhere it has no
//! effect. A field that says nothing gets an ordinary text keyboard; passwords are known from
//! egui and need no hint.

use egui::Response;

/// The discriminants are the numbers `ImeView.java` knows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Sentences; Return is the Enter key, which submits a single-line field.
    #[default]
    Text = 0,
    /// The message composer: the soft keyboard's Return starts a new line and never sends.
    Message = 1,
    /// A query: no forced capitals or autocorrect, and a Search key.
    Search = 2,
    /// Codes, links and the like: no capitals, autocorrect or suggestions.
    Code = 3,
    /// Digits. In a password field, a numeric PIN.
    Number = 4,
    Phone = 5,
    /// `dd/mm/yyyy`. Date fields take words ("tomorrow"), so they ask for text.
    #[expect(dead_code, reason = "`ImeView.java` knows the number")]
    Date = 6,
    /// `HH:MM`.
    Time = 7,
}

/// Says what the `TextEdit` behind `response` takes. It holds for this pass only: say it each
/// time the field is added.
pub(crate) fn set(response: &Response, kind: Kind) {
    let pass = response.ctx.cumulative_pass_nr();
    response
        .ctx
        .data_mut(|d| d.insert_temp(response.id, (pass, kind)));
}

/// What was said of the widget `id` in this pass. An automatic id passes from one field to
/// another (a code, then a password), so what an earlier pass said does not count.
#[cfg(any(target_os = "android", test))]
pub(crate) fn of(ctx: &egui::Context, id: egui::Id) -> Kind {
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|d| d.get_temp::<(u64, Kind)>(id))
        .filter(|(said, _)| *said == pass)
        .map_or(Kind::Text, |(_, kind)| kind)
}

/// Makes a hardware keyboard's chords work where the windowing layer reports no modifiers
/// (Android): the keys get the held ones, the letters a chord would also type are dropped, and
/// the clipboard chords become egui's copy, cut and paste.
#[cfg(any(target_os = "android", test))]
pub(crate) fn with_modifiers(
    events: &mut Vec<egui::Event>,
    held: egui::Modifiers,
    clipboard: impl Fn() -> Option<String>,
) {
    use egui::{Event, Key};
    if held.is_none() {
        return;
    }
    for event in std::mem::take(events) {
        match event {
            // Ctrl+Alt is AltGr, which types.
            Event::Text(_) if held.ctrl && !held.alt => {}
            Event::Key {
                key,
                pressed,
                repeat,
                physical_key,
                ..
            } => {
                let chord = held.ctrl && !held.alt && pressed;
                match key {
                    Key::C if chord => events.push(Event::Copy),
                    Key::X if chord => events.push(Event::Cut),
                    Key::V if chord => events.extend(clipboard().map(Event::Paste)),
                    _ => events.push(Event::Key {
                        key,
                        physical_key,
                        pressed,
                        repeat,
                        modifiers: held,
                    }),
                }
            }
            other => events.push(other),
        }
    }
}

#[cfg(test)]
mod tests {
    use egui::{Event, Key, Modifiers};

    use super::with_modifiers;

    fn press(key: Key) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    #[test]
    fn chords_get_their_modifiers_and_type_nothing() {
        let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
        let mut events = vec![press(Key::F), Event::Text("f".into())];
        with_modifiers(&mut events, ctrl, || None);
        assert!(matches!(
            events.as_slice(),
            [Event::Key { key: Key::F, modifiers, .. }] if modifiers.command
        ));
        let mut events = vec![press(Key::C), press(Key::V)];
        with_modifiers(&mut events, ctrl, || Some("kept".into()));
        assert_eq!(events, [Event::Copy, Event::Paste("kept".into())]);
        // Shift alone still types.
        let mut events = vec![Event::Text("A".into())];
        with_modifiers(&mut events, Modifiers::SHIFT, || None);
        assert_eq!(events, [Event::Text("A".into())]);
    }
}
