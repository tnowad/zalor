//! The call UI: the incoming-call prompt (a modal with accept and decline, "voice only" for a
//! video call, our camera's preview, and for a group call the group, who invites and who is in
//! it) and, during a call, the in-call bar with the peer, the state or duration, the camera
//! (video calls), mute and hang up. Drawn while [`zalor_model::State::call`] is set; the
//! pictures of a video call and the group call grid are [`crate::video_view`]. Without a call,
//! [`ongoing`] shows the "group call in progress" banner of the open group with its join
//! buttons.

use crate::i18n::{t, tf};
use crate::tokens::{overlay, status};
use crate::tokens::{pad, radius, size, space, text};
use egui::{Button, Color32, Context, RichText, TextureHandle, Ui, vec2};
use zalor_model::{
    Call, CallLink, CallMemberOutcome, CallPhase, CallProblem, ConvId, ScreenSource, State,
    Timestamp, UserId, format_duration,
};

use crate::{avatar, icons, input_mode, modal, theme};

/// What the user asked for in the call bar.
#[derive(Clone, PartialEq, Eq)]
pub enum CallAction {
    /// The system's page about this app, to allow what it was refused.
    AppSettings,
    Answer,
    /// Answer a video call with the camera off.
    AnswerVoiceOnly,
    Decline,
    HangUp,
    Mute(bool),
    /// Hold or resume the 1-1 call.
    Hold(bool),
    /// Our camera on or off (video calls).
    Camera(bool),
    /// Join a group call that is going on (`video`: with the camera).
    Join {
        call_id: u32,
        video: bool,
    },
    /// Share a screen or window, or stop (`None`).
    ShareScreen(Option<ScreenSource>),
    /// Open the "add members" picker of a group call.
    OpenAddMembers,
    /// Make the call that did not get through again.
    CallAgain,
    /// Close the "call again" bar and record a voice message instead.
    LeaveVoiceMessage,
    DismissCallAgain,
    /// Ring a member of the group call who did not join once more.
    RingAgain(UserId),
    DismissOutcomes,
    /// The answer to "turn up the volume?".
    Volume(bool),
    /// Move the call to its own small window.
    PopOut,
    /// Mute a group member here, or stop.
    Silence {
        uid: u32,
        on: bool,
    },
    /// Send a picture of the peer's video to the chat.
    Snapshot,
    /// Open the "Sound and notes" panel.
    OpenTools,
}

// Without whom a member action names.
zalo_redact::redacted_debug!(
    enum CallAction {
        AppSettings,
        Answer,
        AnswerVoiceOnly,
        Decline,
        HangUp,
        Mute,
        Hold,
        Camera,
        Join,
        ShareScreen,
        OpenAddMembers,
        CallAgain,
        LeaveVoiceMessage,
        DismissCallAgain,
        RingAgain,
        DismissOutcomes,
        Volume,
        PopOut,
        Silence,
        Snapshot,
        OpenTools,
    }
);

/// The picture of the caller, from the profile the model knows.
pub(crate) fn peer_picture<'a>(state: &'a State, call: &Call) -> Option<&'a str> {
    state
        .profile(&call.peer)
        .and_then(|p| p.avatar_url.as_deref())
}

/// The state line: "Calling…", "Ringing…", "1:05", ...
pub fn status_text(call: &Call, now: Timestamp) -> String {
    if let Some(g) = &call.group
        && call.phase == CallPhase::Connected
    {
        let n = g.in_call().count();
        if n == 0 {
            return tf(
                "group_call.waiting",
                &[("time", &format_duration(call.elapsed_secs(now)))],
            );
        }
        return tf(
            "group_call.status",
            &[
                ("time", &format_duration(call.elapsed_secs(now))),
                ("n", &(n + 1).to_string()),
            ],
        );
    }
    match call.phase {
        CallPhase::Dialing => t("call.calling").to_owned(),
        CallPhase::Ringing => t("call.ringing").to_owned(),
        CallPhase::Incoming => match (call.group.is_some(), call.video) {
            (true, true) => t("group_call.incoming_video").to_owned(),
            (true, false) => t("group_call.incoming").to_owned(),
            (false, true) => t("call.incoming_video").to_owned(),
            (false, false) => t("call.incoming_voice").to_owned(),
        },
        CallPhase::Connecting => t("common.connecting").to_owned(),
        CallPhase::Connected => {
            let time = format_duration(call.elapsed_secs(now));
            let note = match (call.held, call.peer_held, call.link) {
                (true, _, _) => Some("call.on_hold"),
                (false, true, _) => Some("call.held_by_peer"),
                (false, false, CallLink::Good) => None,
                (false, false, CallLink::PeerUnstable) => Some("call.peer_unstable"),
                (false, false, CallLink::OwnUnstable) => Some("call.own_unstable"),
                (false, false, CallLink::Reconnecting) => Some("call.reconnecting"),
            };
            match note {
                Some(key) => format!("{time} · {}", t(key)),
                None => time,
            }
        }
        CallPhase::Ending => t("call.ending").to_owned(),
    }
}

