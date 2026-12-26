//! The Rust side of calls on the phone: the Java class `CallNotify` (ringing, ongoing and
//! missed calls, the call screen), the service that keeps a running call, and the
//! picture-in-picture window. What each of them may name is `zalor_ui::call_surface`'s.

use std::sync::atomic::Ordering;
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use jni::objects::{JClass, JObject, JString, JValue};
use jni::{Env, EnvUnowned, jni_sig, jni_str};
use zalor_model::{CallPhase, ConvId, State as ModelState};
use zalor_ui::call_surface::{self, Button, Caller, Phone, Surface};
use zalor_ui::i18n::t;
use zalor_ui::mobile_notify;
use zalor_ui::notify_rules::{self, Rules};
use zalor_ui::{CallNotice, FullScreenCalls, ShellRequest, SystemCallHandling};

use super::{FOREGROUND, Java, call_on, hub, model, strings, with_string};

#[derive(Default)]
pub(super) struct State {
    /// The Java object that posts the notifications of calls.
    java: Option<Java>,
    ringing: Option<Ringing>,
    /// "Call back" of a missed call, waiting for the app to be ready for it.
    call_back: Option<CallBack>,
    /// Running call audio (the backend's hook).
    audio: u32,
    /// The model has a call that was placed or answered.
    live: bool,
    /// What the call service was last told.
    service: bool,
    /// What the ongoing notification and picture in picture were last told.
    shown: Option<Shown>,
    /// The system's hold muted a call that cannot be held.
    muted_for_hold: bool,
}

/// The call that rings.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts of one call"
)]
#[derive(Clone)]
struct Ringing {
    id: u32,
    conv: ConvId,
    /// As the notice gave it; what shows is decided at each post.
    name: String,
    text: String,
    video: bool,
    group: bool,
    silent: bool,
    /// Whether it was posted behind the app lock.
    locked: bool,
}

#[derive(Clone)]
struct CallBack {
    conv: ConvId,
    video: bool,
    asked: Instant,
}

/// A call that was placed or answered, as its surfaces show it.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts of one call"
)]
#[derive(Clone, PartialEq, Eq)]
struct Shown {
    name: String,
    /// The picture's address, when it may show.
    avatar: Option<String>,
    status: &'static str,
    connected_at: i64,
    muted: bool,
    video: bool,
    camera_on: bool,
    speaker: bool,
    outgoing: bool,
    may_float: bool,
    held: bool,
}

impl State {
    /// Whether a call needs the microphone and camera kept.
    pub(super) fn in_call(&self) -> bool {
        self.live || self.audio > 0
    }

    /// The new wish for the call service, if it changed.
    fn service_change(&mut self) -> Option<bool> {
        let wanted = self.in_call();
        (wanted != self.service).then(|| {
            self.service = wanted;
            wanted
        })
    }
}

/// Keeps the calls that tell Java about the call service in the order of what they read.
static CALL: Mutex<()> = Mutex::new(());

/// Whether a call rings or runs.
pub(crate) fn in_call() -> bool {
    hub(|h| h.calls.in_call())
}

/// Makes the call service follow the call's audio, and tells the settings about the
/// full-screen permission. Call before the backend starts.
pub(crate) fn install_call_hook() {
    zalor_ui::set_system_call_handling(SystemCallHandling {
        enabled: system_calls,
        set: set_system_calls,
    });
    zalor_ui::set_full_screen_calls(FullScreenCalls {
        allowed: full_screen_allowed,
        open_settings: open_full_screen_settings,
    });
    zalor_backend::call_media::set_hook(|_pause_others| {
        call_audio(true);
        Box::new(CallAudio)
    });
}

/// Held by the backend while a call's audio runs.
struct CallAudio;

impl Drop for CallAudio {
    fn drop(&mut self) {
        call_audio(false);
    }
}

