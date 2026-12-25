//! "Read aloud" on a message's menu. The voice is the system's own: the text never leaves this
//! computer. The menu leaves its request in egui's memory and the root pass hands it to the
//! desktop hooks ([`crate::DesktopHooks::speak`]).

use crate::i18n::t;

/// What the system voice is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Speech {
    /// There is no system voice (or no desktop, as on the web): the menu item is hidden.
    #[default]
    Unavailable,
    Idle,
    Speaking,
}

/// The longest text handed to the voice.
const MAX_CHARS: usize = 4000;

fn status_id() -> egui::Id {
    egui::Id::unique("zalor-speech-status")
}

fn request_id() -> egui::Id {
    egui::Id::unique("zalor-speech-request")
}

/// Passes a pending request to the app and remembers what its voice is doing.
pub(crate) fn sync(ctx: &egui::Context, hooks: &mut dyn crate::DesktopHooks) {
    if let Some(Some(request)) =
        ctx.data_mut(|d| d.remove_temp::<Option<Option<String>>>(request_id()))
    {
        hooks.speak(request);
    }
    let status = hooks.speech();
    ctx.data_mut(|d| d.insert_temp(status_id(), status));
}

/// "Read aloud" for `text`, or "Stop reading" while the voice speaks.
pub(crate) fn menu_item(ui: &mut egui::Ui, text: &str) {
    let status: Speech = ui
        .ctx()
        .data(|d| d.get_temp(status_id()))
        .unwrap_or_default();
    let request = match status {
        Speech::Idle
            if crate::components::menu::entry(ui, crate::icons::SPEAKER_HIGH, t("speech.read"))
                .clicked() =>
        {
            Some(text.chars().take(MAX_CHARS).collect::<String>())
        }
        Speech::Speaking
            if crate::components::menu::entry(ui, crate::icons::STOP, t("speech.stop"))
                .clicked() =>
        {
            None
        }
        _ => return,
    };
    ui.ctx()
        .data_mut(|d| d.insert_temp(request_id(), Some(request)));
    ui.ctx().request_repaint();
    ui.close();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Voice(Vec<Option<String>>);

    impl crate::DesktopHooks for Voice {
        fn speak(&mut self, text: Option<String>) {
            self.0.push(text);
        }
        fn speech(&mut self) -> Speech {
            Speech::Idle
        }
    }

    #[test]
    fn a_request_reaches_the_app_once() {
        let ctx = egui::Context::default();
        let mut voice = Voice::default();
        ctx.data_mut(|d| d.insert_temp(request_id(), Some(Some("hello".to_owned()))));
        sync(&ctx, &mut voice);
        sync(&ctx, &mut voice);
        assert_eq!(voice.0, [Some("hello".to_owned())]);
        assert_eq!(
            ctx.data(|d| d.get_temp::<Speech>(status_id())),
            Some(Speech::Idle)
        );
    }
}