pub(crate) fn filled(text: &str, fill: Color32) -> Button<'static> {
    Button::new(
        RichText::new(text.to_owned())
            .color(overlay::FG)
            .font(theme::semibold(text::BODY)),
    )
    .fill(fill)
    .corner_radius(radius::PILL)
    .min_size(vec2(96.0, 32.0))
}

/// [`filled`], tall enough for a finger on a touchscreen.
fn call_button(ui: &Ui, text: &str, fill: Color32) -> Button<'static> {
    filled(text, fill).min_size(vec2(96.0, input_mode::target(ui.ctx(), 32.0)))
}

/// `call` as the window may show it: a hidden chat's call (or any, while the hidden chats are
/// not known) says neither who calls nor who is in it, like its notification.
pub(crate) fn shown(state: &State, mut call: Call) -> Call {
    if state.is_hidden(&call.conv) {
        "Zalo".clone_into(&mut call.peer_name);
        // Nothing to look a picture up by.
        call.conv = ConvId::new("");
        call.peer = UserId::new("");
        if let Some(group) = &mut call.group {
            "Zalo".clone_into(&mut group.title);
            group.inviter.clear();
            for member in &mut group.members {
                member.name.clear();
            }
        }
    }
    call
}

/// Draws the call UI for `call`: the incoming-call prompt as a modal, otherwise the in-call bar
/// as a top panel of `ui`.
pub fn show(
    ui: &mut Ui,
    state: &State,
    call: &Call,
    now: Timestamp,
    preview: Option<&TextureHandle>,
) -> Option<CallAction> {
    let action = if call.phase == CallPhase::Incoming {
        incoming(ui.ctx(), state, call, now, preview)
    } else {
        bar(ui, call, now, crate::calls::call_tools::state_words(state))
    };
    // The duration (and the ringing state) change without client events.
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(500));
    action
}

/// Under the call's bar while the system does not let zalor use the microphone.
pub(crate) fn microphone_off(ui: &mut Ui) -> Option<CallAction> {
    let mut action = None;
    let p = theme::palette(ui);
    strip(ui, "zalor-call-mic-off", |ui, narrow| {
        two_parts(
            ui,
            narrow,
            |ui| {
                let text = RichText::new(t("call.mic_off")).color(p.on_primary);
                ui.add(egui::Label::new(text).wrap());
            },
            |ui| {
                if ui
                    .add(call_button(ui, t("call.open_settings"), overlay::FILL))
                    .clicked()
                {
                    action = Some(CallAction::AppSettings);
                }
            },
        );
    });
    action
}

/// "Turn up the volume?" under the call's bar, in a noisy place.
pub(crate) fn volume_offer(ui: &mut Ui) -> Option<CallAction> {
    let mut action = None;
    let p = theme::palette(ui);
    strip(ui, "zalor-call-volume", |ui, narrow| {
        two_parts(
            ui,
            narrow,
            |ui| {
                let text = RichText::new(t("call.boost_ask")).color(p.on_primary);
                ui.add(egui::Label::new(text).wrap());
            },
            |ui| {
                if ui
                    .add(call_button(ui, t("call.boost"), status::ACCEPT))
                    .clicked()
                {
                    action = Some(CallAction::Volume(true));
                }
                if ui
                    .add(call_button(ui, t("common.cancel"), overlay::FILL))
                    .clicked()
                {
                    action = Some(CallAction::Volume(false));
                }
            },
        );
    });
    action
}

/// Moves the call to its small window, where the system has windows.
fn pop_out_button(ui: &mut Ui, action: &mut Option<CallAction>) {
    if crate::calls::pop_out::available(ui.ctx())
        && ui
            .add(call_button(ui, t("call.pop_out"), overlay::FILL))
            .on_hover_text(t("call.pop_out_tip"))
            .clicked()
    {
        *action = Some(CallAction::PopOut);
    }
}

/// The in-call bar: accent fill, white text, mute and hang up.
/// What beside the status says how the call is: the call tools' word, and that we share.
fn state_marks(ui: &mut Ui, call: &Call, note: Option<&str>, on: egui::Color32) {
    if let Some(note) = note {
        ui.label(RichText::new(note).color(on));
    }
    if call.sharing {
        sending_mark(ui, Sending::Screen);
    }
}