fn call_audio(started: bool) {
    let _order = CALL.lock().unwrap_or_else(PoisonError::into_inner);
    let change = hub(|h| {
        h.calls.audio = if started {
            h.calls.audio + 1
        } else {
            h.calls.audio.saturating_sub(1)
        };
        h.calls.service_change()
    });
    if let Some(wanted) = change {
        set_call_service(wanted);
    }
}

/// What the model says of its call, read under its lock.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts of one call"
)]
struct Running {
    name: String,
    hidden: bool,
    avatar: Option<String>,
    phase: CallPhase,
    connected_at: i64,
    muted: bool,
    video: bool,
    camera_on: bool,
    outgoing: bool,
    held: bool,
}

impl Running {
    fn shown(self, locked: bool, speaker: bool) -> Shown {
        let Caller { name, reachable } = call_surface::caller(&self.name, self.hidden, locked);
        Shown {
            name,
            avatar: self.avatar.filter(|_| reachable),
            status: match self.phase {
                _ if self.held => "call.on_hold",
                CallPhase::Dialing => "call.calling",
                CallPhase::Ringing => "call.ringing",
                CallPhase::Connected => "notify.in_call",
                _ => "call.connecting",
            },
            connected_at: self.connected_at,
            muted: self.muted,
            video: self.video,
            camera_on: self.camera_on,
            speaker,
            outgoing: self.outgoing,
            may_float: call_surface::may_float(self.hidden, locked),
            held: self.held,
        }
    }
}

/// Follows the model's call: the ongoing notification, picture in picture, the service that
/// keeps the microphone, and the ringing notification of a call answered or declined in the app
/// (the model reports no notice then).
pub(super) fn sync() {
    let Some((model, ..)) = model() else {
        return;
    };
    let _order = CALL.lock().unwrap_or_else(PoisonError::into_inner);
    let (call, running) = {
        let core = model.lock();
        let state = core.state();
        let c = state.call();
        let running = c
            .filter(|c| !matches!(c.phase, CallPhase::Incoming | CallPhase::Ending))
            .map(|c| Running {
                name: zalor_model::storage::system_text(&c.peer_name),
                hidden: state.is_hidden(&c.conv),
                avatar: state
                    .conversation(&c.conv)
                    .and_then(|c| c.avatar_url.clone()),
                phase: c.phase,
                connected_at: c.connected_at.map_or(0, zalor_model::Timestamp::millis),
                muted: c.muted,
                video: c.video,
                camera_on: c.camera_on,
                outgoing: c.outgoing,
                held: c.held,
            });
        (c.map(|c| (c.call_id, c.phase)), running)
    };
    let locked = zalor_ui::app_lock_ui::is_locked();
    let speaker = running.is_some()
        && zalor_ui::call_controls().is_some_and(|controls| (controls.speaker_on)());
    let shown = running.map(|r| r.shown(locked, speaker));
    let live = shown.is_some();
    let changed = hub(|h| {
        let changed = h.calls.shown != shown;
        if changed {
            h.calls.shown.clone_from(&shown);
        }
        changed
    });
    if changed {
        show_call(shown.as_ref());
    }
    let (picked_up, change, cover) = hub(|h| {
        h.calls.live = live;
        h.calls.muted_for_hold &= live;
        let picked_up = h
            .calls
            .ringing
            .take_if(|r| call.is_some_and(|(c, p)| c == Some(r.id) && p != CallPhase::Incoming))
            .is_some();
        // The app locked while the call rang: its name goes.
        let cover = h.calls.ringing.as_mut().filter(|r| locked && !r.locked);
        let cover = cover.map(|r| {
            r.locked = true;
            r.clone()
        });
        (picked_up, h.calls.service_change(), cover)
    });
    if picked_up {
        call_over();
    }
    if let Some(ringing) = cover {
        ring(&ringing);
    }
    if let Some(wanted) = change {
        set_call_service(wanted);
    }
}

