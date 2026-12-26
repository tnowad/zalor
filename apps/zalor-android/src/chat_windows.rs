//! Chats in windows of their own on a large screen (`ChatWindowActivity.java`): the main
//! window's activity says whether the screen is large, and starts them. With no activity yet,
//! `HeadlessHost` answers what needs no window: Android may bring a chat window back by itself.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use jni::objects::{JClass, JObject, JValue};
use jni::refs::Global;
use jni::{Env, EnvUnowned, JavaVM, jni_sig, jni_str};
use zalor_ui::AndroidApp;
use zalor_ui::host::ChatWindows;

use crate::host::Host;

/// The activity, or with none yet the service's `HeadlessHost`.
type Holder = Arc<(JavaVM, Global<JObject<'static>>)>;

static HOLDER: Mutex<Option<Holder>> = Mutex::new(None);

/// A chat window was opened or restored in this process.
static OPENED: AtomicBool = AtomicBool::new(false);

pub(crate) fn opened() -> bool {
    OPENED.load(Ordering::SeqCst)
}

/// Takes the activity now on screen; call for each one.
#[expect(unsafe_code, reason = "android-activity hands out raw JNI pointers")]
pub(crate) fn install(app: &AndroidApp) {
    // SAFETY: the VM pointer is the process's Java VM.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    let activity = vm.attach_current_thread(|env| {
        // SAFETY: the activity is a global reference that outlives `android_main`; a `JObject`
        // does not delete it.
        let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr().cast()) };
        env.new_global_ref(&activity)
    });
    match activity {
        Ok(activity) => {
            *HOLDER.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new((vm, activity)));
            zalor_ui::host::set_chat_windows(Box::new(Windows));
        }
        Err(e) => log::warn!("no chat windows: {e}"),
    }
}

/// For a start with no activity; an activity that has been here stays the one asked.
pub(crate) fn install_without_activity(host: &Host) {
    let context = host.with_context(|env, context| env.new_global_ref(context));
    match context {
        Ok(context) => {
            HOLDER
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get_or_insert_with(|| Arc::new((host.vm(), context)));
            zalor_ui::host::set_chat_windows(Box::new(Windows));
        }
        Err(e) => log::warn!("no chat windows: {e}"),
    }
}

struct Windows;

fn with<T>(call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> jni::errors::Result<T>) -> Option<T> {
    // Not held across the call, which goes into the system.
    let held = HOLDER
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()?;
    let (vm, holder) = &*held;
    vm.attach_current_thread(|env| {
        let answer = call(env, holder.as_obj());
        if answer.is_err() {
            env.exception_clear();
        }
        answer
    })
    .map_err(|e| log::warn!("chat windows: {e}"))
    .ok()
}

impl ChatWindows for Windows {
    fn offered(&self) -> bool {
        with(|env, activity| {
            env.call_method(
                activity,
                jni_str!("largeScreen"),
                jni_sig!(() -> jboolean),
                &[],
            )?
            .z()
        })
        .unwrap_or(false)
    }

    fn open(&self, account: &str, conv: &str) -> bool {
        let opened = with(|env, activity| {
            let account = env.new_string(account)?;
            let conv = env.new_string(conv)?;
            env.call_method(
                activity,
                jni_str!("openChatWindow"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;)Z"),
                &[JValue::Object(&account), JValue::Object(&conv)],
            )?
            .z()
        })
        .unwrap_or(false);
        OPENED.fetch_or(opened, Ordering::SeqCst);
        opened
    }
}

/// Whether any chat has a window now.
pub(crate) fn any_open() -> bool {
    with(|env, activity| {
        env.call_method(
            activity,
            jni_str!("hasChatWindows"),
            jni_sig!(() -> jboolean),
            &[],
        )?
        .z()
    })
    .unwrap_or(false)
}

/// Whether a bubble is open or there are chat heads.
pub(crate) fn other_views() -> bool {
    with(|env, activity| {
        env.call_method(
            activity,
            jni_str!("hasOtherChatViews"),
            jni_sig!(() -> jboolean),
            &[],
        )?
        .z()
    })
    .unwrap_or(false)
}

/// Closes every chat window, as the process is about to end: Android would otherwise bring one
/// back, and the app with it. Safe on any thread.
pub(crate) fn close_all() {
    with(|env, activity| {
        env.call_method(activity, jni_str!("closeChatWindows"), jni_sig!("()V"), &[])?;
        Ok(())
    });
}

/// Another account, or none: a window left from before is not followed into it.
pub(crate) fn account_changed() {
    with(|env, activity| {
        env.call_method(
            activity,
            jni_str!("forgetChatWindows"),
            jni_sig!("()V"),
            &[],
        )?;
        Ok(())
    });
}

/// A window was created, which also Android does by itself when it restores one.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ChatWindowActivity_nativeOpened<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
) {
    OPENED.store(true, Ordering::SeqCst);
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ChatWindowActivity_nativeLastClosed<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
) {
    if let Err(e) = zalo_redact::catching(crate::runtime::windows_closed) {
        log::error!("chat windows: {e:?}");
    }
}
