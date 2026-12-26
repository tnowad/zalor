//! What the Android app tells the diagnostics page ([`zalor_ui::diagnostics`]): the phone's
//! Android version, the permissions and limits, and why the system ended the last process.
//! Nothing here asks for a permission.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use jni::objects::{JObject, JValue};
use jni::{Env, JavaVM, jni_sig, jni_str};
use zalor_ui::AndroidApp;
use zalor_ui::diagnostics::checks::{Check, CheckId, Probe, Status, set_probe};
use zalor_ui::diagnostics::crash;

/// Set when the Keystore seals the secrets.
pub(crate) static KEYSTORE: AtomicBool = AtomicBool::new(false);
/// `ApplicationExitInfo` and the history of exits came with Android 11.
const API_EXIT_REASONS: i32 = 30;
const API_NOTIFICATION_SWITCH: i32 = 24;

/// Keeps the log and crash records in the app's private directory, takes in why the last
/// process ended, and answers the self-checks. Call after the private directories are set.
pub(crate) fn install(app: &AndroidApp) {
    if let Some(files) = app.internal_data_path() {
        zalor_ui::diagnostics::install(&files.join(zalo_redact::report::FOLDER));
    }
    let exit = with_activity(app, last_exit);
    if let Some(Some((reason, at_ms))) = exit {
        let (name, serious) = reason_name(reason);
        crash::system_exit(name, at_ms, serious);
    }
    set_probe(Arc::new(Phone));
}

/// The fixed words for `ApplicationExitInfo.REASON_*`, and whether to tell the user. Ending
/// for memory in the background is ordinary on a phone.
fn reason_name(reason: i32) -> (&'static str, bool) {
    match reason {
        1 => ("exit self", false),
        2 => ("signaled", false),
        3 => ("low memory", false),
        4 => ("crash", true),
        5 => ("native crash", true),
        6 => ("not responding", true),
        7 => ("initialization failure", true),
        8 => ("permission change", false),
        9 => ("excessive resource use", true),
        10 => ("user requested", false),
        11 => ("user stopped", false),
        12 => ("dependency died", false),
        14 => ("freezer", false),
        15 => ("package state change", false),
        16 => ("package updated", false),
        _ => ("other", false),
    }
}

#[expect(
    unsafe_code,
    reason = "the Java VM and the activity come as raw pointers"
)]
fn with_activity<T>(
    app: &AndroidApp,
    call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> jni::errors::Result<T>,
) -> Option<T> {
    // SAFETY: the VM pointer is the process's Java VM.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    vm.attach_current_thread(|env| -> jni::errors::Result<T> {
        // SAFETY: the activity is a global reference that outlives `android_main`; a
        // `JObject` does not delete it.
        let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr().cast()) };
        let done = call(env, &activity);
        if done.is_err() {
            env.exception_clear();
        }
        done
    })
    .ok()
}

fn sdk(env: &mut Env<'_>) -> jni::errors::Result<i32> {
    env.get_static_field(
        jni_str!("android/os/Build$VERSION"),
        jni_str!("SDK_INT"),
        jni_sig!(jint),
    )?
    .i()
}

fn service<'a>(
    env: &mut Env<'a>,
    activity: &JObject<'_>,
    name: &str,
) -> jni::errors::Result<JObject<'a>> {
    let name = env.new_string(name)?;
    env.call_method(
        activity,
        jni_str!("getSystemService"),
        jni_sig!((java.lang.String) -> java.lang.Object),
        &[JValue::Object(&name)],
    )?
    .l()
}

