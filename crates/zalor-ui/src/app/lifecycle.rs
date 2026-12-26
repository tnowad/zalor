//! The window lifecycle: open, closed to the tray, shown again, quit.
//!
//! Pure state, no egui context, so it is unit-tested directly. [`crate::UiApp`] feeds it shell
//! requests, close requests and what the window system reports, and carries out the [`Effect`]s.
//!
//! Two surfaces (docs/architecture.md):
//! - [`Surface::Document`]: eframe runs a windowless root, and the UI lives in a document viewport
//!   that exists only while the window is open. Closing to the tray stops declaring it, which
//!   destroys the native window; showing declares it again, which creates a new one. This is the
//!   path on Wayland, Windows and macOS.
//! - [`Surface::Root`]: the root viewport is the window (X11, where eframe has no windowless root).
//!   Closing to the tray unmaps it with `Visible(false)`. If it cannot be hidden (a windowed root
//!   on Wayland, only if the windowless root failed to start), closing quits.

use egui::ViewportCommand;
use zalor_model::ConvId;

use crate::shell::ShellRequest;

/// How the UI owns its native window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    /// A document viewport under a windowless root: created on show, destroyed on close.
    Document,
    /// The root viewport is the window. `can_hide`: `Visible(false)` really unmaps it.
    Root { can_hide: bool },
}

/// What [`Lifecycle`] asks the UI to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Send this to the window: the root viewport, or the document while it is open.
    Window(ViewportCommand),
    /// Present this xdg-activation token for the window (Wayland's way to take focus).
    Activate(String),
    /// End the app: close the root viewport, and do not intercept that close.
    Exit,
}

/// What the window system says about the root window since it was last hidden.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mapping {
    /// No way to ask: a focus report is taken at its word.
    Unknown,
    /// Still mapped: the hide has not taken effect yet.
    Hiding,
    Unmapped,
    /// Mapped again by something else.
    Restored,
}

/// Whether the app is on its way out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Running,
    /// Quit was requested; closes are no longer intercepted and nothing reopens the window.
    Quitting,
}

pub struct Lifecycle {
    surface: Surface,
    phase: Phase,
    /// The window is open: the document is declared, or the root window is not hidden by us.
    open: bool,
    focused: bool,
    minimized: bool,
    /// The focus the window system last reported, to treat only a change to focused as a
    /// restore: right after hiding, a stale `focused: true` may still arrive.
    observed_focus: Option<bool>,
    mapping: Mapping,
    /// The activation token that came with the request being handled, for `show` to use.
    token: Option<String>,
}

zalo_redact::redacted_debug!(struct Lifecycle { open, focused, minimized, observed_focus });

impl Lifecycle {
    /// The window starts open.
    pub fn new(surface: Surface) -> Self {
        Self {
            surface,
            phase: Phase::Running,
            open: true,
            focused: false,
            minimized: false,
            observed_focus: None,
            mapping: Mapping::Unknown,
            token: None,
        }
    }

    pub fn surface(&self) -> Surface {
        self.surface
    }

    /// The window exists (document) or is mapped (root).
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Quit was requested; closes are no longer intercepted.
    pub fn is_quitting(&self) -> bool {
        self.phase == Phase::Quitting
    }

    /// Open and not minimized.
    pub fn visible(&self) -> bool {
        self.open && !self.minimized
    }

    /// Visible and with keyboard focus.
    pub fn focused(&self) -> bool {
        self.visible() && self.focused
    }

    fn can_hide(&self) -> bool {
        match self.surface {
            Surface::Document => true,
            Surface::Root { can_hide } => can_hide,
        }
    }

    /// Whether the root window is really mapped, asked while it is hidden. `None`: no way to
    /// know.
    pub fn set_mapped(&mut self, mapped: Option<bool>) {
        self.mapping = match (mapped, self.mapping) {
            (None, _) => Mapping::Unknown,
            (Some(false), _) => Mapping::Unmapped,
            (Some(true), Mapping::Unmapped | Mapping::Restored) => Mapping::Restored,
            (Some(true), _) => Mapping::Hiding,
        };
    }

