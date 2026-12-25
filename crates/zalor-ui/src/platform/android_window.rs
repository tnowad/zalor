//! What `SystemUi.java` says about the window, and what it is told: the parts the system bars,
//! the cut-outs and the keyboard cover, and Back.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use jni::objects::{JClass, JObject, JValue};
use jni::refs::Global;
use jni::{EnvUnowned, JavaVM, jni_sig, jni_str};
use winit::platform::android::activity::AndroidApp;

/// Left, top, right, bottom in pixels; `None` before Android 11, where the window is not drawn
/// under the bars and the content rect says it.
static INSETS: Mutex<Option<[i32; 4]>> = Mutex::new(None);
static BACK: AtomicBool = AtomicBool::new(false);

pub(crate) fn insets() -> Option<[i32; 4]> {
    *INSETS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether the system's Back was pressed where zalor asked for it (Android 13).
pub(crate) fn take_back() -> bool {
    BACK.swap(false, Ordering::Relaxed)
}

/// Tells the activity whether Back has something to close, and whether the app is dark (the
/// bars' icons go over it).
#[expect(unsafe_code, reason = "android-activity hands out raw JNI pointers")]
pub(crate) fn tell(app: &AndroidApp, back: bool, dark: bool) {
    // Safety: both pointers come from android-activity, which keeps them (the activity as a
    // global reference) for as long as `app` lives.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    let done = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
        let raw: jni::sys::jobject = app.activity_as_ptr().cast();
        // Safety: as above.
        let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&raw)? };
        env.call_method(
            activity.as_ref(),
            jni_str!("windowState"),
            jni_sig!("(ZZ)V"),
            &[JValue::Bool(back), JValue::Bool(dark)],
        )?;
        Ok(())
    });
    if done.is_err() {
        log::warn!("cannot tell the window");
    }
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_SystemUi_nativeInsets<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
) {
    let new = Some([left, top, right, bottom]);
    let old = std::mem::replace(
        &mut *INSETS.lock().unwrap_or_else(PoisonError::into_inner),
        new,
    );
    if old != new {
        crate::platform::wake();
    }
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_SystemUi_nativeBack<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
) {
    BACK.store(true, Ordering::Relaxed);
    crate::platform::wake();
}

/// `onTrimMemory`, from the UI thread of the activity: also while no frame is drawn.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_SystemUi_nativeTrimMemory<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
) {
    crate::platform::trim_memory();
}