/// The reason and time (ms) of the newest recorded exit.
fn last_exit(env: &mut Env<'_>, activity: &JObject<'_>) -> jni::errors::Result<Option<(i32, i64)>> {
    if sdk(env)? < API_EXIT_REASONS {
        return Ok(None);
    }
    let manager = service(env, activity, "activity")?;
    let own = JObject::null();
    let list = env
        .call_method(
            &manager,
            jni_str!("getHistoricalProcessExitReasons"),
            jni_sig!((java.lang.String, jint, jint) -> java.util.List),
            &[JValue::Object(&own), JValue::Int(0), JValue::Int(1)],
        )?
        .l()?;
    let size = env
        .call_method(&list, jni_str!("size"), jni_sig!(() -> jint), &[])?
        .i()?;
    if size == 0 {
        return Ok(None);
    }
    let info = env
        .call_method(
            &list,
            jni_str!("get"),
            jni_sig!((jint) -> java.lang.Object),
            &[JValue::Int(0)],
        )?
        .l()?;
    let reason = env
        .call_method(&info, jni_str!("getReason"), jni_sig!(() -> jint), &[])?
        .i()?;
    let at = env
        .call_method(&info, jni_str!("getTimestamp"), jni_sig!(() -> jlong), &[])?
        .j()?;
    Ok(Some((reason, at)))
}

fn granted(env: &mut Env<'_>, activity: &JObject<'_>, name: &str) -> jni::errors::Result<Status> {
    let name = env.new_string(name)?;
    let result = env
        .call_method(
            activity,
            jni_str!("checkSelfPermission"),
            jni_sig!((java.lang.String) -> jint),
            &[JValue::Object(&name)],
        )?
        .i()?;
    // Not granted yet is ordinary: it is asked when a feature needs it.
    Ok(if result == 0 {
        Status::Ok
    } else {
        Status::Limited
    })
}

fn notifications(env: &mut Env<'_>, activity: &JObject<'_>) -> jni::errors::Result<Status> {
    if sdk(env)? < API_NOTIFICATION_SWITCH {
        return Ok(Status::Unknown);
    }
    let manager = service(env, activity, "notification")?;
    let on = env
        .call_method(
            &manager,
            jni_str!("areNotificationsEnabled"),
            jni_sig!(() -> jboolean),
            &[],
        )?
        .z()?;
    Ok(if on { Status::Ok } else { Status::Problem })
}

fn battery(env: &mut Env<'_>, activity: &JObject<'_>) -> jni::errors::Result<Status> {
    let manager = service(env, activity, "power")?;
    let package = env
        .call_method(
            activity,
            jni_str!("getPackageName"),
            jni_sig!(() -> java.lang.String),
            &[],
        )?
        .l()?;
    let exempt = env
        .call_method(
            &manager,
            jni_str!("isIgnoringBatteryOptimizations"),
            jni_sig!((java.lang.String) -> jboolean),
            &[JValue::Object(&package)],
        )?
        .z()?;
    // Limited: the system may delay messages while the phone rests.
    Ok(if exempt { Status::Ok } else { Status::Limited })
}

struct Phone;

/// Asks the activity that shows.
fn ask_activity<T>(
    call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> jni::errors::Result<T>,
) -> Option<T> {
    with_activity(&crate::runtime::current_app()?, call)
}

impl Probe for Phone {
    fn system(&self) -> String {
        let sdk = ask_activity(|env, _| sdk(env));
        format!(
            "android {} API {}",
            std::env::consts::ARCH,
            sdk.map_or_else(|| "?".to_owned(), |v| v.to_string())
        )
    }

    fn checks(&self) -> Vec<Check> {
        let ask = |id, call: fn(&mut Env<'_>, &JObject<'_>) -> jni::errors::Result<Status>| {
            Check::new(id, ask_activity(call).unwrap_or(Status::Unknown))
        };
        let keystore = if KEYSTORE.load(Ordering::Relaxed) {
            Status::Ok
        } else {
            Status::Problem
        };
        let background = if zalor_ui::mobile_notify::background_delivery() {
            Status::Ok
        } else {
            Status::Limited
        };
        vec![
            Check::new(CheckId::Keyring, keystore),
            Check::new(CheckId::Background, background),
            ask(CheckId::Notifications, notifications),
            ask(CheckId::Battery, battery),
            ask(CheckId::Microphone, |env, a| {
                granted(env, a, "android.permission.RECORD_AUDIO")
            }),
            ask(CheckId::Camera, |env, a| {
                granted(env, a, "android.permission.CAMERA")
            }),
        ]
    }
}
