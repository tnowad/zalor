//! [`Device`] on Android: the calls go to `Guard.java`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use jni::objects::{JClass, JObject, JValue};
use jni::{Env, EnvUnowned, jni_sig, jni_str};
use zalor_ui::i18n::t;
use zalor_ui::platform::device::{Biometric, Device, set_device};
use zalor_ui::platform::wake;

/// What Java said, until it says something changed: asking it reads the Keystore.
static STATES: Mutex<Option<HashMap<String, Biometric>>> = Mutex::new(None);
static UNLOCKED: Mutex<Option<u64>> = Mutex::new(None);

fn states() -> std::sync::MutexGuard<'static, Option<HashMap<String, Biometric>>> {
    STATES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Enrolments may have changed while the app was away.
pub(crate) fn forget_states() {
    *states() = None;
}

pub(crate) fn install() {
    set_device(Arc::new(Guard));
}

struct Guard;

impl Guard {
    #[expect(
        clippy::unused_self,
        reason = "the handle holds no activity of its own"
    )]
    fn call<T>(
        &self,
        call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> jni::errors::Result<T>,
    ) -> Option<T> {
        crate::java::with_shown("guard", "io/github/tnowad/zalor/Guard", call)
    }

    fn get(&self, method: &'static jni::strings::JNIStr, default: bool) -> bool {
        self.call(|env, guard| env.call_method(guard, method, jni_sig!("()Z"), &[])?.z())
            .unwrap_or(default)
    }

    fn set(&self, method: &'static jni::strings::JNIStr, on: bool) {
        let _ = self.call(|env, guard| {
            env.call_method(guard, method, jni_sig!("(Z)V"), &[JValue::Bool(on)])?;
            Ok(())
        });
    }
}

impl Device for Guard {
    fn biometric(&self, account: &str) -> Biometric {
        if let Some(state) = states().as_ref().and_then(|s| s.get(account)) {
            return *state;
        }
        let code = self.call(|env, guard| {
            let account = env.new_string(account)?;
            env.call_method(
                guard,
                jni_str!("biometric"),
                jni_sig!((java.lang.String) -> jint),
                &[JValue::Object(&account)],
            )?
            .i()
        });
        // Not remembered: the activity may still be starting.
        let Some(code) = code else {
            return Biometric::Unavailable;
        };
        let state = match code {
            1 => Biometric::Off,
            2 => Biometric::On,
            3 => Biometric::Changed,
            _ => Biometric::Unavailable,
        };
        states()
            .get_or_insert_default()
            .insert(account.to_owned(), state);
        state
    }

    fn set_biometric(&self, account: &str, on: bool) {
        let _ = self.call(|env, guard| {
            let account = env.new_string(account)?;
            let title = env.new_string(t("applock.prompt_enable"))?;
            let cancel = env.new_string(t("common.cancel"))?;
            env.call_method(
                guard,
                jni_str!("setBiometric"),
                jni_sig!((java.lang.String, jboolean, java.lang.String, java.lang.String) -> void),
                &[
                    JValue::Object(&account),
                    JValue::Bool(on),
                    JValue::Object(&title),
                    JValue::Object(&cancel),
                ],
            )?;
            Ok(())
        });
        forget_states();
    }

    fn ask_biometric(&self, account: &str, ticket: u64) -> bool {
        self.call(|env, guard| {
            let account = env.new_string(account)?;
            let title = env.new_string(t("applock.prompt_title"))?;
            let cancel = env.new_string(t("applock.prompt_passcode"))?;
            env.call_method(
                guard,
                jni_str!("ask"),
                jni_sig!((java.lang.String, jlong, java.lang.String, java.lang.String) -> jboolean),
                &[
                    JValue::Object(&account),
                    JValue::Long(ticket.cast_signed()),
                    JValue::Object(&title),
                    JValue::Object(&cancel),
                ],
            )?
            .z()
        })
        .unwrap_or(false)
    }

    fn take_unlocked(&self) -> Option<u64> {
        UNLOCKED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    fn hides_screen(&self) -> bool {
        self.get(jni_str!("hidesScreen"), true)
    }

    fn set_hides_screen(&self, on: bool) {
        self.set(jni_str!("setHidesScreen"), on);
    }

    fn passcode_set(&self, set: bool) {
        self.set(jni_str!("passcodeSet"), set);
    }

    fn on_lock_screen(&self) -> bool {
        self.get(jni_str!("lockScreenShown"), true)
    }

    fn set_on_lock_screen(&self, on: bool) {
        self.set(jni_str!("setLockScreenShown"), on);
    }
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_Guard_nativeUnlocked<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    ticket: i64,
) {
    *UNLOCKED.lock().unwrap_or_else(PoisonError::into_inner) = Some(ticket.cast_unsigned());
    wake();
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_Guard_nativeChanged<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
) {
    forget_states();
    wake();
}