/// Carries out a "Call back" once the app is in front, unlocked and has the chat.
pub(super) fn answer_if_ready() {
    let Some(asked) = hub(|h| h.calls.call_back.clone()) else {
        return;
    };
    let Some((model, sender, waker)) = model() else {
        return;
    };
    let locked = zalor_ui::app_lock_ui::is_locked();
    let (chat_known, hidden) = {
        let core = model.lock();
        let state = core.state();
        (
            state.account().is_some()
                && !state.switching_accounts()
                && !state.hidden_withheld()
                && state.conversation(&asked.conv).is_some(),
            state.is_hidden(&asked.conv),
        )
    };
    let ready = call_surface::Ready {
        foreground: FOREGROUND.load(Ordering::SeqCst),
        locked,
        chat_known,
        hidden,
    };
    let step = call_surface::call_back(asked.asked, Instant::now(), ready);
    if step == call_surface::CallBack::Wait {
        return;
    }
    // Taken here, so that of two callers only one dials.
    let Some(back) = hub(|h| h.calls.call_back.take()) else {
        return;
    };
    if step != call_surface::CallBack::Call {
        return;
    }
    sender.send(ShellRequest::OpenConversation(back.conv.clone()));
    model.lock().call_intent(|state| {
        if back.video {
            state.start_video_call(&back.conv)
        } else {
            state.start_call(&back.conv)
        }
    });
    sync();
    waker.wake();
}

/// Takes the ringing call. Unlike the chats it needs no unlock: the call screen over the lock
/// screen, or the call bar of the app's lock screen, is where it goes on.
fn accept(call_id: u32, camera: bool) {
    let Some((model, _, waker)) = model() else {
        return;
    };
    {
        let mut core = model.lock();
        let rings = core
            .state()
            .call()
            .is_some_and(|c| c.call_id == Some(call_id) && c.phase == CallPhase::Incoming);
        if !rings {
            return;
        }
        if !camera {
            core.call_intent(|state| state.set_call_camera(false));
        }
        core.call_intent(ModelState::answer_call);
    }
    sync();
    waker.wake();
}

/// The app is quitting: the call service and a ringing call go.
pub(super) fn stop() {
    set_call_service(false);
    call_over();
    show_call(None);
}

/// A call rang or stopped ringing.
pub(super) fn notice(notice: CallNotice) {
    let (now_ms, _) = notify_rules::local_now();
    let locked = zalor_ui::app_lock_ui::is_locked();
    let pending = model().map_or_else(Vec::new, |(model, ..)| {
        model.lock().state().pending_mute_updates().to_vec()
    });
    let (allowed, silent) = hub(|h| {
        let mutes =
            mobile_notify::mutes_with_pending(&h.prefs.mutes, &pending, h.prefs.mutes_synced);
        let mut rules = Rules::from_prefs(&h.prefs);
        rules.mutes = &mutes;
        (rules.call_allowed(&notice, now_ms), !h.prefs.notify.sound)
    });
    let (name, text) = notify_rules::call_content(&notice);
    match notice {
        CallNotice::Incoming {
            call_id,
            conv,
            video,
            group,
            ..
        } if allowed => {
            let ringing = Ringing {
                id: call_id,
                conv,
                name,
                text,
                video,
                group,
                silent,
                locked,
            };
            hub(|h| h.calls.ringing = Some(ringing.clone()));
            ring(&ringing);
        }
        CallNotice::Over { call_id, text } => {
            let Some(ringing) = hub(|h| h.calls.ringing.take_if(|r| r.id == call_id)) else {
                return;
            };
            call_over();
            if text == t("call.missed") {
                missed(&ringing, &text);
            }
        }
        CallNotice::Incoming { .. } => {}
    }
}

/// Who `ringing`'s surfaces name, now.
fn caller_of(ringing: &Ringing) -> Caller {
    let hidden = model().is_some_and(|(model, ..)| model.lock().state().is_hidden(&ringing.conv));
    call_surface::caller(&ringing.name, hidden, zalor_ui::app_lock_ui::is_locked())
}