#[expect(clippy::too_many_lines, reason = "the bar's buttons in order")]
fn bar(ui: &mut Ui, call: &Call, now: Timestamp, note: Option<&str>) -> Option<CallAction> {
    let mut action = None;
    let p = theme::palette(ui);
    strip(ui, "zalor-call-bar", |ui, narrow| {
        let on = p.on_primary;
        two_parts(
            ui,
            narrow,
            |ui| {
                let icon = if call.video {
                    icons::VIDEO_CAMERA
                } else {
                    icons::PHONE
                };
                ui.label(RichText::new(icon).size(size::ICON).color(on));
                let status = status_text(call, now);
                let name = RichText::new(&call.peer_name)
                    .font(theme::semibold(text::SUBTITLE))
                    .color(on);
                if narrow {
                    ui.label(name);
                } else {
                    // A long name gives way, so that the time stays in sight.
                    let font = egui::TextStyle::Body.resolve(ui.style());
                    let after = ui
                        .painter()
                        .layout_no_wrap(status.clone(), font, on)
                        .size()
                        .x;
                    let room = (ui.available_width() - after - space::M).max(0.0);
                    ui.scope(|ui| {
                        ui.set_max_width(room);
                        ui.label(name);
                    });
                }
                ui.label(RichText::new(status).color(on));
                state_marks(ui, call, note, on);
                if call.peer_muted && call.phase == CallPhase::Connected {
                    ui.label(
                        RichText::new(format!("{} {}", icons::MICROPHONE_SLASH, t("call.muted")))
                            .color(on.gamma_multiply(0.8)),
                    )
                    .on_hover_text(t("call.peer_muted_tip"));
                }
            },
            |ui| {
                if call.phase == CallPhase::Ending {
                    ui.spinner();
                    return;
                }
                if ui
                    .add(call_button(ui, t("call.hang_up"), status::DECLINE))
                    .clicked()
                {
                    action = Some(CallAction::HangUp);
                }
                if mute_button(ui, call) {
                    action = Some(CallAction::Mute(!call.muted));
                }
                if !call.video && call.phase == CallPhase::Connected {
                    speaker_button(ui);
                }
                pop_out_button(ui, &mut action);
                if ui
                    .add(call_button(ui, t("calltools.title"), overlay::FILL))
                    .clicked()
                {
                    action = Some(CallAction::OpenTools);
                }
                if call.group.is_none() && call.phase == CallPhase::Connected {
                    let (label, fill) = if call.held {
                        (t("call.resume"), overlay::CONTROL_BG)
                    } else {
                        (t("call.hold"), overlay::FILL)
                    };
                    if ui.add(call_button(ui, label, fill)).clicked() {
                        action = Some(CallAction::Hold(!call.held));
                    }
                }
                if call.group.is_some()
                    && call.phase == CallPhase::Connected
                    && ui
                        .add(call_button(ui, t("group_call.add"), overlay::FILL))
                        .clicked()
                {
                    action = Some(CallAction::OpenAddMembers);
                }
                if call.video {
                    let (label, fill) = if call.camera_on {
                        (t("call.camera_off"), overlay::FILL)
                    } else {
                        (t("call.camera_on"), overlay::CONTROL_BG)
                    };
                    if ui
                        .add(call_button(ui, label, fill))
                        .on_hover_text(t("call.camera_tip"))
                        .clicked()
                    {
                        action = Some(CallAction::Camera(!call.camera_on));
                    }
                } else if call.group.is_none() {
                    // Zalo PC greys this out too: no voice-to-video switch is known on the
                    // wire (docs/re/calls.md §9.7).
                    ui.add_enabled(false, call_button(ui, t("call.camera"), overlay::FILL))
                        .on_disabled_hover_text(t("call.no_video_switch"));
                }
            },
        );
    });
    action
}

/// What of ours the other side sees in `call`, if anything: the shared screen (which takes the
/// camera's place) or the camera.
fn sending(call: &Call) -> Option<Sending> {
    match call.phase {
        CallPhase::Incoming | CallPhase::Ending => None,
        _ if call.sharing => Some(Sending::Screen),
        _ if call.video && call.camera_on => Some(Sending::Camera),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sending {
    Camera,
    Screen,
}

/// The red mark that our camera or screen is being sent.
fn sending_mark(ui: &mut Ui, what: Sending) {
    let (icon, key) = match what {
        Sending::Camera => (icons::VIDEO_CAMERA, "call.lock_camera_on"),
        Sending::Screen => (icons::SELECTION, "call.lock_sharing_on"),
    };
    egui::Frame::new()
        .fill(status::DECLINE)
        .corner_radius(radius::CARD)
        .inner_margin(egui::Margin::symmetric(pad::M, pad::XXS))
        .show(ui, |ui| {
            ui.set_max_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(icon).color(overlay::FG));
                ui.label(
                    RichText::new(t(key))
                        .font(theme::semibold(text::BODY))
                        .color(overlay::FG),
                );
            });
        });
}

