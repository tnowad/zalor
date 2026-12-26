//! The system's alarms for reminders while zalor is not running (`ReminderAlarms.java`). The
//! model says which times are to come; only those leave, never what a reminder says.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use jni::objects::{JClass, JLongArray, JObject, JValue};
use jni::refs::Global;
use jni::{Env, JavaVM, jni_sig, jni_str};
use zalor_model::planner::Alarm;
use zalor_ui::i18n::t;
use zalor_ui::{AndroidApp, SharedModel};

/// The system shows no notification of the app, as last asked.
static BLOCKED: AtomicBool = AtomicBool::new(false);
/// How often the system is asked.
const ASK_EVERY: Duration = Duration::from_secs(30);

/// Whether the system shows nothing of the app; asked without a call into Java.
pub(crate) fn blocked() -> bool {
    BLOCKED.load(Ordering::SeqCst)
}

/// Follows `model`'s reminders. Call before the model thread starts.
pub(crate) fn install(app: &AndroidApp, model: &SharedModel) {
    let (tx, rx) = mpsc::channel::<(Vec<Alarm>, bool)>();
    let app = app.clone();
    // Java is called from here, never with the model locked.
    let spawned = std::thread::Builder::new()
        .name("zalor-alarms".into())
        .spawn(move || {
            if let Err(e) = run(app, &rx) {
                log::warn!("reminders are not handed to the system: {e}");
            }
        });
    match spawned {
        Ok(_) => model.lock().set_alarms(move |times, said| {
            // The thread has said why when it is gone.
            let _ = tx.send((times, said));
        }),
        Err(e) => log::warn!("reminders are not handed to the system: {e}"),
    }
}

#[expect(unsafe_code, reason = "android-activity hands out raw JNI pointers")]
fn run(app: AndroidApp, rx: &mpsc::Receiver<(Vec<Alarm>, bool)>) -> jni::errors::Result<()> {
    // SAFETY: the VM pointer is the process's Java VM.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    let alarms = vm.attach_current_thread(|env| {
        // SAFETY: the activity is a global reference that outlives `android_main`; a `JObject`
        // does not delete it.
        let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr().cast()) };
        let created = create(env, &activity);
        if created.is_err() {
            env.exception_clear();
        }
        created
    })?;
    // This thread lives as long as the process: it must not keep the activity alive.
    drop(app);
    let (mut last, mut off) = (None, false);
    loop {
        ask(&vm, alarms.as_ref());
        let got = match rx.recv_timeout(ASK_EVERY) {
            Ok(given) => Some(given),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        };
        // Switched off in zalor: no alarm, until it is on again.
        let now_off = crate::notify::off();
        let said = got.as_ref().is_some_and(|(_, said)| *said);
        let changed = got.is_some() || now_off != off;
        (last, off) = (got.map(|(times, _)| times).or(last), now_off);
        let Some(times) = last.as_ref().filter(|_| changed) else {
            continue;
        };
        let times: &[Alarm] = if off { &[] } else { times };
        let given = vm.attach_current_thread(|env| {
            let done = give(env, alarms.as_ref(), times, said);
            if done.is_err() {
                env.exception_clear();
            }
            done
        });
        if let Err(e) = given {
            log::warn!("cannot set the reminder alarms: {e}");
        }
    }
}

fn ask(vm: &JavaVM, alarms: &JObject<'_>) {
    let asked = vm.attach_current_thread(|env| -> jni::errors::Result<bool> {
        let done = env
            .call_method(alarms, jni_str!("blocked"), jni_sig!(() -> jboolean), &[])
            .and_then(jni::JValueOwned::z);
        if done.is_err() {
            env.exception_clear();
        }
        done
    });
    if let Ok(blocked) = asked {
        BLOCKED.store(blocked, Ordering::SeqCst);
    }
}

/// The class comes from the activity's class loader: `FindClass` on a thread attached from
/// Rust sees only the system's classes.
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
    let name = env.new_string("io.github.tnowad.zalor.ReminderAlarms")?;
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

fn give(
    env: &mut Env<'_>,
    alarms: &JObject<'_>,
    times: &[Alarm],
    said: bool,
) -> jni::errors::Result<()> {
    let at: Vec<i64> = times.iter().map(|a| a.at).collect();
    // `AlarmTimes.MOMENT` for one that is no time of day.
    let local: Vec<i64> = times.iter().map(|a| a.local.unwrap_or(i64::MIN)).collect();
    let array = JLongArray::new(env, at.len())?;
    array.set_region(env, 0, &at)?;
    let locals = JLongArray::new(env, local.len())?;
    locals.set_region(env, 0, &local)?;
    // The words are the app's language, and the same for every reminder.
    let title = env.new_string("zalor")?;
    let text = env.new_string(t("agenda.alarm.text"))?;
    let channel = env.new_string(t("model.reminder"))?;
    env.call_method(
        alarms,
        jni_str!("update"),
        jni_sig!("([J[JZLjava/lang/String;Ljava/lang/String;Ljava/lang/String;)V"),
        &[
            JValue::Object(&array),
            JValue::Object(&locals),
            JValue::Bool(said),
            JValue::Object(&title),
            JValue::Object(&text),
            JValue::Object(&channel),
        ],
    )?;
    Ok(())
}
