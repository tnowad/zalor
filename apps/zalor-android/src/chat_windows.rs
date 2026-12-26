//! Chats in windows of their own on a large screen (`ChatWindowActivity.java`): the main
//! window's activity says whether the screen is large, and starts them.

use std::sync::{Mutex, PoisonError};

use jni::objects::{JObject, JValue};
use jni::refs::Global;
use jni::{Env, JavaVM, jni_sig, jni_str};
use zalor_ui::AndroidApp;
use zalor_ui::host::ChatWindows;

static ACTIVITY: Mutex<Option<(JavaVM, Global<JObject<'static>>)>> = Mutex::new(None);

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
            *ACTIVITY.lock().unwrap_or_else(PoisonError::into_inner) = Some((vm, activity));
            zalor_ui::host::set_chat_windows(Box::new(Windows));
        }
        Err(e) => log::warn!("no chat windows: {e}"),
    }
}

struct Windows;

fn with<T>(call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> jni::errors::Result<T>) -> Option<T> {
    let held = ACTIVITY.lock().unwrap_or_else(PoisonError::into_inner);
    let (vm, activity) = held.as_ref()?;
    vm.attach_current_thread(|env| {
        let answer = call(env, activity.as_obj());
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

    fn open(&self, account: &str, conv: &str) {
        with(|env, activity| {
            let account = env.new_string(account)?;
            let conv = env.new_string(conv)?;
            env.call_method(
                activity,
                jni_str!("openChatWindow"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;)V"),
                &[JValue::Object(&account), JValue::Object(&conv)],
            )?;
            Ok(())
        });
    }
}