/// The file of the chat's picture, if it is on disk already: a call fetches nothing.
fn picture(url: Option<&str>) -> String {
    url.and_then(zalor_backend::real::cached_picture_path)
        .and_then(|path| path.to_str().map(str::to_owned))
        .unwrap_or_default()
}

/// Calls into the `CallNotify` object.
fn call_calls(
    what: &str,
    call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> jni::errors::Result<()>,
) {
    call_on(hub(|h| h.calls.java.clone()), what, call);
}

/// The words of the call surfaces, in `CallNotify`'s order, before each use of them.
fn say_words() {
    let words = [
        t("call.accept"),
        t("call.answer_no_camera"),
        t("call.decline"),
        t("call.message"),
        t("call.hang_up"),
        t("call.mute"),
        t("call.unmute"),
        t("call.speaker_on"),
        t("call.speaker_off"),
        t("call.open_call"),
        t("call.call_back"),
        t("call.full_screen_ask"),
        t("call.allow"),
        t("call.not_now"),
        t("notify.channel_calls_quiet"),
        t("call.audio_output"),
        t("call.route_earpiece"),
        t("call.route_speaker"),
        t("call.route_headset"),
        t("call.route_bluetooth"),
    ];
    call_calls("words", |env, object| {
        let words = strings(env, &words)?;
        env.call_method(
            object,
            jni_str!("words"),
            jni_sig!("([Ljava/lang/String;)V"),
            &[JValue::Object(&words)],
        )?;
        Ok(())
    });
}

fn ring(ringing: &Ringing) {
    say_words();
    let caller = caller_of(ringing);
    let (conv, avatar) = if caller.reachable {
        let url = model().and_then(|(model, ..)| {
            let core = model.lock();
            core.state()
                .conversation(&ringing.conv)
                .and_then(|c| c.avatar_url.clone())
        });
        (ringing.conv.as_str(), picture(url.as_deref()))
    } else {
        ("", String::new())
    };
    call_calls("call", |env, object| {
        let name = env.new_string(&caller.name)?;
        let text = env.new_string(&ringing.text)?;
        let conv = env.new_string(conv)?;
        let avatar = env.new_string(&avatar)?;
        env.call_method(
            object,
            jni_str!("call"),
            jni_sig!(
                "(ILjava/lang/String;Ljava/lang/String;ZZLjava/lang/String;Ljava/lang/String;)V"
            ),
            &[
                JValue::Int(ringing.id.cast_signed()),
                JValue::Object(&name),
                JValue::Object(&text),
                JValue::Bool(ringing.silent),
                JValue::Bool(ringing.video),
                JValue::Object(&conv),
                JValue::Object(&avatar),
            ],
        )?;
        Ok(())
    });
}

fn missed(ringing: &Ringing, text: &str) {
    say_words();
    let caller = caller_of(ringing);
    let conv = if caller.reachable {
        ringing.conv.as_str()
    } else {
        ""
    };
    call_calls("missed", |env, object| {
        let title = env.new_string(&caller.name)?;
        let text = env.new_string(text)?;
        let conv = env.new_string(conv)?;
        env.call_method(
            object,
            jni_str!("missed"),
            jni_sig!("(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;ZZ)V"),
            &[
                JValue::Object(&title),
                JValue::Object(&text),
                JValue::Object(&conv),
                // Calling a group back would ring all of it.
                JValue::Bool(!ringing.group),
                JValue::Bool(ringing.video),
            ],
        )?;
        Ok(())
    });
}

fn call_over() {
    call_calls("callOver", |env, object| {
        env.call_method(object, jni_str!("callOver"), jni_sig!("()V"), &[])?;
        Ok(())
    });
}

