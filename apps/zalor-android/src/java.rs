//! Calls into the Java objects the activity holds.

use jni::Env;
use jni::objects::{JObject, JValueOwned};
use jni::signature::RuntimeMethodSignature;
use jni::strings::JNIString;

use crate::host::Host;

/// Runs `call` with `<host>.<holder>()`, on `ZalorActivity` or `HeadlessHost`. Returns `None` if
/// Java threw or JNI failed; the details, which may quote a path or a link, are not logged.
pub(crate) fn with_object<T>(
    host: &Host,
    holder: &str,
    class: &str,
    call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> jni::errors::Result<T>,
) -> Option<T> {
    host.with_context(|env, context| {
        let signature = RuntimeMethodSignature::from_str(format!("()L{class};"))?;
        env.call_method(
            context,
            JNIString::new(holder),
            signature.method_signature(),
            &[],
        )
        .and_then(JValueOwned::l)
        .and_then(|object| call(env, &object))
    })
    .ok()
}

/// [`with_object`] on the activity that shows; `None` while there is none.
pub(crate) fn with_shown<T>(
    holder: &str,
    class: &str,
    call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> jni::errors::Result<T>,
) -> Option<T> {
    let window = Host::Window(crate::runtime::current_app()?);
    with_object(&window, holder, class, call)
}
