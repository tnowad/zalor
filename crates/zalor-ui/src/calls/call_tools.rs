//! What a running call offers beyond its buttons: the "Sound and notes" panel (mute everyone for
//! me, a volume per person, push to talk, how the connection is doing and what to do about it,
//! notes kept on this computer), the hold-to-talk button, the "you are muted" warning, and the
//! pause of a screen share while something private is on screen.

use std::time::{Duration, Instant};

use egui::{Context, Id, RichText, Ui, vec2};
use zalor_model::{
    Call, CallFigures, CallLink, CallNote, CallPhase, MAX_CALL_NOTE, MAX_PEER_VOLUME, State,
    Timestamp,
};

use crate::components::button::Button;
use crate::components::switch::Switch;
use crate::components::text_area::TextArea;
use crate::i18n::{t, tf};
use crate::model::ModelCore;
use crate::tokens::{overlay, pad, radius, space, status, text};
use crate::{input_mode, modal, theme};

/// A note is stored this long after the last key.
const SAVE_AFTER: Duration = Duration::from_secs(1);

fn request_id() -> Id {
    Id::unique("zalor-call-tools-request")
}

fn private_id() -> Id {
    Id::unique("zalor-private-on-screen")
}

/// Asks for the panel (from the call bar or the stage).
pub(crate) fn request(ctx: &Context) {
    ctx.data_mut(|d| d.insert_temp(request_id(), true));
}

/// Something that must not be in a shared picture was drawn: a password field, the hidden
/// chats.
pub(crate) fn mark_private(ctx: &Context) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| d.insert_temp(private_id(), pass));
}

/// Whether [`mark_private`] was called this pass or the last.
pub(crate) fn private_drawn(ctx: &Context) -> bool {
    let now = ctx.cumulative_pass_nr();
    ctx.data(|d| d.get_temp::<u64>(private_id()))
        .is_some_and(|pass| pass + 1 >= now)
}

/// The connection of a call in words, and what one can do about it.
pub(crate) fn connection_words(link: CallLink) -> (&'static str, &'static str) {
    let (what, todo) = match link {
        CallLink::Good => ("calltools.link_good", "calltools.link_good_todo"),
        CallLink::PeerUnstable => ("call.peer_unstable", "calltools.link_peer_todo"),
        CallLink::OwnUnstable => ("call.own_unstable", "calltools.link_own_todo"),
        CallLink::Reconnecting => ("call.reconnecting", "calltools.link_lost_todo"),
    };
    (t(what), t(todo))
}

/// The note being written.
struct Draft {
    note: CallNote,
    changed: Option<Instant>,
}

#[derive(Default)]
pub(crate) struct CallTools {
    open: bool,
    draft: Option<Draft>,
    /// The numbers behind the connection are shown.
    details: bool,
    /// When the held talk key was last said.
    talk_said: Option<Instant>,
    /// The talk key as of the last frame.
    space: SpaceHeld,
}

/// Space talks only if it was pressed for the open chat. Pressed while something lay over the
/// window or a widget had the keyboard, it stays that widget's until released, even when it
/// closes what it was pressed on.
#[derive(Default)]
struct SpaceHeld {
    was_free: bool,
    barred: bool,
}

impl SpaceHeld {
    /// Whether the key held now is the talk key.
    fn talks(&mut self, ctx: &Context) -> bool {
        // Behind a dialog or a viewer Space is not ours: it would open the microphone unseen.
        let free = crate::front::pane_has_input(ctx) && !ctx.egui_wants_keyboard_input();
        let (down, pressed) = ctx.input(|i| {
            (
                i.key_down(egui::Key::Space),
                i.key_pressed(egui::Key::Space),
            )
        });
        self.barred = down && (self.barred || !free || (pressed && !self.was_free));
        self.was_free = free;
        down && !self.barred
    }
}

impl CallTools {
    pub(crate) fn close(&mut self) {
        *self = Self::default();
    }

