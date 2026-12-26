//! Chat heads: says to `ChatHeads.java` which chats have one (`zalor_ui::chat_heads` decides)
//! and takes what the user does with them.
//!
//! The model is never locked from what the screens call, which run with it locked: they only
//! note what is wanted, for the next [`sync`]. [`HEADS`] is taken after the model, never before.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use jni::objects::{JClass, JObject, JString, JValue};
use jni::{EnvUnowned, jni_sig, jni_str};
use zalor_model::ConvId;
use zalor_ui::chat_heads::{self, Gate, Head, Heads, Status};
use zalor_ui::i18n::t;
use zalor_ui::mobile_notify;
use zalor_ui::notify_rules;

use super::{Java, call_on, hub, model, strings, with_string};

#[derive(Default)]
struct State {
    java: Option<Java>,
    heads: Heads,
    /// "Float as chat head" taps not carried out yet.
    floats: Vec<ConvId>,
    /// What Java was last given.
    sent: Option<Vec<Head>>,
    /// When the settings were last looked at.
    looked: Option<Instant>,
    /// The switch was off when last asked. Only zalor's own settings turn it on, through
    /// [`set_enabled`], so while off nothing needs asking.
    off: bool,
}

static HEADS: Mutex<Option<State>> = Mutex::new(None);

/// How often a drawn frame looks at the settings and the permission.
const GAP: Duration = Duration::from_millis(500);

/// Bits of `ChatHeads.status()`.
const ON: i32 = 1;
const PERMITTED: i32 = 2;
const DIRECT_TOO: i32 = 4;
const PASSCODE: i32 = 8;
const RESTRICTED_HELP: i32 = 16;
const COLLAPSE_ON_SCREEN_OFF: i32 = 32;

fn state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut guard: MutexGuard<'_, Option<State>> =
        HEADS.lock().unwrap_or_else(PoisonError::into_inner);
    f(guard.get_or_insert_with(State::default))
}

/// Gives the screens the settings rows and the menu entry.
pub(crate) fn install() {
    chat_heads::set_handling(chat_heads::Handling {
        status,
        set_enabled,
        set_direct,
        set_collapse,
        allow,
        app_info,
        float,
    });
}

/// The next frame looks again.
pub(super) fn stale() {
    state(|s| s.looked = None);
}

/// Another account: nothing of the one before stays. The model is not asked: the caller may
/// hold it.
pub(super) fn reset() {
    state(|s| {
        s.heads.clear();
        s.floats.clear();
        s.sent = Some(Vec::new());
    });
    give("", &[]);
}

/// A message the user is notified of arrived in `conv`.
pub(super) fn arrived(conv: &ConvId) {
    if state(|s| s.off) {
        return;
    }
    let (Some((model, ..)), Some(status)) = (model(), status()) else {
        return;
    };
    {
        let core = model.lock();
        let mut gate = status.gate;
        gate.passcode |= passcode(core.state());
        state(|s| s.heads.arrived(core.state(), conv, gate));
    }
    sync(true);
}

fn passcode(model: &zalor_model::State) -> bool {
    let app_lock = hub(|h| h.prefs.app_lock.clone());
    model
        .account()
        .is_some_and(|a| app_lock.get(a.user_id.as_str()).is_some())
}

/// Gives Java the heads there are to be, where they changed.
pub(super) fn sync(at_once: bool) {
    let Some((model, ..)) = model() else {
        return;
    };
    let now = Instant::now();
    let due = state(|s| {
        let due = s.java.is_some()
            && !s.off
            && (at_once
                || !s.floats.is_empty()
                || s.looked.is_none_or(|at| now.duration_since(at) >= GAP));
        if due {
            s.looked = Some(now);
        }
        due
    });
    if !due {
        return;
    }
    let Some(status) = status() else {
        return;
    };
    let (now_ms, _) = notify_rules::local_now();
    let (mutes, synced) = hub(|h| (h.prefs.mutes.clone(), h.prefs.mutes_synced));
    let (account, shown) = {
        let core = model.lock();
        let model = core.state();
        let pending = model.pending_mute_updates().to_vec();
        let mutes = mobile_notify::mutes_with_pending(&mutes, &pending, synced);
        let mut gate: Gate = status.gate;
        gate.passcode |= passcode(model);
        let account = model
            .account()
            .map(|a| a.user_id.as_str().to_owned())
            .unwrap_or_default();
        let shown = state(|s| {
            for conv in std::mem::take(&mut s.floats) {
                s.heads.float(model, &conv, gate);
            }
            s.heads.shown(model, &mutes, now_ms, gate)
        });
        (account, shown)
    };
    let changed = state(|s| {
        let changed = s.sent.as_ref() != Some(&shown);
        if changed {
            s.sent = Some(shown.clone());
        }
        changed
    });
    if changed {
        give(&account, &shown);
    }
}