    /// Updates what the window system reports. `None` means unknown (for example `minimized` on
    /// Wayland) and keeps the previous value.
    ///
    /// When the window gains the focus, returns the effect that withdraws a request for
    /// attention: not every X11 window manager clears the urgency hint itself. A hidden window
    /// found restored is shown instead: winit unmaps one it still holds to be hidden.
    pub fn observe(&mut self, focused: Option<bool>, minimized: Option<bool>) -> Option<Effect> {
        if let Some(minimized) = minimized {
            self.minimized = minimized;
        }
        if let Some(focused) = focused {
            // Focus reported for a hidden window that has not been mapped again is a late event,
            // not a restore. It also must not stop a later, real one from counting as a change.
            let restored = matches!(self.mapping, Mapping::Unknown | Mapping::Restored);
            let focused = focused && (self.open || restored);
            if focused
                && self.observed_focus == Some(false)
                && !self.open
                && matches!(self.surface, Surface::Root { .. })
            {
                // A hidden root window restored by the window manager. (A closed document has
                // no window to restore.)
                self.open = true;
                self.minimized = false;
                self.observed_focus = Some(true);
                self.focused = true;
                return Some(Effect::Window(ViewportCommand::Visible(true)));
            }
            let gained = focused && self.open && self.observed_focus != Some(true);
            self.observed_focus = Some(focused);
            self.focused = focused && self.open;
            if gained {
                return Some(Effect::Window(ViewportCommand::RequestUserAttention(
                    egui::UserAttentionType::Reset,
                )));
            }
        }
        None
    }

    /// Something was just notified. A window that is there without the focus (another one has
    /// it, another workspace, minimized) asks for attention; with none (closed to the tray)
    /// there is nothing to mark.
    fn attention(&self) -> Vec<Effect> {
        if !self.open || self.focused() {
            return Vec::new();
        }
        vec![Effect::Window(ViewportCommand::RequestUserAttention(
            egui::UserAttentionType::Informational,
        ))]
    }

    fn show(&mut self) -> Vec<Effect> {
        let token = self.token.take();
        let was_open = self.open;
        self.open = true;
        self.minimized = false;
        match self.surface {
            Surface::Document if !was_open => {
                // Declaring the document creates a new window, which the compositor focuses.
                self.focused = false;
                self.observed_focus = None;
                Vec::new()
            }
            Surface::Document => {
                let mut effects = vec![
                    Effect::Window(ViewportCommand::Minimized(false)),
                    Effect::Window(ViewportCommand::Focus),
                ];
                effects.extend(token.map(Effect::Activate));
                effects
            }
            Surface::Root { .. } => {
                let mut effects = vec![
                    Effect::Window(ViewportCommand::Visible(true)),
                    Effect::Window(ViewportCommand::Minimized(false)),
                    Effect::Window(ViewportCommand::Focus),
                ];
                effects.extend(token.map(Effect::Activate));
                effects
            }
        }
    }

    /// `show`, plus a request for attention when the window was already open but is not the
    /// focused one. Wayland's `Focus` is a no-op in winit, so without this a second launch
    /// would do nothing visible; the compositor turns the request into urgency or, if it
    /// allows, focus.
    fn raise(&mut self) -> Vec<Effect> {
        let attention = self.open && self.visible() && !self.focused();
        let mut effects = self.show();
        if attention {
            effects.push(Effect::Window(ViewportCommand::RequestUserAttention(
                egui::UserAttentionType::Informational,
            )));
        }
        effects
    }

    fn hide(&mut self) -> Vec<Effect> {
        if !self.can_hide() {
            log::info!("this window cannot be hidden here; leaving it shown");
            return Vec::new();
        }
        self.open = false;
        self.focused = false;
        self.mapping = Mapping::Unknown;
        match self.surface {
            // Not declaring the document any more destroys its window.
            Surface::Document => Vec::new(),
            Surface::Root { .. } => vec![Effect::Window(ViewportCommand::Visible(false))],
        }
    }

    fn quit(&mut self) -> Vec<Effect> {
        self.phase = Phase::Quitting;
        vec![Effect::Exit]
    }

    /// Handles a request from the tray, a notification or another instance. Opening a
    /// conversation is left to the caller, which owns the model; it gets the conversation back.
    pub fn request(&mut self, request: ShellRequest) -> (Vec<Effect>, Option<ConvId>) {
        if self.is_quitting() {
            return (Vec::new(), None);
        }
        if let ShellRequest::ActivationToken(token) = request {
            self.token = Some(token);
            return (Vec::new(), None);
        }
        // Not the user's doing: a token waiting for its request stays.
        if request == ShellRequest::Attention {
            return (self.attention(), None);
        }
        let outcome = self.handle(request);
        // A token belongs to the request right after it; one that was not used is stale.
        self.token = None;
        outcome
    }