    /// Draws everything for this frame. `private`: the app shows something that must not be in
    /// a shared picture.
    pub(crate) fn show(
        &mut self,
        ctx: &Context,
        core: &mut ModelCore,
        now: Timestamp,
        private: bool,
    ) {
        let asked = ctx.data_mut(|d| d.remove_temp::<bool>(request_id())) == Some(true);
        let call = core
            .state()
            .call()
            .filter(|c| !matches!(c.phase, CallPhase::Incoming | CallPhase::Ending))
            .cloned();
        let Some(call) = call else {
            self.save(core);
            self.open = false;
            self.draft = None;
            return;
        };
        if call.call_id.is_none() {
            return;
        }
        self.open |= asked;
        pause_for_privacy(core, &call, private);
        self.push_to_talk(ctx, core, &call);
        warnings(ctx, core, &call);
        if self.open {
            self.panel(ctx, core, &call, now);
        }
        if self
            .draft
            .as_ref()
            .and_then(|d| d.changed)
            .is_some_and(|at| at.elapsed() >= SAVE_AFTER)
        {
            self.save(core);
        }
    }

    /// Stores the note if it changed.
    fn save(&mut self, core: &mut ModelCore) {
        if let Some(draft) = &mut self.draft
            && draft.changed.take().is_some()
        {
            let note = draft.note.clone();
            core.call_intent(|state| state.save_call_note(note));
        }
    }

