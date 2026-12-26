//! Chats in windows of their own on a large screen (`ChatWindowActivity.java`): the main
//! window's activity says whether the screen is large, and starts them. What is asked with or
//! without that window goes to `ChatViews.java`, which holds the application's context only:
//! `runtime.rs` alone keeps the activity, and only while it shows. A process started without a
//! window gets its `ChatViews` from `HeadlessHost`: Android may bring a chat window back by itself.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use jni::objects::{JClass, JObject, JValue};
use jni::refs::Global;
use jni::{Env, EnvUnowned, JavaVM, jni_sig, jni_str};
use zalor_ui::AndroidApp;
use zalor_ui::host::ChatWindows;

use crate::host::Host;

/// A `ChatViews`.
type Views = Arc<(JavaVM, Global<JObject<'static>>)>;

static VIEWS: Mutex<Option<Views>> = Mutex::new(None);

/// A chat window was opened or restored in this process.
static OPENED: AtomicBool = AtomicBool::new(false);

pub(crate) fn opened() -> bool {
    OPENED.load(Ordering::SeqCst)
}

/// Call once a window's activity is attached to the runtime.
pub(crate) fn install(app: &AndroidApp) {
    if on_activity(app, keep_views).is_some() {
        zalor_ui::host::set_chat_windows(Box::new(Windows));
    }
}

/// For a start with no activity: what is asked of the chat views with none.
pub(crate) fn install_without_activity(host: &Host) {
    if host.with_context(keep_views).is_err() {
        log::warn!("no chat windows");
    }
}

/// Keeps the `ChatViews` of `holder`, the activity or a `HeadlessHost`.
fn keep_views(env: &mut Env<'_>, holder: &JObject<'_>) -> jni::errors::Result<()> {
    let views = env
        .call_method(
            holder,
            jni_str!("chatViews"),
            jni_sig!(() -> io.github.tnowad.zalor.ChatViews),
            &[],
        )?
        .l()?;
    let views = (env.get_java_vm()?, env.new_global_ref(views)?);
    *VIEWS.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(views));
    Ok(())
}

struct Windows;

/// Runs `call` on `object`; a Java exception is cleared.
fn run<T>(vm: &JavaVM, call: impl FnOnce(&mut Env<'_>) -> jni::errors::Result<T>) -> Option<T> {
    vm.attach_current_thread(|env| {
        let answer = call(env);
        if answer.is_err() {
            env.exception_clear();
        }
        answer
    })
    .map_err(|e| log::warn!("chat windows: {e}"))
    .ok()
}

#[expect(unsafe_code, reason = "android-activity hands out raw JNI pointers")]
fn on_activity<T>(
    app: &AndroidApp,
    call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> jni::errors::Result<T>,
) -> Option<T> {
    // SAFETY: the VM pointer is the process's Java VM.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    run(&vm, |env| {
        // SAFETY: the activity is a global reference that outlives `android_main`; a `JObject`
        // does not delete it.
        let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr().cast()) };
        call(env, &activity)
    })
}

/// On the main window's activity, where one shows.
fn with_shown<T>(
    call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> jni::errors::Result<T>,
) -> Option<T> {
    on_activity(&crate::runtime::current_app()?, call)
}

/// On the `ChatViews`, with a main window or none.
fn with_views<T>(
    call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> jni::errors::Result<T>,
) -> Option<T> {
    // Not held across the call, which goes into the system.
    let held = VIEWS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()?;
    let (vm, views) = &*held;
    run(vm, |env| call(env, views.as_obj()))
}

impl ChatWindows for Windows {
    fn offered(&self) -> bool {
        with_shown(|env, activity| {
            env.call_method(
                activity,
                jni_str!("largeScreen"),
                jni_sig!(() -> jboolean),
                &[],
            )?
            .z()
        })
        .unwrap_or(false)
    }

    fn open(&self, account: &str, conv: &str) -> bool {
        let opened = with_shown(|env, activity| {
            let account = env.new_string(account)?;
            let conv = env.new_string(conv)?;
            env.call_method(
                activity,
                jni_str!("openChatWindow"),
                jni_sig!("(Ljava/lang/String;Ljava/lang/String;)Z"),
                &[JValue::Object(&account), JValue::Object(&conv)],
            )?
            .z()
        })
        .unwrap_or(false);
        OPENED.fetch_or(opened, Ordering::SeqCst);
        opened
    }
}

/// Whether any chat has a window now.
pub(crate) fn any_open() -> bool {
    with_views(|env, views| {
        env.call_method(
            views,
            jni_str!("hasChatWindows"),
            jni_sig!(() -> jboolean),
            &[],
        )?
        .z()
    })
    .unwrap_or(false)
}

/// Whether a bubble is open or there are chat heads.
pub(crate) fn other_views() -> bool {
    with_views(|env, views| {
        env.call_method(
            views,
            jni_str!("hasOtherChatViews"),
            jni_sig!(() -> jboolean),
            &[],
        )?
        .z()
    })
    .unwrap_or(false)
}

/// Closes every chat window, as the process is about to end: Android would otherwise bring one
/// back, and the app with it. Safe on any thread.
pub(crate) fn close_all() {
    with_views(|env, views| {
        env.call_method(views, jni_str!("closeChatWindows"), jni_sig!("()V"), &[])?;
        Ok(())
    });
}

/// Another account, or none: a window left from before is not followed into it.
pub(crate) fn account_changed() {
    with_views(|env, views| {
        env.call_method(views, jni_str!("forgetChatWindows"), jni_sig!("()V"), &[])?;
        Ok(())
    });
}

/// A window was created, which also Android does by itself when it restores one.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ChatWindowActivity_nativeOpened<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
) {
    OPENED.store(true, Ordering::SeqCst);
}

/// A bubble closed, or the last chat head went.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_BubbleActivity_nativeViewClosed<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
) {
    if let Err(e) = zalo_redact::catching(crate::runtime::view_closed) {
        log::error!("chat views: {e:?}");
    }
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ChatWindowActivity_nativeLastClosed<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
) {
    if let Err(e) = zalo_redact::catching(crate::runtime::windows_closed) {
        log::error!("chat windows: {e:?}");
    }
}