/// The ongoing notification, the call screen and picture in picture.
fn show_call(shown: Option<&Shown>) {
    if let Some(call) = shown {
        say_words();
        let avatar = picture(call.avatar.as_deref());
        call_calls("ongoing", |env, object| {
            let name = env.new_string(&call.name)?;
            let status = env.new_string(t(call.status))?;
            let avatar = env.new_string(&avatar)?;
            env.call_method(
                object,
                jni_str!("ongoing"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;JZZZZZ)V"),
                &[
                    JValue::Object(&name),
                    JValue::Object(&status),
                    JValue::Object(&avatar),
                    JValue::Long(call.connected_at),
                    JValue::Bool(call.muted),
                    JValue::Bool(call.speaker),
                    JValue::Bool(call.video),
                    JValue::Bool(call.outgoing),
                    JValue::Bool(call.held),
                ],
            )?;
            Ok(())
        });
    } else {
        call_calls("ended", |env, object| {
            env.call_method(object, jni_str!("ended"), jni_sig!("()V"), &[])?;
            Ok(())
        });
    }
    call_calls("callState", |env, object| {
        env.call_method(
            object,
            jni_str!("callState"),
            jni_sig!("(ZZZZZ)V"),
            &[
                JValue::Bool(shown.is_some()),
                JValue::Bool(shown.is_some_and(|c| c.muted)),
                JValue::Bool(shown.is_some_and(|c| c.video)),
                JValue::Bool(shown.is_some_and(|c| c.camera_on)),
                JValue::Bool(shown.is_some_and(|c| c.may_float)),
            ],
        )?;
        Ok(())
    });
}

fn full_screen_allowed() -> bool {
    let mut allowed = true;
    call_calls("fullScreenAllowed", |env, object| {
        allowed = env
            .call_method(object, jni_str!("fullScreenAllowed"), jni_sig!("()Z"), &[])?
            .z()?;
        Ok(())
    });
    allowed
}

fn open_full_screen_settings() {
    call_calls("openFullScreenSettings", |env, object| {
        env.call_method(
            object,
            jni_str!("openFullScreenSettings"),
            jni_sig!("()V"),
            &[],
        )?;
        Ok(())
    });
}

/// Whether "Use system call handling" is on; `None` where the phone has none.
fn system_calls() -> Option<bool> {
    let mut on = None;
    call_calls("systemCalls", |env, object| {
        let supported = env
            .call_method(
                object,
                jni_str!("systemCallsSupported"),
                jni_sig!("()Z"),
                &[],
            )?
            .z()?;
        if supported {
            on = Some(
                env.call_method(object, jni_str!("systemCalls"), jni_sig!("()Z"), &[])?
                    .z()?,
            );
        }
        Ok(())
    });
    on
}

fn set_system_calls(on: bool) {
    call_calls("setSystemCalls", |env, object| {
        env.call_method(
            object,
            jni_str!("setSystemCalls"),
            jni_sig!("(Z)V"),
            &[JValue::Bool(on)],
        )?;
        Ok(())
    });
}

/// The system holds the call, or gives it back.
fn system_hold(on: bool) {
    let Some((model, _, waker)) = model() else {
        return;
    };
    let mut muted_by_us = hub(|h| h.calls.muted_for_hold);
    model.lock().call_intent(|state| {
        let call = state.call()?;
        let (held, muted) = (call.held, call.muted);
        let step = call_surface::system_hold(on, held, muted, &mut muted_by_us);
        match step {
            call_surface::Hold::Call(on) => {
                let command = state.set_call_held(on);
                // A group call, or one not connected yet, cannot be held: muted instead.
                if command.is_none() && on && !muted {
                    muted_by_us = true;
                    state.set_call_muted(true)
                } else {
                    command
                }
            }
            call_surface::Hold::Unmute => state.set_call_muted(false),
            call_surface::Hold::Nothing => None,
        }
    });
    hub(|h| h.calls.muted_for_hold = muted_by_us);
    sync();
    waker.wake();
}