/// The bar of a call on the lock screen: the state or duration, hang up (decline while it rings),
/// mute and the loudspeaker. While our camera or screen is being sent it says so and can stop it;
/// nothing here starts either again. It takes no [`State`] and draws neither a name nor a
/// picture: what is locked stays hidden, and a call that rings is answered after unlocking.
/// `waiting`: the call was accepted from its notification and is answered after the unlock.
pub fn locked(ui: &mut Ui, call: &Call, now: Timestamp, waiting: bool) -> Option<CallAction> {
    let mut action = None;
    let p = theme::palette(ui);
    strip(ui, "zalor-lock-call-bar", |ui, narrow| {
        two_parts(
            ui,
            narrow,
            |ui| {
                let icon = if call.video {
                    icons::VIDEO_CAMERA
                } else {
                    icons::PHONE
                };
                ui.label(RichText::new(icon).size(size::ICON).color(p.on_primary));
                ui.label(RichText::new(status_text(call, now)).color(p.on_primary));
                if waiting {
                    ui.label(
                        RichText::new(t("call.lock_waiting"))
                            .font(theme::semibold(text::BODY))
                            .color(p.on_primary),
                    );
                }
                if let Some(what) = sending(call) {
                    // A box does not wrap as words do: give it a line of its own.
                    if theme::text_scale() > 1.0 {
                        ui.end_row();
                    }
                    sending_mark(ui, what);
                }
            },
            |ui| {
                if call.phase == CallPhase::Ending {
                    ui.spinner();
                    return;
                }
                if call.phase == CallPhase::Incoming {
                    if ui
                        .add(call_button(ui, t("call.decline"), status::DECLINE))
                        .clicked()
                    {
                        action = Some(CallAction::Decline);
                    }
                    return;
                }
                if ui
                    .add(call_button(ui, t("call.hang_up"), status::DECLINE))
                    .clicked()
                {
                    action = Some(CallAction::HangUp);
                }
                if mute_button(ui, call) {
                    action = Some(CallAction::Mute(!call.muted));
                }
                if let Some(what) = sending(call) {
                    let (label, stop) = match what {
                        Sending::Camera => ("call.camera_off", CallAction::Camera(false)),
                        Sending::Screen => ("call.stop_sharing", CallAction::ShareScreen(None)),
                    };
                    if ui.add(call_button(ui, t(label), status::DECLINE)).clicked() {
                        action = Some(stop);
                    }
                }
                if !call.video && call.phase == CallPhase::Connected {
                    speaker_button(ui);
                }
            },
        );
    });
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(500));
    action
}

/// Mute or unmute our microphone. Returns whether it was clicked.
fn mute_button(ui: &mut Ui, call: &Call) -> bool {
    let (label, fill) = if call.muted {
        (t("call.unmute"), overlay::CONTROL_BG)
    } else {
        (t("call.mute"), overlay::FILL)
    };
    ui.add(call_button(ui, label, fill))
        .on_hover_text(t("call.mute_tip"))
        .clicked()
}

/// The outputs of a call with a headset: a menu in place of the loudspeaker switch.
fn route_menu(ui: &mut Ui, routes: &crate::calls::AudioRoutes) -> bool {
    let (current, all) = (routes.list)();
    if all.len() <= 2 {
        return false;
    }
    let button = ui.add(call_button(ui, t("call.audio_output"), overlay::CONTROL_BG));
    egui::Popup::menu(&button).show(|ui| {
        crate::components::touch_rows(ui);
        let options: Vec<_> = all.iter().map(|r| (Some(*r), t(r.label_key()))).collect();
        let mut picked = current;
        crate::components::radio::show(ui, "audio_route", &options, &mut picked);
        if let Some(route) = picked.filter(|_| picked != current) {
            (routes.pick)(route);
        }
    });
    true
}

/// The loudspeaker switch of a voice call, on platforms that have one.
fn speaker_button(ui: &mut Ui) {
    if crate::calls::audio_routes().is_some_and(|routes| route_menu(ui, routes)) {
        return;
    }
    let Some(platform) = crate::calls::call_controls() else {
        return;
    };
    let on = (platform.speaker_on)();
    let (label, fill) = if on {
        (t("call.speaker_off"), overlay::CONTROL_BG)
    } else {
        (t("call.speaker_on"), overlay::FILL)
    };
    if ui.add(call_button(ui, label, fill)).clicked() {
        (platform.set_speaker)(!on);
    }
}