    fn handle(&mut self, request: ShellRequest) -> (Vec<Effect>, Option<ConvId>) {
        match request {
            // A notification's Accept: the app answers the call in the model; the window comes up.
            ShellRequest::Show | ShellRequest::AnswerCall { .. } | ShellRequest::Launch(_) => {
                (self.show(), None)
            }
            ShellRequest::Raise => (self.raise(), None),
            ShellRequest::Hide => (self.hide(), None),
            ShellRequest::ToggleVisible => {
                if self.visible() {
                    (self.hide(), None)
                } else {
                    (self.show(), None)
                }
            }
            ShellRequest::OpenConversation(conv) => (self.show(), Some(conv)),
            ShellRequest::Quit => (self.quit(), None),
            ShellRequest::ActivationToken(_)
            | ShellRequest::Attention
            | ShellRequest::DeclineCall { .. }
            | ShellRequest::MarkRead(_)
            | ShellRequest::Reply { .. }
            | ShellRequest::LockApp
            | ShellRequest::ToggleCallMute => (Vec::new(), None),
        }
    }

    /// The user closed the window. `close_to_tray` says whether the app wants to stay in the
    /// tray (setting on and a tray icon shown); it is only asked when it matters.
    pub fn close_requested(&mut self, close_to_tray: impl FnOnce() -> bool) -> Vec<Effect> {
        if self.is_quitting() {
            // Already on the way out; let the close happen.
            return Vec::new();
        }
        if self.can_hide() && close_to_tray() {
            let mut effects = Vec::new();
            if matches!(self.surface, Surface::Root { .. }) {
                effects.push(Effect::Window(ViewportCommand::CancelClose));
            }
            effects.extend(self.hide());
            return effects;
        }
        match self.surface {
            // The root window's own close ends the app; nothing to add.
            Surface::Root { .. } => {
                self.phase = Phase::Quitting;
                Vec::new()
            }
            Surface::Document => {
                self.open = false;
                self.quit()
            }
        }
    }

