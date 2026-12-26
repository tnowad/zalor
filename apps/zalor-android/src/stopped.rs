//! Telling the user that messages have stopped, when zalor's window is not there to: the calls
//! into `StoppedNotice.java`, which outlives the activity.

use std::sync::{Mutex, PoisonError};

use jni::objects::{JObject, JValue};
use jni::refs::Global;
use jni::{Env, JavaVM, jni_sig, jni_str};
use zalor_ui::AndroidApp;
use zalor_ui::i18n::t;

use crate::lifecycle::Stopped;

struct Java {
    vm: JavaVM,
    notice: Global<JObject<'static>>,
}

static JAVA: Mutex<Option<Java>> = Mutex::new(None);
/// What was last said.
static SAID: Mutex<Option<Stopped>> = Mutex::new(None);

/// Takes a new activity's `StoppedNotice`.
#[expect(unsafe_code, reason = "android-activity hands out raw JNI pointers")]
pub(crate) fn attach(app: &AndroidApp) {
    let notice = crate::java::with_shown(
        "stoppedNotice",
        "io/github/tnowad/zalor/StoppedNotice",
        |env, notice| env.new_global_ref(notice),
    );
    if let Some(notice) = notice {
        // SAFETY: the VM pointer is the process's Java VM.
        let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
        *JAVA.lock().unwrap_or_else(PoisonError::into_inner) = Some(Java { vm, notice });
    }
}

/// Says why messages stopped, or takes it back with `None`. `ending`: the process goes next,
/// so it is posted even if the window still counts as in front.
pub(crate) fn say(now: Option<Stopped>, ending: bool) {
    let mut said = SAID.lock().unwrap_or_else(PoisonError::into_inner);
    if *said == now && !ending {
        return;
    }
    *said = now;
    let words = now.map(|why| {
        t(match why {
            Stopped::TakenOver => "notify.stopped_taken_over",
            Stopped::Expired => "notify.stopped_expired",
            Stopped::Lost => "notify.stopped_lost",
        })
    });
    call(|env, notice| {
        let Some(words) = words else {
            env.call_method(notice, jni_str!("withdraw"), jni_sig!("()V"), &[])?;
            return Ok(());
        };
        let channel = env.new_string(t("notify.channel_stopped"))?;
        let title = env.new_string(t("notify.stopped_title"))?;
        let words = env.new_string(words)?;
        env.call_method(
            notice,
            jni_str!("say"),
            jni_sig!("(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Z)V"),
            &[
                JValue::Object(&channel),
                JValue::Object(&title),
                JValue::Object(&words),
                JValue::Bool(ending),
            ],
        )?;
        Ok(())
    });
}

fn call(call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> jni::errors::Result<()>) {
    let java = JAVA.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(java) = java.as_ref() else {
        return;
    };
    let done = java
        .vm
        .attach_current_thread(|env| -> jni::errors::Result<()> {
            let done = call(env, java.notice.as_ref());
            if done.is_err() {
                env.exception_clear();
            }
            done
        });
    if done.is_err() {
        log::warn!("cannot say that messages stopped");
    }
}
