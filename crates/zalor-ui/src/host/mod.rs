//! SPIKE (docs/android/integration-design.md, S1 and S2): a second render surface. An Android
//! `SurfaceView` of our own, drawn by a thread of its own with its own `egui::Context` and
//! wgpu device, showing the real conversation pane of the same [`SharedModel`] as the main
//! window. Throwaway code: one thread and one device per surface.

#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::too_many_lines,
    clippy::format_push_string,
    reason = "spike code"
)]

pub(crate) mod meter;
mod render;

use std::collections::HashMap;
use std::sync::atomic::{AtomicI32, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread::JoinHandle;

use jni::EnvUnowned;
use jni::objects::{JClass, JObject, JString};
use winit::platform::android::activity::ndk::native_window::NativeWindow;

use crate::a11y_bridge::Ask;
use crate::ime_bridge::{FromJava, Snapshot};
use crate::{SharedModel, Waker};

pub(crate) enum Msg {
    Resize(u32, u32),
    /// Kind as in `SpikeHostView.java`, pointer id, pixels.
    Touch(i32, i32, f32, f32),
    Ime(FromJava),
    Reader(bool),
    Ask(i32, Ask, String),
    NextChat,
    Repaint(std::time::Duration),
    Quit,
}

struct Host {
    tx: Sender<Msg>,
    thread: JoinHandle<()>,
    frames: Arc<AtomicU64>,
}

static APP: OnceLock<(SharedModel, Waker)> = OnceLock::new();
static HOSTS: Mutex<Option<HashMap<i32, Host>>> = Mutex::new(None);
static NEXT: AtomicI32 = AtomicI32::new(1);
/// The display's refresh period in microseconds.
static PERIOD: AtomicU32 = AtomicU32::new(16_667);

fn hosts() -> std::sync::MutexGuard<'static, Option<HashMap<i32, Host>>> {
    HOSTS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What surfaces draw. Call once, before the UI starts.
pub fn set_host_model(model: SharedModel, waker: Waker) {
    let _ = APP.set((model, waker));
}

pub(crate) fn period_ms() -> f32 {
    PERIOD.load(Ordering::Relaxed) as f32 / 1000.0
}

fn send(handle: i32, msg: Msg) {
    if let Some(host) = hosts().as_ref().and_then(|h| h.get(&handle)) {
        let _ = host.tx.send(msg);
    }
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_SpikeHostView_nativeCreate<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    view: JObject<'local>,
    surface: JObject<'local>,
    width: i32,
    height: i32,
    density: f32,
    refresh: f32,
) -> i32 {
    env.with_env(|env| -> jni::errors::Result<i32> {
        let Some((model, waker)) = APP.get() else {
            log::error!("spike: no model yet");
            return Ok(0);
        };
        // SAFETY: the pointer is this thread's JNIEnv and `surface` an android.view.Surface.
        let window =
            unsafe { NativeWindow::from_surface(env.get_raw().cast(), surface.as_raw().cast()) };
        let Some(window) = window else {
            log::error!("spike: no native window");
            return Ok(0);
        };
        if refresh > 1.0 {
            PERIOD.store((1_000_000.0 / refresh) as u32, Ordering::Relaxed);
        }
        let view = env.new_global_ref(&view)?;
        let vm = env.get_java_vm()?;
        let (tx, rx) = channel();
        let frames = Arc::new(AtomicU64::new(0));
        let setup = render::Setup {
            model: model.clone(),
            waker: waker.clone(),
            window,
            size: [width.max(1).unsigned_abs(), height.max(1).unsigned_abs()],
            density,
            vm,
            view,
            tx: tx.clone(),
            rx,
            frames: frames.clone(),
        };
        let thread = std::thread::Builder::new()
            .name("zalor-surface".into())
            .spawn(move || render::run(setup));
        let Ok(thread) = thread else {
            log::error!("spike: no render thread");
            return Ok(0);
        };
        let handle = NEXT.fetch_add(1, Ordering::Relaxed);
        hosts()
            .get_or_insert_with(HashMap::new)
            .insert(handle, Host { tx, thread, frames });
        log::info!("spike: surface {handle} created {width}x{height} at {density}");
        Ok(handle)
    })
    .resolve::<crate::jni_policy::Quiet>()
}

/// Blocks until the thread has let the surface go.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_SpikeHostView_nativeDestroy<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: i32,
) {
    let host = hosts().as_mut().and_then(|h| h.remove(&handle));
    if let Some(host) = host {
        let _ = host.tx.send(Msg::Quit);
        if host.thread.join().is_err() {
            log::error!("spike: the render thread of surface {handle} panicked");
        }
        log::info!("spike: surface {handle} destroyed");
    }
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_SpikeHostView_nativeResize<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: i32,
    width: i32,
    height: i32,
) {
    send(
        handle,
        Msg::Resize(width.max(1).unsigned_abs(), height.max(1).unsigned_abs()),
    );
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_SpikeHostView_nativeTouch<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: i32,
    kind: i32,
    id: i32,
    x: f32,
    y: f32,
) {
    send(handle, Msg::Touch(kind, id, x, y));
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_SpikeHostView_nativeImeState<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: i32,
    epoch: i32,
    text: JString<'local>,
    start: i32,
    end: i32,
) {
    env.with_env(|env| -> jni::errors::Result<()> {
        let text = text.try_to_string(env)?;
        send(
            handle,
            Msg::Ime(FromJava::State {
                epoch: epoch.cast_unsigned(),
                state: Snapshot::from_utf16(text, start, end),
            }),
        );
        Ok(())
    })
    .resolve::<crate::jni_policy::Quiet>();
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_SpikeHostView_nativeImeKey<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: i32,
    epoch: i32,
    key: i32,
) {
    let key = match key {
        0 => egui::Key::Enter,
        1 => egui::Key::Backspace,
        _ => egui::Key::Delete,
    };
    send(
        handle,
        Msg::Ime(FromJava::Key {
            epoch: epoch.cast_unsigned(),
            key,
        }),
    );
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_SpikeHostView_nativeReader<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: i32,
    on: bool,
) {
    send(handle, Msg::Reader(on));
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_SpikeHostView_nativeAsk<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: i32,
    id: i32,
    ask: i32,
    text: JString<'local>,
) {
    env.with_env(|env| -> jni::errors::Result<()> {
        if let Some(ask) = Ask::from_code(ask) {
            send(handle, Msg::Ask(id, ask, text.try_to_string(env)?));
        }
        Ok(())
    })
    .resolve::<crate::jni_policy::Quiet>();
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_SpikeHostView_nativeNextChat<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: i32,
) {
    send(handle, Msg::NextChat);
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_SpikeHostView_nativeFrames<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: i32,
) -> i64 {
    hosts()
        .as_ref()
        .and_then(|h| h.get(&handle))
        .map_or(0, |h| h.frames.load(Ordering::Relaxed).cast_signed())
}

/// The frame figures of both surfaces; `reset` starts them over.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_SpikeHostView_nativeStats<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    reset: bool,
) -> JString<'local> {
    if reset {
        meter::MAIN.reset();
        meter::HOST.reset();
    }
    let text = format!(
        "refresh {:.1} ms\nmain: {}\nhost: {}",
        period_ms(),
        meter::MAIN.line(period_ms()),
        meter::HOST.line(period_ms()),
    );
    env.with_env(|env| env.new_string(&text))
        .resolve::<crate::jni_policy::Quiet>()
}