fn give(account: &str, shown: &[Head]) {
    // Only a picture already on disk: a head fetches nothing.
    let avatars: Vec<String> = shown
        .iter()
        .map(|h| {
            h.avatar_url
                .as_deref()
                .and_then(zalor_backend::real::cached_picture_path)
                .and_then(|path| path.to_str().map(str::to_owned))
                .unwrap_or_default()
        })
        .collect();
    let convs: Vec<&str> = shown.iter().map(|h| h.conv.as_str()).collect();
    let names: Vec<&str> = shown.iter().map(|h| h.name.as_str()).collect();
    let avatars: Vec<&str> = avatars.iter().map(String::as_str).collect();
    let unread: Vec<i32> = shown
        .iter()
        .map(|h| i32::try_from(h.unread).unwrap_or(i32::MAX))
        .collect();
    // In the order ChatHeads.labels has them.
    let labels = [
        t("chat_heads.a11y"),
        t("chat_heads.a11y_unread"),
        t("chat_heads.remove"),
        t("chat_heads.move"),
        t("chat_heads.close"),
        t("chat_heads.open_in_app"),
        t("chat_heads.collapse"),
    ];
    call("update", |env, object| {
        let account = env.new_string(account)?;
        let convs = strings(env, &convs)?;
        let names = strings(env, &names)?;
        let avatars = strings(env, &avatars)?;
        let counts = env.new_int_array(unread.len())?;
        counts.set_region(env, 0, &unread)?;
        let labels = strings(env, &labels)?;
        env.call_method(
            object,
            jni_str!("update"),
            jni_sig!(
                "(Ljava/lang/String;[Ljava/lang/String;[Ljava/lang/String;[Ljava/lang/String;[I\
                 [Ljava/lang/String;)V"
            ),
            &[
                JValue::Object(&account),
                JValue::Object(&convs),
                JValue::Object(&names),
                JValue::Object(&avatars),
                JValue::Object(&counts),
                JValue::Object(&labels),
            ],
        )?;
        Ok(())
    });
}

fn call(what: &str, run: impl FnOnce(&mut jni::Env<'_>, &JObject<'_>) -> jni::errors::Result<()>) {
    call_on(state(|s| s.java.clone()), what, run);
}

/// The settings and the permission as Java has them now.
fn status() -> Option<Status> {
    let mut bits = None;
    call("status", |env, object| {
        bits = Some(
            env.call_method(object, jni_str!("status"), jni_sig!("()I"), &[])?
                .i()?,
        );
        Ok(())
    });
    if let Some(bits) = bits {
        state(|s| s.off = bits & ON == 0);
    }
    bits.map(|bits| Status {
        gate: Gate {
            enabled: bits & ON != 0,
            permitted: bits & PERMITTED != 0,
            direct: bits & DIRECT_TOO != 0,
            passcode: bits & PASSCODE != 0,
        },
        restricted_help: bits & RESTRICTED_HELP != 0,
        collapse_on_screen_off: bits & COLLAPSE_ON_SCREEN_OFF != 0,
    })
}

fn set_enabled(on: bool) {
    call("setEnabled", |env, object| {
        env.call_method(
            object,
            jni_str!("setEnabled"),
            jni_sig!("(Z)V"),
            &[JValue::Bool(on)],
        )?;
        Ok(())
    });
    // Java dropped its heads: the set goes too, and is given anew.
    state(|s| {
        if !on {
            s.heads.clear();
        }
        s.sent = None;
        s.looked = None;
        s.off = !on;
    });
}

fn set_direct(on: bool) {
    call("setDirect", |env, object| {
        env.call_method(
            object,
            jni_str!("setDirect"),
            jni_sig!("(Z)V"),
            &[JValue::Bool(on)],
        )?;
        Ok(())
    });
}

fn set_collapse(on: bool) {
    call("setCollapse", |env, object| {
        env.call_method(
            object,
            jni_str!("setCollapse"),
            jni_sig!("(Z)V"),
            &[JValue::Bool(on)],
        )?;
        Ok(())
    });
}

fn plain(name: &'static jni::strings::JNIStr, what: &str) {
    call(what, |env, object| {
        env.call_method(object, name, jni_sig!("()V"), &[])?;
        Ok(())
    });
}

fn allow() {
    plain(jni_str!("allow"), "allow");
}

fn app_info() {
    plain(jni_str!("appInfo"), "appInfo");
}

fn float(conv: &ConvId) {
    state(|s| s.floats.push(conv.clone()));
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ChatHeads_nativeAttach<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    object: JObject<'local>,
) {
    env.with_env(|env| {
        let java = Java::new(env, &object)?;
        state(|s| {
            s.java = Some(java);
            s.sent = None;
        });
        Ok::<_, jni::errors::Error>(())
    })
    .resolve::<zalor_ui::jni_policy::Quiet>();
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ChatHeads_nativeDismissed<'local>(
    env: EnvUnowned<'local>,
    _class: JClass<'local>,
    conv: JString<'local>,
) {
    with_string(env, &conv, |conv| {
        state(|s| {
            s.heads.dismiss(&ConvId::new(conv));
            s.sent = None;
        });
    });
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ChatHeads_nativeOpened<'local>(
    env: EnvUnowned<'local>,
    _class: JClass<'local>,
    conv: JString<'local>,
) {
    with_string(env, &conv, |conv| {
        state(|s| {
            s.heads
                .set_opened((!conv.is_empty()).then(|| ConvId::new(conv)));
        });
    });
}
