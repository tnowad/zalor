//! The Rust side of calls on the phone: the Java class `CallNotify` (ringing, missed calls), the
//! service that keeps a running call, and the picture-in-picture window.

use std::sync::atomic::Ordering;
use std::sync::{Mutex, PoisonError};

use jni::objects::{JClass, JObject, JValue};
use jni::{Env, EnvUnowned, jni_sig, jni_str};
use zalor_model::{CallPhase, State as ModelState};
use zalor_ui::CallNotice;
use zalor_ui::i18n::t;
use zalor_ui::mobile_notify;
use zalor_ui::notify_rules::{self, Rules};

use super::{FOREGROUND, Java, call_on, hub, model};

#[derive(Default)]
pub(super) struct State {
    /// The Java object that posts the notifications of calls.
    java: Option<Java>,
    ringing: Option<(u32, String)>,
    /// A call accepted from its notification, to answer once the app is in front and unlocked.
    answer: Option<u32>,
    /// Running call audio (the backend's hook).
    audio: u32,
    /// The model has a call that was placed or answered.
    live: bool,
    /// What the call service was last told.
    service: bool,
    /// What the picture-in-picture window was last told: muted, video, camera on.
    shown: Option<(bool, bool, bool)>,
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

/// Makes the call service follow the call's audio. Call before the backend starts.
pub(crate) fn install_call_hook() {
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

/// Follows the model's call: the service that keeps the microphone, and the ringing
/// notification of a call answered or declined in the app (the model reports no notice then).
pub(super) fn sync() {
    let Some((model, ..)) = model() else {
        return;
    };
    let _order = CALL.lock().unwrap_or_else(PoisonError::into_inner);
    let (call, shown) = {
        let core = model.lock();
        let c = core.state().call();
        (
            c.map(|c| (c.call_id, c.phase)),
            c.filter(|c| !matches!(c.phase, CallPhase::Incoming | CallPhase::Ending))
                .map(|c| (c.muted, c.video, c.camera_on)),
        )
    };
    let live = shown.is_some();
    let shown_changed = hub(|h| {
        let changed = h.calls.shown != shown;
        h.calls.shown = shown;
        changed
    });
    if shown_changed {
        set_call_state(shown);
    }
    let (picked_up, change) = hub(|h| {
        h.calls.live = live;
        let picked_up = h.calls.ringing.take_if(|(id, _)| {
            call.is_some_and(|(c, p)| c == Some(*id) && p != CallPhase::Incoming)
        });
        (picked_up, h.calls.service_change())
    });
    if let Some((_, name)) = picked_up {
        call_over(&name, "");
    }
    if let Some(wanted) = change {
        set_call_service(wanted);
    }
}

/// Answers the call accepted from its notification, once the app is in front (Android gives the
/// microphone only then) and unlocked (the lock screen cannot answer a call).
pub(super) fn answer_if_ready() {
    if !FOREGROUND.load(Ordering::SeqCst) || zalor_ui::app_lock_ui::is_locked() {
        return;
    }
    let Some((model, _, waker)) = model() else {
        return;
    };
    let Some(call_id) = hub(|h| h.calls.answer.take()) else {
        return;
    };
    {
        let mut core = model.lock();
        if core.state().call().and_then(|c| c.call_id) != Some(call_id) {
            return;
        }
        core.call_intent(ModelState::answer_call);
    }
    sync();
    waker.wake();
}

/// The app is quitting: the call service and a ringing call go.
pub(super) fn stop() {
    set_call_service(false);
    call_over("", "");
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
    let (mut title, text) = notify_rules::call_content(&notice);
    if locked {
        "Zalo".clone_into(&mut title);
    }
    match notice {
        CallNotice::Incoming { call_id, .. } if allowed => {
            hub(|h| h.calls.ringing = Some((call_id, title.clone())));
            ring(call_id, &title, &text, silent);
        }
        CallNotice::Over { call_id, text } => {
            let name = hub(|h| {
                h.calls.answer.take_if(|id| *id == call_id);
                h.calls
                    .ringing
                    .take_if(|(id, _)| *id == call_id)
                    .map(|(_, name)| name)
            });
            if let Some(name) = name {
                let missed = if text == t("call.missed") { &text } else { "" };
                call_over(&name, missed);
            }
        }
        CallNotice::Incoming { .. } => {}
    }
}

/// Calls into the `CallNotify` object.
fn call_calls(
    what: &str,
    call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> jni::errors::Result<()>,
) {
    call_on(hub(|h| h.calls.java.clone()), what, call);
}

fn ring(call_id: u32, title: &str, text: &str, silent: bool) {
    call_calls("call", |env, object| {
        let title = env.new_string(title)?;
        let text = env.new_string(text)?;
        env.call_method(
            object,
            jni_str!("call"),
            jni_sig!("(ILjava/lang/String;Ljava/lang/String;Z)V"),
            &[
                JValue::Int(call_id.cast_signed()),
                JValue::Object(&title),
                JValue::Object(&text),
                JValue::Bool(silent),
            ],
        )?;
        Ok(())
    });
}

fn call_over(title: &str, missed: &str) {
    call_calls("callOver", |env, object| {
        let title = env.new_string(title)?;
        let missed = env.new_string(missed)?;
        env.call_method(
            object,
            jni_str!("callOver"),
            jni_sig!("(Ljava/lang/String;Ljava/lang/String;)V"),
            &[JValue::Object(&title), JValue::Object(&missed)],
        )?;
        Ok(())
    });
}

fn set_call_state(shown: Option<(bool, bool, bool)>) {
    let (muted, video, camera_on) = shown.unwrap_or_default();
    call_calls("callState", |env, object| {
        env.call_method(
            object,
            jni_str!("callState"),
            jni_sig!("(ZZZZ)V"),
            &[
                JValue::Bool(shown.is_some()),
                JValue::Bool(muted),
                JValue::Bool(video),
                JValue::Bool(camera_on),
            ],
        )?;
        Ok(())
    });
}

/// A button of the picture-in-picture window: 0 mute, 1 camera, 2 hang up.
fn call_button(button: i32) {
    let Some((model, _, waker)) = model() else {
        return;
    };
    // The lock screen never turns the camera or the microphone on; neither does this window
    // behind it.
    let locked = zalor_ui::app_lock_ui::is_locked();
    model.lock().call_intent(|state| {
        let call = state.call()?;
        let (muted, camera_on) = (call.muted, call.camera_on);
        match button {
            0 if !muted || !locked => state.set_call_muted(!muted),
            1 if camera_on || !locked => state.set_call_camera(!camera_on),
            2 => state.hang_up(),
            _ => None,
        }
    });
    sync();
    waker.wake();
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_CallPip_nativeCallButton<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    button: i32,
) {
    call_button(button);
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_CallPip_nativePictureInPicture<'local>(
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
    let Some((model, ..)) = model() else {
        return;
    };
    let mut core = model.lock();
    if core.state().call().and_then(|c| c.call_id) == Some(call_id.cast_unsigned()) {
        core.call_intent(ModelState::decline_call);
    }
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_CallNotify_nativeAnswer<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    call_id: i32,
) {
    hub(|h| h.calls.answer = Some(call_id.cast_unsigned()));
    answer_if_ready();
}