/// Below this width a call strip puts its text above its buttons.
const NARROW_STRIP: f32 = 640.0;

/// A call's strip across the top of `ui`: one row, or in a narrow window as tall as what `body`
/// draws (it is told which).
fn strip(ui: &mut Ui, id: &'static str, body: impl FnOnce(&mut Ui, bool)) {
    let narrow = ui.available_width() < NARROW_STRIP;
    let fill = theme::palette(ui).primary_fill;
    let margin = if narrow {
        egui::Margin::symmetric(pad::M, pad::S)
    } else {
        egui::Margin::symmetric(pad::XL, 0)
    };
    let panel =
        egui::Panel::top((id, narrow)).frame(egui::Frame::new().fill(fill).inner_margin(margin));
    let panel = if narrow {
        panel
    } else {
        panel.exact_size(44.0)
    };
    panel.show(ui, |ui| {
        if narrow {
            body(ui, true);
        } else {
            ui.horizontal_centered(|ui| body(ui, false));
        }
    });
}

/// `text` on the left and `buttons` (added right to left) on the right, or one above the other.
fn two_parts(ui: &mut Ui, narrow: bool, text: impl FnOnce(&mut Ui), buttons: impl FnOnce(&mut Ui)) {
    if narrow {
        ui.horizontal_wrapped(text);
        let row = egui::vec2(ui.available_width(), input_mode::target(ui.ctx(), 30.0));
        let layout = egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(true);
        // Enlarged text: right to left wraps past the edge, so the buttons go left to right.
        if theme::text_scale() > 1.0 {
            ui.horizontal_wrapped(buttons);
        } else {
            ui.allocate_ui_with_layout(row, layout, buttons);
        }
    } else {
        // The buttons first: the words have what they leave, and are cut to it.
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            buttons(ui);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                text(ui);
            });
        });
    }
}

/// Accept, decline and the like: a row, or one above another where the words of one do not
/// fit its share of the row (large text in a narrow window).
fn answer_buttons(
    ui: &mut Ui,
    buttons: Vec<(&str, egui::Color32, CallAction)>,
) -> Option<CallAction> {
    let count = f32::from(u8::try_from(buttons.len()).unwrap_or(1));
    // A narrow window squeezes the three of a video call, inside a margin.
    let room = ui.available_width() - 24.0;
    let gap = if room < count * 96.0 + (count - 1.0) * 16.0 {
        8.0
    } else {
        16.0
    };
    let each = ((room - (count - 1.0) * gap) / count).min(96.0);
    let font = theme::semibold(text::BODY);
    let fits = buttons.iter().all(|(words, ..)| {
        let galley = ui.painter().layout_no_wrap(
            (*words).to_owned(),
            font.clone(),
            egui::Color32::PLACEHOLDER,
        );
        galley.size().x + 2.0 * ui.spacing().button_padding.x <= each
    });
    let height = input_mode::target(ui.ctx(), 32.0);
    let mut pressed = None;
    let draw = |ui: &mut Ui, size: egui::Vec2| {
        for (words, fill, action) in buttons {
            let mut response = ui.add(filled(words, fill).min_size(size));
            if action == CallAction::AnswerVoiceOnly {
                response = response.on_hover_text(t("call.voice_only_tip"));
            }
            if response.clicked() {
                pressed = Some(action);
            }
        }
    };
    if fits {
        ui.horizontal(|ui| {
            let width = count * each + (count - 1.0) * gap;
            ui.add_space((ui.available_width() - width).max(0.0) / 2.0);
            ui.spacing_mut().item_spacing.x = gap;
            draw(ui, vec2(each, height));
        });
    } else {
        ui.spacing_mut().item_spacing.y = space::S;
        draw(ui, vec2(room, height));
    }
    pressed
}