    /// While muted with push to talk on: hold Space (outside a text field) or the button.
    fn push_to_talk(&mut self, ctx: &Context, core: &mut ModelCore, call: &Call) {
        // Followed also while it is no talk key: Space on the mute button mutes.
        let held_key = self.space.talks(ctx);
        let desk = core.state().call_desk();
        if !desk.push_to_talk || !call.muted {
            if desk.talking {
                core.call_intent(|state| state.set_talking(false));
            }
            return;
        }
        let mut held_button = false;
        egui::Area::new(Id::unique("zalor-call-talk"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_BOTTOM, vec2(0.0, -96.0))
            .show(ctx, |ui| {
                let label = if desk.talking {
                    t("calltools.talking")
                } else {
                    t("calltools.hold_to_talk")
                };
                let button = if desk.talking {
                    Button::primary(label)
                } else {
                    Button::secondary(label)
                };
                let response = button.show(ui);
                held_button = response.is_pointer_button_down_on();
            });
        let on = held_key || held_button;
        if on != desk.talking {
            core.call_intent(|state| state.set_talking(on));
            self.talk_said = Some(Instant::now());
        } else if on
            && self
                .talk_said
                .is_none_or(|at| at.elapsed() >= Duration::from_millis(100))
        {
            core.call_intent(State::keep_talking);
            self.talk_said = Some(Instant::now());
        }
        ctx.request_repaint_after(Duration::from_millis(100));
    }

    fn panel(&mut self, ctx: &Context, core: &mut ModelCore, call: &Call, now: Timestamp) {
        let started = call.connected_at.unwrap_or(now).millis();
        // A note begun before the call connected keeps its place.
        if !core.state().is_hidden(&call.conv)
            && self.draft.as_ref().is_none_or(|d| d.note.conv != call.conv)
        {
            let text = core.state().call_note(&call.conv, started).to_owned();
            self.draft = Some(Draft {
                note: CallNote {
                    conv: call.conv.clone(),
                    started,
                    outgoing: call.outgoing,
                    video: call.video,
                    text,
                },
                changed: None,
            });
        }
        let ((), closed) = modal::show(
            ctx,
            "zalor-call-tools",
            t("calltools.title"),
            420.0,
            true,
            |ui| {
                egui::Frame::new().inner_margin(pad::XL).show(ui, |ui| {
                    let room = (ui.ctx().content_rect().height() - 140.0).max(120.0);
                    egui::ScrollArea::vertical()
                        .max_height(room)
                        .show(ui, |ui| self.body(ui, core, call));
                });
            },
        );
        if closed {
            self.open = false;
            self.save(core);
        }
    }

    /// The numbers, only when asked for.
    fn figures(&mut self, ui: &mut Ui, figures: CallFigures) {
        let p = theme::palette(ui);
        let words = if self.details {
            t("calltools.details_hide")
        } else {
            t("calltools.details_show")
        };
        if Button::text(words).show(ui).clicked() {
            self.details = !self.details;
        }
        if !self.details {
            return;
        }
        let lost = figures.lost_percent.to_string();
        let delay = figures.delay_ms.to_string();
        let mut lines = vec![
            tf("calltools.figure_lost", &[("percent", &lost)]),
            tf("calltools.figure_delay", &[("ms", &delay)]),
        ];
        if let Some((width, height, fps, kbps)) = figures.video {
            lines.push(tf(
                "calltools.figure_video",
                &[
                    ("size", &format!("{width}x{height}")),
                    ("fps", &fps.to_string()),
                    ("kbps", &kbps.to_string()),
                ],
            ));
        }
        for line in lines {
            ui.label(RichText::new(line).color(p.text_secondary));
        }
    }

    fn body(&mut self, ui: &mut Ui, core: &mut ModelCore, call: &Call) {
        let p = theme::palette(ui);
        // Of a hidden chat neither names nor notes are shown.
        let hidden = core.state().is_hidden(&call.conv);
        let call = &crate::calls::call_bar::shown(core.state(), call.clone());
        let desk = core.state().call_desk();
        let heading = |ui: &mut Ui, words: &str| {
            ui.label(
                RichText::new(words)
                    .font(theme::semibold(text::BODY))
                    .color(p.text),
            );
        };
        if desk.output_unwatched {
            ui.label(RichText::new(t("calltools.output_unwatched")).color(p.text_secondary));
        }
        if call.group.is_some()
            && let Some(figures) = desk.figures
        {
            self.figures(ui, figures);
        }
        if call.group.is_none() && call.phase == CallPhase::Connected {
            let (what, todo) = connection_words(call.link);
            heading(ui, what);
            ui.label(RichText::new(todo).color(p.text_secondary));
            if let Some(figures) = desk.figures {
                self.figures(ui, figures);
            }
            if call.video && call.camera_on && call.link == CallLink::OwnUnstable {
                ui.add_space(space::S);
                if Button::secondary(t("call.camera_off")).show(ui).clicked() {
                    core.call_intent(|state| state.set_call_camera(false));
                }
            }
            ui.add_space(space::L);
        }
        let deaf = Switch::new(Id::unique("zalor-call-deafen"), desk.deafened).show_row(
            ui,
            t("calltools.deafen"),
            Some(t("calltools.deafen_hint")),
        );
        if deaf.clicked() {
            core.call_intent(|state| state.set_call_deafened(!desk.deafened));
        }
        let ptt = Switch::new(Id::unique("zalor-call-ptt"), desk.push_to_talk).show_row(
            ui,
            t("calltools.push_to_talk"),
            Some(t("calltools.push_to_talk_hint")),
        );
        if ptt.clicked() {
            let commands = core.state_mut().set_push_to_talk(!desk.push_to_talk);
            core.dispatch_all(commands);
        }
        ui.add_space(space::L);
        heading(ui, t("calltools.volume"));
        let people: Vec<(u32, String)> = match &call.group {
            Some(g) => g
                .in_call()
                .filter(|m| m.uid != 0)
                .map(|m| (m.uid, m.name.clone()))
                .collect(),
            None => vec![(0, call.peer_name.clone())],
        };
        for (uid, name) in people {
            let name = if name.is_empty() {
                t("group_call.member").to_owned()
            } else {
                name
            };
            let mut percent = desk.volume(uid);
            ui.add(egui::Label::new(RichText::new(&name).color(p.text_secondary)).truncate());
            ui.spacing_mut().interact_size.y = input_mode::target(ui.ctx(), 20.0);
            ui.spacing_mut().slider_width = (ui.available_width() - 64.0).clamp(80.0, 300.0);
            let slider = ui.add(
                egui::Slider::new(&mut percent, 0..=MAX_PEER_VOLUME)
                    .suffix("%")
                    .step_by(5.0),
            );
            let label = tf("calltools.volume_of", &[("name", &name)]);
            ui.ctx()
                .accesskit_node_builder(slider.id, |node| node.set_label(label));
            if slider.changed() {
                core.call_intent(|state| state.set_call_volume(uid, percent));
            }
        }
        if hidden {
            return;
        }
        ui.add_space(space::L);
        heading(ui, t("calltools.note"));
        ui.label(RichText::new(t("calltools.note_hint")).color(p.text_secondary));
        if let Some(draft) = &mut self.draft {
            let field = TextArea::new("zalor-call-note", t("calltools.note"), &mut draft.note.text)
                .rows(3)
                .char_limit(MAX_CALL_NOTE)
                .show(ui);
            if field.changed() {
                draft.changed = Some(Instant::now());
                ui.ctx().request_repaint_after(SAVE_AFTER);
            }
        }
    }
}

fn pause_for_privacy(core: &mut ModelCore, call: &Call, private: bool) {
    if call.sharing {
        core.call_intent(|state| state.set_share_paused(private));
    }
}

/// Short lines at the top: "you are muted" and "screen share paused".
fn warnings(ctx: &Context, core: &mut ModelCore, call: &Call) {
    let desk = core.state().call_desk();
    let paused = call.sharing && desk.share_paused;
    let muted = call.muted && desk.talking_muted;
    let held = desk.video_held && call.video && call.camera_on;
    // Said until the camera is on again.
    let camera_lost = desk.camera_lost && !call.camera_on;
    if !paused && !muted && !held && !camera_lost && !desk.output_lost && !desk.silent {
        return;
    }
    let width = (ctx.content_rect().width() - 2.0 * f32::from(pad::L)).min(420.0);
    egui::Area::new(Id::unique("zalor-call-warnings"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_BOTTOM, vec2(0.0, -148.0))
        .show(ctx, |ui| {
            ui.set_width(width);
            if desk.output_lost
                && line(
                    ui,
                    t("calltools.output_lost"),
                    Some(t("calltools.output_play")),
                )
            {
                core.call_intent(State::resume_sound);
            }
            if desk.silent && line(ui, t("calltools.silent"), Some(t("group_call.leave"))) {
                core.call_intent(State::hang_up);
            }
            if camera_lost {
                line(ui, t("calltools.camera_lost"), None);
            }
            if held {
                line(ui, t("calltools.video_held"), None);
            }
            if paused {
                line(ui, t("calltools.share_paused"), None);
            }
            if muted && line(ui, t("calltools.you_are_muted"), Some(t("call.unmute"))) {
                core.call_intent(|state| state.set_call_muted(false));
            }
        });
}

/// One warning, with an optional button; whether it was pressed.
fn line(ui: &mut Ui, words: &str, button: Option<&str>) -> bool {
    let mut pressed = false;
    egui::Frame::new()
        .fill(status::CAUTION)
        .corner_radius(radius::CARD)
        .inner_margin(egui::Margin::symmetric(pad::L, pad::S))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(RichText::new(words).color(overlay::FG)).wrap());
            if let Some(button) = button {
                pressed = Button::secondary(button).show(ui).clicked();
            }
        });
    ui.add_space(space::S);
    pressed
}

