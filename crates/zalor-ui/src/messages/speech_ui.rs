//! "Read aloud" on a message's menu. The voice is the system's own: the text never leaves this
//! computer. The menu leaves its request in egui's memory and the root pass hands it to the
//! desktop hooks ([`crate::DesktopHooks::speak`]), or where they have no voice (Android) to the
//! platform ([`crate::platform::Platform::speak`]). Reading stops when the app locks, when the
//! account changes and when the hidden chat it came from is left.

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

/// Set once a reading was asked for, with the hidden chat it came from if it did.
fn private_id() -> egui::Id {
    egui::Id::unique("zalor-speech-private")
}

/// Passes a pending request to the app and remembers what its voice is doing. `private` is the
/// chat in view when it is a hidden one.
pub(crate) fn sync(
    ctx: &egui::Context,
    hooks: &mut dyn crate::DesktopHooks,
    private: Option<&zalor_model::ConvId>,
) {
    // The desktop's voice where it has one, or else the platform's.
    let platform = if hooks.speech() == Speech::Unavailable {
        crate::platform::get()
    } else {
        None
    };
    let mut speak = |text: Option<String>| match &platform {
        Some(platform) => platform.speak(text.as_deref()),
        None => hooks.speak(text),
    };
    if let Some(Some(request)) =
        ctx.data_mut(|d| d.remove_temp::<Option<Option<String>>>(request_id()))
    {
        let from = private.map(|c| c.as_str().to_owned());
        ctx.data_mut(|d| d.insert_temp(private_id(), from));
        speak(request);
    } else if let Some(from) = ctx
        .data(|d| d.get_temp::<Option<String>>(private_id()))
        .flatten()
        && private.is_none_or(|c| c.as_str() != from)
    {
        ctx.data_mut(|d| d.remove::<Option<String>>(private_id()));
        speak(None);
    }
    let status = match &platform {
        Some(platform) => platform.speech(),
        None => hooks.speech(),
    };
    ctx.data_mut(|d| d.insert_temp(status_id(), status));
}

/// Stops whatever is being read, and forgets what was asked for.
pub(crate) fn stop(ctx: &egui::Context, hooks: Option<&mut (dyn crate::DesktopHooks + '_)>) {
    // Not by the last status seen: a reading just started may not have shown there yet.
    let asked = ctx.data_mut(|d| {
        d.remove::<Option<Option<String>>>(request_id());
        d.remove_temp::<Option<String>>(private_id())
    });
    if asked.is_none() {
        return;
    }
    if let Some(platform) = crate::platform::get() {
        platform.speak(None);
    }
    if let Some(hooks) = hooks {
        hooks.speak(None);
    }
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
        sync(&ctx, &mut voice, None);
        sync(&ctx, &mut voice, None);
        assert_eq!(voice.0, [Some("hello".to_owned())]);
        assert_eq!(
            ctx.data(|d| d.get_temp::<Speech>(status_id())),
            Some(Speech::Idle)
        );
    }

    #[test]
    fn leaving_the_hidden_chat_stops_the_reading() {
        let ctx = egui::Context::default();
        let mut voice = Voice::default();
        let hidden = zalor_model::ConvId::new("h");
        ctx.data_mut(|d| d.insert_temp(request_id(), Some(Some("secret".to_owned()))));
        sync(&ctx, &mut voice, Some(&hidden));
        sync(&ctx, &mut voice, Some(&hidden));
        assert_eq!(voice.0.len(), 1);
        sync(&ctx, &mut voice, None);
        sync(&ctx, &mut voice, None);
        assert_eq!(voice.0, [Some("secret".to_owned()), None]);
    }
}