/// The incoming-call prompt: who calls (for a group call: the group, who invites and who is in
/// it), our camera's preview for a video call, accept and decline.
#[allow(clippy::too_many_lines, clippy::single_match_else)] // one prompt, top to bottom
fn incoming(
    ctx: &egui::Context,
    state: &State,
    call: &Call,
    now: Timestamp,
    preview: Option<&TextureHandle>,
) -> Option<CallAction> {
    let mut action = None;
    let title = match (call.group.is_some(), call.video) {
        (true, true) => t("group_call.incoming_video"),
        (true, false) => t("group_call.incoming"),
        (false, true) => t("call.incoming_video"),
        (false, false) => t("call.incoming_voice"),
    };
    modal::show(
        ctx,
        "zalor-incoming-call",
        title,
        if call.video { 400.0 } else { 360.0 },
        false,
        |ui| {
            let p = theme::palette(ui);
            ui.add_space(space::PAGE);
            ui.vertical_centered(|ui| {
                // A video call keeps a 16:9 slot for our camera's preview (its first picture
                // must not change the prompt's size); the avatar shows until it comes.
                let short = ui.ctx().content_rect().height() < 500.0;
                let slot = if call.video && short {
                    vec2(160.0, 90.0)
                } else if call.video {
                    vec2(240.0, 135.0)
                } else {
                    vec2(72.0, 72.0)
                };
                let (rect, _) = ui.allocate_exact_size(slot, egui::Sense::hover());
                match preview.filter(|_| call.video && call.camera_on) {
                    Some(tex) => {
                        let size = tex.size_vec2();
                        let k =
                            (rect.width() / size.x.max(1.0)).min(rect.height() / size.y.max(1.0));
                        egui::Image::from_texture(tex)
                            .uv(egui::Rect::from_min_max(
                                egui::pos2(1.0, 0.0),
                                egui::pos2(0.0, 1.0),
                            ))
                            .corner_radius(radius::CARD)
                            .paint_at(ui, egui::Rect::from_center_size(rect.center(), size * k));
                    }
                    None => {
                        let url = match &call.group {
                            Some(_) => state
                                .conversation(&call.conv)
                                .and_then(|c| c.avatar_url.as_deref()),
                            None => peer_picture(state, call),
                        };
                        avatar::Avatar::new(&call.peer_name, call.conv.as_str())
                            .url(url)
                            .paint(ui, state, rect.center(), avatar::size::XXL);
                    }
                }
                ui.add_space(space::M);
                ui.label(
                    RichText::new(&call.peer_name)
                        .font(theme::semibold(text::TITLE))
                        .color(p.text),
                );
                ui.add_space(space::XS);
                if let Some(g) = &call.group {
                    if !g.inviter.is_empty() {
                        ui.label(
                            RichText::new(tf("group_call.inviting", &[("name", &g.inviter)]))
                                .color(p.text_secondary),
                        );
                    }
                    let names: Vec<&str> = g
                        .in_call()
                        .map(|m| m.name.as_str())
                        .filter(|n| !n.is_empty())
                        .collect();
                    if !names.is_empty() {
                        ui.label(
                            RichText::new(tf(
                                "group_call.in_call_names",
                                &[("names", &names.join(", "))],
                            ))
                            .color(p.text_secondary),
                        );
                    }
                } else {
                    ui.label(RichText::new(status_text(call, now)).color(p.text_secondary));
                }
                ui.add_space(space::PAGE);
                let accept = if call.group.is_some() {
                    t("group_call.join")
                } else {
                    t("call.accept")
                };
                let buttons: Vec<(&str, _, CallAction)> = [
                    Some((t("call.decline"), status::DECLINE, CallAction::Decline)),
                    call.video.then(|| {
                        let words = t("call.voice_only");
                        (words, status::NEUTRAL, CallAction::AnswerVoiceOnly)
                    }),
                    Some((accept, status::ACCEPT, CallAction::Answer)),
                ]
                .into_iter()
                .flatten()
                .collect();
                if let Some(pressed) = answer_buttons(ui, buttons) {
                    action = Some(pressed);
                }
                ui.add_space(space::PAGE);
            });
        },
    );
    action
}

/// The banner of a group call going on in the open group (one we did not take), with "Join"
/// (and "Join with video" for a video call). Drawn when there is no call.
pub fn ongoing(ui: &mut Ui, state: &State) -> Option<CallAction> {
    let conv = state.active()?;
    let o = state.ongoing_group_call(conv)?.clone();
    let mut action = None;
    let p = theme::palette(ui);
    strip(ui, "zalor-group-call-ongoing", |ui, narrow| {
        two_parts(
            ui,
            narrow,
            |ui| {
                let on = p.on_primary;
                let icon = if o.video {
                    icons::VIDEO_CAMERA
                } else {
                    icons::PHONE
                };
                ui.label(RichText::new(icon).size(size::ICON).color(on));
                let what = if o.video {
                    t("group_call.ongoing_video")
                } else {
                    t("group_call.ongoing")
                };
                ui.label(
                    RichText::new(what)
                        .font(theme::semibold(text::SUBTITLE))
                        .color(on),
                );
                if o.in_call > 0 {
                    ui.label(
                        RichText::new(tf("group_call.n_in_call", &[("n", &o.in_call.to_string())]))
                            .color(on),
                    );
                }
            },
            |ui| {
                if o.video
                    && ui
                        .add(call_button(ui, t("group_call.join_video"), status::ACCEPT))
                        .on_hover_text(t("group_call.join_video_tip"))
                        .clicked()
                {
                    action = Some(CallAction::Join {
                        call_id: o.call_id,
                        video: true,
                    });
                }
                if ui
                    .add(call_button(ui, t("group_call.join"), status::ACCEPT))
                    .on_hover_text(if o.video {
                        t("group_call.join_voice_tip")
                    } else {
                        t("group_call.join_tip")
                    })
                    .clicked()
                {
                    action = Some(CallAction::Join {
                        call_id: o.call_id,
                        video: false,
                    });
                }
            },
        );
    });
    action
}

