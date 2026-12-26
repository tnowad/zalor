//! What `SystemUi.java` says about the window, and what it is told: the parts the system bars,
//! the cut-outs and the keyboard cover, and Back.

use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Mutex, PoisonError};

use jni::objects::{JClass, JObject, JString, JValue};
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

/// The pointer a mouse shows over what it is on (`desktop_mode::pointer_icon`).
#[expect(unsafe_code, reason = "android-activity hands out raw JNI pointers")]
pub(crate) fn tell_pointer(app: &AndroidApp, icon: i32) {
    // Safety: as in `tell`.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    let done = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
        let raw: jni::sys::jobject = app.activity_as_ptr().cast();
        // Safety: as above.
        let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&raw)? };
        env.call_method(
            activity.as_ref(),
            jni_str!("pointerIcon"),
            jni_sig!("(I)V"),
            &[JValue::Int(icon)],
        )?;
        Ok(())
    });
    if let Err(e) = done {
        log::warn!("the pointer is not shaped: {e}");
    }
}

/// Tells the activity whether the app is dark (the bars' icons go over it).
#[expect(unsafe_code, reason = "android-activity hands out raw JNI pointers")]
pub(crate) fn tell(app: &AndroidApp, dark: bool) {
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
            jni_sig!("(Z)V"),
            &[JValue::Bool(dark)],
        )?;
        Ok(())
    });
    if done.is_err() {
        log::warn!("cannot tell the window");
    }
}

/// Whether the window was laid out anew since the last frame (before Android 11).
static MOVED: AtomicBool = AtomicBool::new(false);

/// Before Android 11: whether the layout changed, once. The content rect may follow a moment
/// after it is told.
pub(crate) fn take_moved() -> bool {
    MOVED.swap(false, Ordering::Relaxed)
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_SystemUi_nativeLayout<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
) {
    MOVED.store(true, Ordering::Relaxed);
    crate::platform::wake();
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_SystemUi_nativeDevice<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    low_memory: bool,
    screen: i32,
) {
    crate::platform::budget::set_low_memory(low_memory, u32::try_from(screen).unwrap_or(0));
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_SystemUi_nativeResume<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
) -> JString<'local> {
    env.with_env(|env| env.new_string(crate::platform::resume::saved()))
        .resolve::<crate::jni_policy::Quiet>()
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_SystemUi_nativeRestore<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    place: JString<'local>,
) {
    env.with_env(|env| -> jni::errors::Result<()> {
        crate::platform::resume::restore(place.try_to_string(env)?);
        Ok(())
    })
    .resolve::<crate::jni_policy::Quiet>();
}

/// The pixel a vertical hinge starts at; -1 with none.
static FOLD: AtomicI32 = AtomicI32::new(-1);

/// Where a hinge or fold from top to bottom is, in pixels from the window's left (Fold.java).
pub(crate) fn fold_px() -> Option<i32> {
    Some(FOLD.load(Ordering::Relaxed)).filter(|at| *at > 0)
}

/// Where a fold across the window starts and ends, in pixels from its top; -1 with none.
static TABLE_TOP: AtomicI32 = AtomicI32::new(-1);
static TABLE_BOTTOM: AtomicI32 = AtomicI32::new(-1);

/// The fold of a phone held half open on a table, or a hinge across the window (Fold.java).
pub(crate) fn table_px() -> Option<(i32, i32)> {
    let top = TABLE_TOP.load(Ordering::Relaxed);
    let bottom = TABLE_BOTTOM.load(Ordering::Relaxed);
    (top > 0 && bottom >= top).then_some((top, bottom))
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_Fold_nativeFold<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    left: i32,
    top: i32,
    bottom: i32,
) {
    let moved = [(&FOLD, left), (&TABLE_TOP, top), (&TABLE_BOTTOM, bottom)]
        .map(|(at, new)| at.swap(new, Ordering::Relaxed) != new);
    if moved.contains(&true) {
        crate::platform::wake();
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