/// "You are sharing" wherever the call shows without its stage.
pub(crate) fn state_words(state: &State) -> Option<&'static str> {
    let call = state.call()?;
    let desk = state.call_desk();
    if call.sharing && desk.share_paused {
        Some(t("calltools.share_paused_short"))
    } else if desk.output_lost {
        Some(t("calltools.deafened"))
    } else if desk.video_held && call.camera_on && call.video {
        Some(t("calltools.video_held_short"))
    } else if desk.deafened {
        Some(t("calltools.deafened"))
    } else if desk.peer_speaking {
        Some(t("a11y.speaking"))
    } else {
        None
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_call_tools_fit() {
        let (model, _commands) = crate::test_support::chats();
        let mut core = model.lock();
        let call = Call {
            call_id: Some(1),
            conv: zalor_model::ConvId::new("u:2"),
            peer: zalor_model::UserId::new("2"),
            peer_name: crate::test_support::LONG.into(),
            outgoing: true,
            video: true,
            phase: CallPhase::Connected,
            connected_at: Some(Timestamp(1_000)),
            muted: true,
            peer_muted: false,
            camera_on: true,
            peer_camera_on: false,
            held: false,
            peer_held: false,
            link: CallLink::OwnUnstable,
            sharing: false,
            group: None,
        };
        let mut tools = CallTools {
            open: true,
            ..Default::default()
        };
        fits_a_finger("zalor-call-tools", |ui| {
            tools.panel(ui.ctx(), &mut core, &call, Timestamp(2_000));
        });
    }
}
