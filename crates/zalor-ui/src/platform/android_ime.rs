//! The JNI side of [`crate::ime_bridge`]: `ImeView`'s reports come in on the activity's UI
//! thread, and the commands go back through `ZalorActivity`'s `ime*` methods.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering};

use eframe::egui;
use jni::objects::{JClass, JObject, JString, JValue};
use jni::refs::Global;
use jni::{Env, EnvUnowned, JavaVM, jni_sig, jni_str};
use winit::platform::android::activity::AndroidApp;

use crate::ime_bridge::{FromJava, Snapshot, ToJava};

/// The modifiers a hardware keyboard holds (`ImeView.onKeyPreIme`): winit does not report them
/// on Android.
static MODIFIERS: AtomicU8 = AtomicU8::new(0);

pub(crate) fn modifiers() -> egui::Modifiers {
    let held = MODIFIERS.load(Ordering::Relaxed);
    egui::Modifiers {
        ctrl: held & 1 != 0,
        command: held & 1 != 0,
        shift: held & 2 != 0,
        alt: held & 4 != 0,
        mac_cmd: false,
    }
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ImeView_nativeModifiers<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    ctrl: bool,
    shift: bool,
    alt: bool,
) {
    let held = u8::from(ctrl) | u8::from(shift) << 1 | u8::from(alt) << 2;
    MODIFIERS.store(held, Ordering::Relaxed);
}

/// What has arrived from Java, and the context to wake for it.
struct Inbox {
    messages: Vec<FromJava>,
    ctx: Option<egui::Context>,
}

static INBOX: Mutex<Inbox> = Mutex::new(Inbox {
    messages: Vec::new(),
    ctx: None,
});

fn inbox() -> std::sync::MutexGuard<'static, Inbox> {
    INBOX
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn deliver(message: FromJava) {
    let mut inbox = inbox();
    inbox.messages.push(message);
    if let Some(ctx) = &inbox.ctx {
        ctx.request_repaint();
    }
}

/// The context to repaint when the keyboard does something.
pub(crate) fn set_context(ctx: egui::Context) {
    inbox().ctx = Some(ctx);
}

pub(crate) fn take_messages() -> Vec<FromJava> {
    std::mem::take(&mut inbox().messages)
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ImeView_nativeState<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    epoch: i32,
    text: JString<'local>,
    start: i32,
    end: i32,
) {
    env.with_env(|env| {
        let text = text.try_to_string(env)?;
        deliver(FromJava::State {
            epoch: epoch.cast_unsigned(),
            state: Snapshot::from_utf16(text, start, end),
        });
        Ok::<_, jni::errors::Error>(())
    })
    .resolve::<crate::jni_policy::Quiet>();
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ImeView_nativeKey<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    epoch: i32,
    key: i32,
) {
    let key = match key {
        0 => egui::Key::Enter,
        1 => egui::Key::Backspace,
        _ => egui::Key::Delete,
    };
    deliver(FromJava::Key {
        epoch: epoch.cast_unsigned(),
        key,
    });
}

/// Runs `call` with the activity object.
#[expect(unsafe_code, reason = "android-activity hands out raw JNI pointers")]
fn with_activity(
    app: &AndroidApp,
    call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> jni::errors::Result<()>,
) {
    // Safety: both pointers come from android-activity, which keeps them (the activity as a
    // global reference) for as long as `app` lives.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    let result = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
        let raw: jni::sys::jobject = app.activity_as_ptr().cast();
        // Safety: as above.
        let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&raw)? };
        call(env, activity.as_ref())
    });
    if let Err(e) = result {
        log::error!("keyboard call failed: {e}");
    }
}

pub(crate) fn send(app: &AndroidApp, command: &ToJava) {
    with_activity(app, |env, activity| {
        match command {
            ToJava::Start {
                epoch,
                state,
                password,
                kind,
            } => {
                let text = env.new_string(&state.text)?;
                let (start, end) = state.utf16_selection();
                env.call_method(
                    activity,
                    jni_str!("imeStart"),
                    jni_sig!("(ILjava/lang/String;IIZI)V"),
                    &[
                        JValue::Int(epoch.cast_signed()),
                        JValue::Object(&text),
                        JValue::Int(start),
                        JValue::Int(end),
                        JValue::Bool(*password),
                        JValue::Int(*kind as i32),
                    ],
                )?;
            }
            ToJava::Select { epoch, state } => {
                let (start, end) = state.utf16_selection();
                env.call_method(
                    activity,
                    jni_str!("imeSelect"),
                    jni_sig!("(III)V"),
                    &[
                        JValue::Int(epoch.cast_signed()),
                        JValue::Int(start),
                        JValue::Int(end),
                    ],
                )?;
            }
            ToJava::Stop => {
                env.call_method(activity, jni_str!("imeStop"), jni_sig!("()V"), &[])?;
            }
        }
        Ok(())
    });
}

/// Brings back a keyboard the user has dismissed.
pub(crate) fn handwrite(app: &AndroidApp) {
    with_activity(app, |env, activity| {
        env.call_method(activity, jni_str!("imeHandwrite"), jni_sig!("()V"), &[])?;
        Ok(())
    });
}

pub(crate) fn show(app: &AndroidApp) {
    with_activity(app, |env, activity| {
        env.call_method(activity, jni_str!("imeShow"), jni_sig!("()V"), &[])?;
        Ok(())
    });
}
