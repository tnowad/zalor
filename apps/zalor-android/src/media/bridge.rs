//! The one `MediaBridge` object and how Rust threads call it.

use std::sync::OnceLock;

use jni::objects::{JClass, JObject, JValue};
use jni::refs::Global;
use jni::strings::JNIString;
use jni::{Env, JavaVM, jni_sig, jni_str};
use zalor_ui::AndroidApp;

struct Bridge {
    vm: JavaVM,
    object: Global<JObject<'static>>,
}

static BRIDGE: OnceLock<Bridge> = OnceLock::new();

/// Creates the Java object. Its class comes from the activity's class loader: `FindClass` on a
/// thread attached from Rust sees only the system's classes.
#[expect(unsafe_code, reason = "android-activity hands out raw JNI pointers")]
pub(super) fn init(app: &AndroidApp) -> jni::errors::Result<()> {
    // SAFETY: the VM pointer is the process's Java VM.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    let object = vm.attach_current_thread(|env| {
        // SAFETY: the activity is a global reference that outlives `android_main`; a `JObject`
        // does not delete it.
        let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr().cast()) };
        let created = create(env, &activity);
        if created.is_err() {
            env.exception_describe();
            env.exception_clear();
        }
        created
    })?;
    let _ = BRIDGE.set(Bridge { vm, object });
    Ok(())
}

fn create(
    env: &mut Env<'_>,
    activity: &JObject<'_>,
) -> jni::errors::Result<Global<JObject<'static>>> {
    let loader = env
        .call_method(
            activity,
            jni_str!("getClassLoader"),
            jni_sig!(() -> java.lang.ClassLoader),
            &[],
        )?
        .l()?;
    let name = env.new_string("io.github.tnowad.zalor.MediaBridge")?;
    let class = env
        .call_method(
            &loader,
            jni_str!("loadClass"),
            jni_sig!((java.lang.String) -> java.lang.Class),
            &[JValue::Object(&name)],
        )?
        .l()?;
    let class = env.cast_local::<JClass>(class)?;
    let object = env.new_object(
        &class,
        jni_sig!((android.app.Activity) -> void),
        &[JValue::Object(activity)],
    )?;
    env.new_global_ref(object)
}

/// Runs `call` with the bridge object on the current thread.
fn with<T>(
    call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> jni::errors::Result<T>,
) -> Result<T, String> {
    let bridge = BRIDGE.get().ok_or("the media bridge did not start")?;
    bridge
        .vm
        .attach_current_thread(|env| {
            let result = call(env, bridge.object.as_ref());
            if result.is_err() {
                env.exception_describe();
                env.exception_clear();
            }
            result
        })
        .map_err(|e: jni::errors::Error| e.to_string())
}

/// Runs `call` on the current thread, attached to the Java VM.
pub(super) fn with_env(
    call: impl FnOnce(&mut Env<'_>) -> jni::errors::Result<()>,
) -> Result<(), String> {
    with(|env, _| call(env))
}

/// Calls a method that takes nothing and returns an `int`.
pub(super) fn call_int(method: &str) -> Result<i32, String> {
    with(|env, bridge| {
        env.call_method(bridge, JNIString::new(method), jni_sig!(() -> jint), &[])?
            .i()
    })
}

/// `MediaBridge.permissionAccess`.
pub(super) fn call_permission(device: i32, ask: bool) -> Result<i32, String> {
    with(|env, bridge| {
        env.call_method(
            bridge,
            jni_str!("permissionAccess"),
            jni_sig!((jint, jboolean) -> jint),
            &[JValue::Int(device), JValue::Bool(ask)],
        )?
        .i()
    })
}

/// Calls a method that takes a session and returns nothing.
pub(super) fn call_with_session(method: &str, session: i64) -> Result<(), String> {
    with(|env, bridge| {
        env.call_method(
            bridge,
            JNIString::new(method),
            jni_sig!((jlong) -> void),
            &[JValue::Long(session)],
        )?
        .v()
    })
}

/// Calls a method that takes a `boolean` and returns nothing.
pub(super) fn call_set(method: &str, value: bool) -> Result<(), String> {
    with(|env, bridge| {
        env.call_method(
            bridge,
            JNIString::new(method),
            jni_sig!((jboolean) -> void),
            &[JValue::Bool(value)],
        )?
        .v()
    })
}

/// Calls a method that takes an `int` and returns nothing.
pub(super) fn call_with_int(method: &str, value: i32) -> Result<(), String> {
    with(|env, bridge| {
        env.call_method(
            bridge,
            JNIString::new(method),
            jni_sig!((jint) -> void),
            &[JValue::Int(value)],
        )?
        .v()
    })
}

/// Calls a method that takes nothing and returns a `boolean`.
pub(super) fn call_bool(method: &str) -> Result<bool, String> {
    with(|env, bridge| {
        env.call_method(
            bridge,
            JNIString::new(method),
            jni_sig!(() -> jboolean),
            &[],
        )?
        .z()
    })
}

/// Calls a method that takes a session and a `boolean` and returns nothing.
pub(super) fn call_with_session_set(method: &str, session: i64, value: bool) -> Result<(), String> {
    with(|env, bridge| {
        env.call_method(
            bridge,
            JNIString::new(method),
            jni_sig!((jlong, jboolean) -> void),
            &[JValue::Long(session), JValue::Bool(value)],
        )?
        .v()
    })
}

/// Calls a method that takes nothing and returns nothing.
pub(super) fn call_void(method: &str) -> Result<(), String> {
    with(|env, bridge| {
        env.call_method(bridge, JNIString::new(method), jni_sig!(() -> void), &[])?
            .v()
    })
}