/// The bar of a call that did not get through, in its conversation: call again, or leave a
/// voice message. Drawn when there is no call.
pub fn redial(ui: &mut Ui, state: &State) -> Option<CallAction> {
    let r = state.redial().filter(|r| state.active() == Some(&r.conv))?;
    let what = if r.weak_network {
        t("call.ended_weak")
    } else {
        t("call.not_answered")
    };
    // A group call that goes on without us is joined again; only when there is none is
    // everybody rung.
    let running = state.ongoing_group_call(&r.conv).map(|o| o.call_id);
    let again = if running.is_some() {
        t("call.rejoin")
    } else if state
        .conversation(&r.conv)
        .is_some_and(zalor_model::Conversation::is_group)
    {
        t("call.call_everyone")
    } else {
        t("call.call_again")
    };
    let mut action = None;
    let p = theme::palette(ui);
    strip(ui, "zalor-call-redial", |ui, narrow| {
        let mut buttons = |ui: &mut Ui| {
            let plain = overlay::FILL;
            if ui.add(call_button(ui, t("common.close"), plain)).clicked() {
                action = Some(CallAction::DismissCallAgain);
            }
            if ui
                .add(call_button(ui, t("call.leave_voice"), plain))
                .clicked()
            {
                action = Some(CallAction::LeaveVoiceMessage);
            }
            if ui.add(call_button(ui, again, status::ACCEPT)).clicked() {
                action = Some(match running {
                    Some(call_id) => CallAction::Join {
                        call_id,
                        video: r.video,
                    },
                    None => CallAction::CallAgain,
                });
            }
        };
        let label = egui::Label::new(RichText::new(what).color(p.on_primary));
        if narrow {
            two_parts(ui, true, |ui| drop(ui.add(label)), buttons);
        } else {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                buttons(ui);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(label.truncate());
                });
            });
        }
    });
    action
}

/// "An is busy": why `name` did not join.
pub(crate) fn outcome_text(name: &str, why: CallMemberOutcome) -> String {
    let key = match why {
        CallMemberOutcome::Busy => "group_call.outcome_busy",
        CallMemberOutcome::Declined => "group_call.outcome_declined",
        CallMemberOutcome::NoAnswer => "group_call.outcome_no_answer",
        CallMemberOutcome::Unreachable => "group_call.outcome_unreachable",
        CallMemberOutcome::Unsupported => "group_call.outcome_unsupported",
        CallMemberOutcome::Blocked => "group_call.outcome_blocked",
        CallMemberOutcome::LostConnection => "group_call.outcome_lost",
        CallMemberOutcome::NotJoined => "group_call.outcome_not_joined",
    };
    let name = if name.is_empty() {
        t("group_call.member")
    } else {
        name
    };
    tf(key, &[("name", name)])
}

/// Why nobody joined the group call we made, in its conversation.
pub fn outcomes(ui: &mut Ui, state: &State) -> Option<CallAction> {
    let o = state
        .member_outcomes()
        .filter(|o| state.active() == Some(&o.conv))?;
    let lines: Vec<String> = o
        .members
        .iter()
        .map(|(name, why)| outcome_text(name, *why))
        .collect();
    let mut action = None;
    let p = theme::palette(ui);
    strip(ui, "zalor-group-call-outcomes", |ui, narrow| {
        two_parts(
            ui,
            narrow,
            |ui| {
                ui.add(
                    egui::Label::new(RichText::new(lines.join(" · ")).color(p.on_primary)).wrap(),
                );
            },
            |ui| {
                if ui
                    .add(call_button(ui, t("common.close"), overlay::FILL))
                    .clicked()
                {
                    action = Some(CallAction::DismissOutcomes);
                }
            },
        );
    });
    action
}

// The dialog for a call device that is missing or does not open
// ([`zalor_model::CallProblem`]), as Zalo PC's `STR_CALL_NO_*` / `STR_CALL_CRASH` alerts.

