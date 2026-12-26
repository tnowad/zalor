//! Coming back after the system ended the app: keeps the place ([`crate::resume`]) up to date
//! and takes the user back to it. The draft is the model's saved one; it is saved at once when
//! the window is left.

use zalor_model::ConvId;

use super::UiApp;
use crate::resume::{Place, keep, take};

impl UiApp {
    /// Once a frame.
    pub(crate) fn resume_frame(&mut self, ctx: &egui::Context) {
        if let Some(place) = take() {
            self.resume = Some(place);
        }
        let model = self.model.clone();
        let mut core = model.lock();
        let Some(account) = core
            .state()
            .account()
            .map(|a| a.user_id.as_str().to_owned())
        else {
            // Signed out: nothing of the account is to be kept. A place that still waits to be
            // restored stays.
            keep(self.resume.as_ref());
            return;
        };
        // Behind the lock nothing is opened.
        if !self.lock.is_locked()
            && let Some(place) = self.resume.take()
            && place.account == account
            && core.state().active().is_none()
        {
            let conv = ConvId::new(&place.conv);
            if core.state().conversation(&conv).is_some() && !core.state().is_hidden(&conv) {
                let commands = core.state_mut().open_conversation(&conv);
                core.dispatch_all(commands);
                if let Some((message, delta)) = place.at {
                    self.conversation.resume_at(&conv, message, delta);
                }
            }
        }
        let active = core
            .state()
            .active()
            .filter(|c| !core.state().is_hidden(c))
            .cloned();
        // Left: what was typed in the last moment is not to wait for a pause in typing.
        if ctx.input(|i| i.events.contains(&egui::Event::WindowFocused(false)))
            && let Some(conv) = core.state().active().cloned()
            // A bubble wrote in this box since: the window's copy is the older one.
            && !core.composer_elsewhere(&conv, zalor_model::SurfaceId::POPOUTS)
        {
            let composer = self.conversation.composer_mut();
            let command = composer.save_now(&conv, core.state_mut());
            core.dispatch_all(command);
        }
        if self.resume.is_some() {
            // Published again: the app may be ended once more before it has been gone back to.
            keep(self.resume.as_ref());
            return;
        }
        keep(
            active
                .map(|conv| Place {
                    account,
                    at: self.conversation.place(&conv, core.state()),
                    conv: conv.as_str().to_owned(),
                })
                .as_ref(),
        );
    }
}