    /// The document window could not be created. With a tray the app stays there (and a later
    /// Show tries again); without one there is no way back, so it quits.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn open_failed(&mut self, has_tray: bool) -> Vec<Effect> {
        self.open = false;
        self.focused = false;
        if has_tray || self.is_quitting() {
            Vec::new()
        } else {
            self.quit()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const X11: Surface = Surface::Root { can_hide: true };

    fn focused_document() -> Lifecycle {
        let mut l = Lifecycle::new(Surface::Document);
        l.observe(Some(true), Some(false));
        assert!(l.visible() && l.focused());
        l
    }

    #[test]
    fn document_open_close_to_tray_show_quit() {
        let mut l = focused_document();

        // Close with close-to-tray: no commands, the document is no longer declared.
        assert_eq!(l.close_requested(|| true), []);
        assert!(!l.is_open() && !l.visible() && !l.focused());
        assert!(!l.is_quitting());
        // A stale focus report from the destroyed window does not bring it back.
        l.observe(Some(true), None);
        assert!(!l.is_open() && !l.focused());

        // Tray "Show": declared again, which creates a new window; focus comes from it.
        assert_eq!(l.request(ShellRequest::Show), (vec![], None));
        assert!(l.is_open() && l.visible() && !l.focused());
        l.observe(Some(true), Some(false));
        assert!(l.focused());

        // Show while open raises and focuses the existing window.
        let (effects, _) = l.request(ShellRequest::Show);
        assert!(effects.contains(&Effect::Window(ViewportCommand::Focus)));

        // Quit from the tray ends the app, with or without a window.
        assert_eq!(l.request(ShellRequest::Quit), (vec![Effect::Exit], None));
        assert!(l.is_quitting());
        // Nothing reopens it on the way out, and its close is not intercepted.
        assert_eq!(l.request(ShellRequest::Show), (vec![], None));
        assert_eq!(l.close_requested(|| true), []);
    }

    #[test]
    fn quit_while_closed() {
        let mut l = focused_document();
        l.close_requested(|| true);
        assert_eq!(l.request(ShellRequest::Quit), (vec![Effect::Exit], None));
        assert!(!l.is_open());
    }

    #[test]
    fn activation_while_closed_reopens() {
        // A second launch sends Show.
        let mut l = focused_document();
        l.close_requested(|| true);
        let (effects, conv) = l.request(ShellRequest::Show);
        assert_eq!((effects, conv), (vec![], None));
        assert!(l.is_open());
    }

    #[test]
    fn notification_click_while_closed_reopens_with_the_conversation() {
        let mut l = focused_document();
        l.close_requested(|| true);
        let (effects, conv) = l.request(ShellRequest::OpenConversation(ConvId::new("g")));
        assert_eq!(effects, []);
        assert_eq!(conv, Some(ConvId::new("g")));
        assert!(l.is_open());
    }

    #[test]
    fn close_without_tray_quits() {
        let mut l = focused_document();
        assert_eq!(l.close_requested(|| false), [Effect::Exit]);
        assert!(l.is_quitting() && !l.is_open());

        let mut l = Lifecycle::new(X11);
        assert_eq!(l.close_requested(|| false), []);
        assert!(l.is_quitting());
    }

    #[test]
    fn tray_toggle() {
        let mut l = focused_document();
        assert_eq!(l.request(ShellRequest::ToggleVisible), (vec![], None));
        assert!(!l.is_open());
        l.request(ShellRequest::ToggleVisible);
        assert!(l.is_open());
        // Minimized counts as not visible, so the toggle restores it.
        l.observe(None, Some(true));
        let (effects, _) = l.request(ShellRequest::ToggleVisible);
        assert!(effects.contains(&Effect::Window(ViewportCommand::Minimized(false))));
        assert!(l.visible());
    }

    #[test]
    fn root_window_hides_with_visible_false() {
        let mut l = Lifecycle::new(X11);
        l.observe(Some(true), Some(false));
        assert_eq!(
            l.close_requested(|| true),
            [
                Effect::Window(ViewportCommand::CancelClose),
                Effect::Window(ViewportCommand::Visible(false)),
            ]
        );
        assert!(!l.visible());
        // A stale "focused" right after hiding does not count as a restore.
        l.observe(Some(true), None);
        assert!(!l.visible());
        let (effects, _) = l.request(ShellRequest::Show);
        assert_eq!(effects[0], Effect::Window(ViewportCommand::Visible(true)));
        assert!(effects.contains(&Effect::Window(ViewportCommand::Focus)));
        assert!(l.visible());

        // Hidden, then restored by the window manager: focus lost, then gained.
        l.request(ShellRequest::Hide);
        l.observe(Some(false), None);
        l.observe(Some(true), None);
        assert!(l.visible() && l.focused());

        // Quit from the tray closes the root, and that close is not intercepted.
        assert_eq!(l.request(ShellRequest::Quit), (vec![Effect::Exit], None));
        assert_eq!(l.close_requested(|| true), []);
    }

    #[test]
    fn late_focus_events_on_a_hidden_root_window_do_not_reopen_it() {
        let mut l = Lifecycle::new(X11);
        l.observe(Some(true), Some(false));
        l.request(ShellRequest::Hide);
        // The hide has not reached the window system yet.
        l.set_mapped(Some(true));
        l.observe(Some(false), None);
        assert_eq!(l.observe(Some(true), None), None);
        assert!(!l.is_open());
        // Focus out, then in again, while the window stays unmapped.
        l.set_mapped(Some(false));
        l.observe(Some(false), None);
        assert_eq!(l.observe(Some(true), None), None);
        assert!(!l.is_open() && !l.focused());
        assert_eq!(l.request(ShellRequest::Attention), (vec![], None));
        // So the first toggle shows it.
        let (effects, _) = l.request(ShellRequest::ToggleVisible);
        assert_eq!(effects[0], Effect::Window(ViewportCommand::Visible(true)));

        // Something else maps the window: a restore, though winit kept reporting focus.
        l.request(ShellRequest::Hide);
        l.set_mapped(Some(false));
        l.observe(Some(true), None);
        l.set_mapped(Some(true));
        assert_eq!(
            l.observe(Some(true), None),
            Some(Effect::Window(ViewportCommand::Visible(true)))
        );
        assert!(l.visible() && l.focused());
    }

    #[test]
    fn root_window_that_cannot_hide_quits_on_close() {
        let mut l = Lifecycle::new(Surface::Root { can_hide: false });
        let mut asked = false;
        assert_eq!(
            l.close_requested(|| {
                asked = true;
                true
            }),
            []
        );
        assert!(!asked, "close-to-tray is not even considered");
        assert!(l.is_quitting());

        let mut l = Lifecycle::new(Surface::Root { can_hide: false });
        assert_eq!(l.request(ShellRequest::Hide), (vec![], None));
        assert!(l.is_open());
    }

    #[test]
    fn a_token_is_used_by_the_next_request_that_shows_the_window_and_then_gone() {
        let mut l = Lifecycle::new(Surface::Document);
        let token = || ShellRequest::ActivationToken("tok".into());
        assert_eq!(l.request(token()), (vec![], None));
        let (effects, _) = l.request(ShellRequest::Raise);
        assert!(effects.contains(&Effect::Activate("tok".into())));
        let (effects, _) = l.request(ShellRequest::Show);
        assert!(!effects.iter().any(|e| matches!(e, Effect::Activate(_))));
        // A request that does not show the window drops it: it must not leak into the next one.
        l.request(token());
        l.request(ShellRequest::MarkRead(ConvId::new("a")));
        let (effects, _) = l.request(ShellRequest::Show);
        assert!(!effects.iter().any(|e| matches!(e, Effect::Activate(_))));
        // Notification clicks carry it too.
        l.request(token());
        let (effects, conv) = l.request(ShellRequest::OpenConversation(ConvId::new("g")));
        assert!(effects.contains(&Effect::Activate("tok".into())));
        assert_eq!(conv, Some(ConvId::new("g")));
        // The root surface (X11 / windowed root) takes it the same way.
        let mut l = Lifecycle::new(Surface::Root { can_hide: true });
        l.request(token());
        let (effects, _) = l.request(ShellRequest::Raise);
        assert!(effects.contains(&Effect::Activate("tok".into())));
    }

    #[test]
    fn raise_asks_for_attention_only_when_the_window_is_up_but_not_focused() {
        let attention = Effect::Window(ViewportCommand::RequestUserAttention(
            egui::UserAttentionType::Informational,
        ));
        // Focused already: nothing more than `show` does.
        let mut l = Lifecycle::new(X11);
        l.observe(Some(true), Some(false));
        let (effects, _) = l.request(ShellRequest::Raise);
        assert!(!effects.contains(&attention));
        // Open, not focused (another window has the focus): the compositor is asked.
        l.observe(Some(false), None);
        let (effects, _) = l.request(ShellRequest::Raise);
        assert_eq!(effects.last(), Some(&attention));
        // Hidden to the tray: showing it creates the window, no attention needed.
        l.request(ShellRequest::Hide);
        let (effects, _) = l.request(ShellRequest::Raise);
        assert!(!effects.contains(&attention));
        // A launch intent shows the window like Show.
        l.request(ShellRequest::Hide);
        let launch = ShellRequest::Launch(crate::shell::LaunchIntent::NewMessage);
        assert_eq!(l.request(launch), (l_show_effects(), None));
    }

    fn l_show_effects() -> Vec<Effect> {
        Lifecycle::new(X11).show()
    }

    #[test]
    fn a_notice_marks_only_an_open_window_without_the_focus_until_it_gets_it() {
        let ask = Effect::Window(ViewportCommand::RequestUserAttention(
            egui::UserAttentionType::Informational,
        ));
        let clear = Effect::Window(ViewportCommand::RequestUserAttention(
            egui::UserAttentionType::Reset,
        ));
        for surface in [Surface::Document, X11] {
            let mut l = Lifecycle::new(surface);
            assert_eq!(l.observe(Some(true), Some(false)), Some(clear.clone()));
            // Looked at: nothing to ask for, and nothing new to clear.
            assert_eq!(l.request(ShellRequest::Attention), (vec![], None));
            assert_eq!(l.observe(Some(true), None), None);
            assert_eq!(l.observe(Some(false), None), None);
            assert_eq!(
                l.request(ShellRequest::Attention),
                (vec![ask.clone()], None)
            );
            assert_eq!(l.observe(Some(true), None), Some(clear.clone()));
            // Minimized: the task bar lights up, and the window stays where it is.
            l.observe(Some(false), Some(true));
            assert_eq!(
                l.request(ShellRequest::Attention),
                (vec![ask.clone()], None)
            );
            assert!(!l.visible());
            // Closed to the tray: not opened again.
            l.request(ShellRequest::Hide);
            assert_eq!(l.request(ShellRequest::Attention), (vec![], None));
            assert!(!l.is_open());
        }
        // A notice between a click's token and its request does not lose the token.
        let mut l = Lifecycle::new(X11);
        l.request(ShellRequest::ActivationToken("tok".into()));
        l.request(ShellRequest::Attention);
        let (effects, _) = l.request(ShellRequest::Show);
        assert!(effects.contains(&Effect::Activate("tok".into())));
    }

    #[test]
    fn failed_open_stays_in_tray_or_quits() {
        let mut l = Lifecycle::new(Surface::Document);
        assert_eq!(l.open_failed(true), []);
        assert!(!l.is_open() && !l.is_quitting());
        // Show tries again.
        l.request(ShellRequest::Show);
        assert!(l.is_open());

        let mut l = Lifecycle::new(Surface::Document);
        assert_eq!(l.open_failed(false), [Effect::Exit]);
        assert!(l.is_quitting());
    }
}