fn problem_text(problem: CallProblem) -> &'static str {
    t(problem_key(problem, crate::desktop_facts::in_flatpak()))
}

fn problem_key(problem: CallProblem, flatpak: bool) -> &'static str {
    match problem {
        CallProblem::NoMicrophone => "call.no_mic",
        CallProblem::NoSpeaker => "call.no_speaker",
        CallProblem::NoMicrophoneNorSpeaker => "call.no_mic_speaker",
        // In the Flatpak the camera comes from the system, which may have none to give.
        CallProblem::NoCamera if flatpak => "sec_fp.camera",
        CallProblem::NoCamera => "call.no_camera",
        CallProblem::DeviceFailed => "call.device_failed",
        CallProblem::MicrophoneDenied => "call.mic_denied",
        CallProblem::CameraDenied if cfg!(target_os = "android") => "call.camera_denied",
        CallProblem::CameraDenied => "sec_fp.camera_denied",
    }
}

/// Draws the dialog. Returns whether the user closed it.
pub(crate) fn show_problem(ctx: &Context, problem: CallProblem) -> bool {
    let (ok, closed) = modal::show(
        ctx,
        "zalor-call-problem",
        t("call.problem_title"),
        360.0,
        true,
        |ui| {
            let p = theme::palette(ui);
            ui.add_space(space::XL);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(problem_text(problem)).color(p.text));
                ui.add_space(space::XL);
                let ok = ui
                    .add(call_button(ui, t("call.problem_ok"), status::ACCEPT))
                    .clicked();
                ui.add_space(space::XL);
                ok
            })
            .inner
        },
    );
    ok || closed
}

#[cfg(test)]
mod tests {
    use zalor_model::{ConvId, UserId};

    use super::*;

    fn call(phase: CallPhase) -> Call {
        Call {
            call_id: Some(1),
            conv: ConvId::new("u:1"),
            peer: UserId::new("1"),
            peer_name: "Lan".into(),
            outgoing: true,
            video: false,
            phase,
            connected_at: Some(Timestamp(1_000)),
            muted: false,
            peer_muted: false,
            camera_on: false,
            peer_camera_on: false,
            held: false,
            peer_held: false,
            link: zalor_model::CallLink::default(),
            sharing: false,
            group: None,
        }
    }

    #[test]
    fn status_lines() {
        let now = Timestamp(66_000);
        assert_eq!(status_text(&call(CallPhase::Dialing), now), "Calling…");
        assert_eq!(
            status_text(&call(CallPhase::Incoming), now),
            "Incoming call"
        );
        assert_eq!(status_text(&call(CallPhase::Connected), now), "1:05");
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_call_problem_fits() {
        fits_a_finger("zalor-call-problem", |ui| {
            show_problem(ui.ctx(), zalor_model::CallProblem::DeviceFailed);
        });
    }
}

#[cfg(test)]
mod incoming_screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_incoming_call_fits() {
        let (model, _commands) = crate::test_support::chats();
        let core = model.lock();
        let call = Call {
            call_id: Some(1),
            conv: zalor_model::ConvId::new("u:2"),
            peer: zalor_model::UserId::new("2"),
            peer_name: crate::test_support::LONG.into(),
            outgoing: false,
            video: true,
            phase: zalor_model::CallPhase::Ringing,
            connected_at: None,
            muted: false,
            peer_muted: false,
            camera_on: false,
            peer_camera_on: false,
            held: false,
            peer_held: false,
            link: zalor_model::CallLink::default(),
            sharing: false,
            group: None,
        };
        fits_a_finger("zalor-incoming-call", |ui| {
            incoming(ui.ctx(), core.state(), &call, Timestamp(2_000), None);
        });
    }
}

#[cfg(test)]
mod sandbox_camera_tests {
    use super::*;

    #[test]
    fn the_flatpak_says_where_its_camera_comes_from() {
        assert_eq!(problem_key(CallProblem::NoCamera, true), "sec_fp.camera");
        assert_eq!(problem_key(CallProblem::NoCamera, false), "call.no_camera");
        assert!(crate::i18n::t("sec_fp.camera").contains("camera portal"));
    }

    #[test]
    fn the_output_menu_of_a_call_fits() {
        const ROUTES: crate::calls::AudioRoutes = crate::calls::AudioRoutes {
            list: || {
                let all = crate::calls::AudioRoute::ALL;
                (Some(crate::calls::AudioRoute::Speaker), all.to_vec())
            },
            pick: |_| {},
        };
        crate::menu_check::menus_fit("call outputs", 1, || {
            |ui: &mut egui::Ui| assert!(route_menu(ui, &ROUTES))
        });
    }
}