/// A button of the ongoing notification, the call screen or the picture-in-picture window.
fn call_button(button: i32) {
    let Some(button) = Button::from_code(button) else {
        return;
    };
    let Some((model, _, waker)) = model() else {
        return;
    };
    let locked = zalor_ui::app_lock_ui::is_locked();
    if button == Button::Speaker {
        if model.lock().state().call().is_some()
            && let Some(controls) = zalor_ui::call_controls()
        {
            (controls.set_speaker)(!(controls.speaker_on)());
        }
    } else {
        model.lock().call_intent(|state| {
            let call = state.call()?;
            let (muted, camera_on) = (call.muted, call.camera_on);
            match button {
                Button::Mute => state.set_call_muted(!muted),
                Button::Camera if call_surface::may_switch_camera(camera_on, locked) => {
                    state.set_call_camera(!camera_on)
                }
                Button::HangUp => state.hang_up(),
                Button::Camera | Button::Speaker => None,
            }
        });
    }
    sync();
    waker.wake();
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_Pip_nativeCallButton<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    button: i32,
) {
    call_button(button);
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_Pip_nativePictureInPicture<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    on: bool,
) {
    zalor_ui::set_picture_in_picture(on);
    if let Some((.., waker)) = model() {
        waker.wake();
    }
}

fn set_call_service(wanted: bool) {
    call_calls("callService", |env, object| {
        env.call_method(
            object,
            jni_str!("callService"),
            jni_sig!("(Z)V"),
            &[JValue::Bool(wanted)],
        )?;
        Ok(())
    });
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_CallNotify_nativeAttach<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    object: JObject<'local>,
) {
    env.with_env(|env| {
        let java = Java::new(env, &object)?;
        hub(|h| h.calls.java = Some(java));
        Ok::<_, jni::errors::Error>(())
    })
    .resolve::<zalor_ui::jni_policy::Quiet>();
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_CallNotify_nativeDecline<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    call_id: i32,
) {
    let Some((model, _, waker)) = model() else {
        return;
    };
    {
        let mut core = model.lock();
        if core.state().call().and_then(|c| c.call_id) == Some(call_id.cast_unsigned()) {
            core.call_intent(ModelState::decline_call);
        }
    }
    sync();
    waker.wake();
}

/// The Answer button of a notification an older process posted (`Notify.open`).
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_CallNotify_nativeAnswer<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    call_id: i32,
) {
    accept(call_id.cast_unsigned(), true);
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_CallNotify_nativeAccept<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    call_id: i32,
    camera: bool,
) {
    accept(call_id.cast_unsigned(), camera);
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_CallNotify_nativeCallBack<'local>(
    env: EnvUnowned<'local>,
    _class: JClass<'local>,
    conv: JString<'local>,
    video: bool,
) {
    with_string(env, &conv, |conv| {
        hub(|h| {
            h.calls.call_back = Some(CallBack {
                conv: ConvId::new(conv),
                video,
                asked: Instant::now(),
            });
        });
        answer_if_ready();
    });
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_CallNotify_nativeHold<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    on: bool,
) {
    system_hold(on);
}

/// A car's or headset's mute button.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_CallNotify_nativeSystemMuted<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    on: bool,
) {
    let Some((model, _, waker)) = model() else {
        return;
    };
    model.lock().call_intent(|state| state.set_call_muted(on));
    sync();
    waker.wake();
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_CallNotify_nativeSystemChanged<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
) {
    sync();
    if let Some((.., waker)) = model() {
        waker.wake();
    }
}

/// `call_surface::named`, with what Java knows of the phone.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_CallNotify_nativeNamed<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    screen: bool,
    locked: bool,
    passcode: bool,
    shown_on_lock_screen: bool,
) -> bool {
    let surface = if screen {
        Surface::Screen
    } else {
        Surface::Notification
    };
    call_surface::named(
        surface,
        Phone {
            locked,
            passcode,
            // Guard.onLockScreen already counts the passcode in.
            shown_on_lock_screen,
        },
    )
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_CallNotify_nativeAppLocked<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
) -> bool {
    zalor_ui::app_lock_ui::is_locked()
}
