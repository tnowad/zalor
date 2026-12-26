//! Calls into the Java objects the activity holds.

use jni::objects::{JObject, JValueOwned};
use jni::signature::RuntimeMethodSignature;
use jni::strings::JNIString;
use jni::{Env, JavaVM};
use zalor_ui::AndroidApp;

/// Runs `call` with `ZalorActivity.<holder>()`. Returns `None` if Java threw or JNI failed; the
/// details, which may quote a path or a link, are not logged.
#[expect(unsafe_code, reason = "android-activity hands out raw JNI pointers")]
pub(crate) fn with_object<T>(
    app: &AndroidApp,
    holder: &str,
    class: &str,
    call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> jni::errors::Result<T>,
) -> Option<T> {
    // SAFETY: the VM pointer is the process's Java VM.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    let done = vm.attach_current_thread(|env| -> jni::errors::Result<T> {
        // SAFETY: the activity is a global reference that outlives `android_main`; a
        // `JObject` does not delete it.
        let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr().cast()) };
        let signature = RuntimeMethodSignature::from_str(format!("()L{class};"))?;
        let done = env
            .call_method(
                &activity,
                JNIString::new(holder),
                signature.method_signature(),
                &[],
            )
            .and_then(JValueOwned::l)
            .and_then(|object| call(env, &object));
        if done.is_err() {
            env.exception_clear();
        }
        done
    });
    done.ok()
}

/// [`with_object`] on the activity that shows; `None` while there is none.
pub(crate) fn with_shown<T>(
    holder: &str,
    class: &str,
    call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> jni::errors::Result<T>,
) -> Option<T> {
    with_object(&crate::runtime::current_app()?, holder, class, call)
}
