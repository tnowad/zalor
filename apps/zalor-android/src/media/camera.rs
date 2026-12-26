//! The call's camera: `CameraFeed` (Java, Camera2) passes each picture's planes to the native
//! method here, which turns them upright for the backend.

use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use jni::EnvUnowned;
use jni::objects::{JByteBuffer, JClass, JString};
use zalo_call_media::video::I420Frame;
use zalo_call_media::video::yuv420::{Planes, from_yuv420, upright_rotation};
use zalor_backend::platform_media::ErrorSink;

use super::bridge;

type Frames = Arc<Mutex<Box<dyn FnMut(I420Frame) + Send>>>;

#[derive(Clone)]
struct Session {
    id: i64,
    frames: Frames,
    errors: Arc<ErrorSink>,
}

static SESSION: Mutex<Option<Session>> = Mutex::new(None);

fn current() -> std::sync::MutexGuard<'static, Option<Session>> {
    SESSION.lock().unwrap_or_else(PoisonError::into_inner)
}

fn session(id: i64) -> Option<Session> {
    current().as_ref().filter(|s| s.id == id).cloned()
}

/// Closes the camera when the backend drops it.
struct Guard(i64);

impl Drop for Guard {
    fn drop(&mut self) {
        {
            let mut running = current();
            if running.as_ref().is_some_and(|s| s.id == self.0) {
                *running = None;
            }
        }
        // Not under the lock: Java waits for the camera thread, which may be in `nativeFrame`.
        if let Err(e) = bridge::call_with_session("stopCamera", self.0) {
            log::error!("cannot close the camera: {e}");
        }
    }
}

/// The next camera is for reading a code: the back one.
static SCANNING: AtomicBool = AtomicBool::new(false);

pub(super) fn prefer_back(back: bool) {
    SCANNING.store(back, Ordering::Relaxed);
}

pub(super) fn has_torch() -> bool {
    bridge::call_bool("hasTorch").unwrap_or(false)
}

pub(super) fn set_torch(on: bool) {
    if let Err(e) = bridge::call_set("setTorch", on) {
        log::error!("cannot switch the torch: {e}");
    }
}

const FRONT: i32 = 1;
const BACK: i32 = 2;
const BACK_NAME: &str = "Back camera";

/// The cameras, as Settings > Calls lists them.
pub(super) fn names() -> Vec<String> {
    let facings = bridge::call_int("cameraFacings").unwrap_or(0);
    [(FRONT, "Front camera"), (BACK, BACK_NAME)]
        .into_iter()
        .filter(|(bit, _)| facings & bit != 0)
        .map(|(_, name)| name.to_owned())
        .collect()
}

pub(super) fn open(frames: Box<dyn FnMut(I420Frame) + Send>, errors: ErrorSink) -> Box<dyn Send> {
    static NEXT: AtomicI64 = AtomicI64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let session = Session {
        id,
        frames: Arc::new(Mutex::new(frames)),
        errors: Arc::new(errors),
    };
    *current() = Some(session.clone());
    let front = !SCANNING.swap(false, Ordering::Relaxed)
        && zalor_audio::devices::current().camera.as_deref() != Some(BACK_NAME);
    if let Err(e) = bridge::call_with_session_set("startCamera", id, front) {
        (session.errors)(format!("cannot open the camera: {e}"));
    }
    Box::new(Guard(id))
}

pub(super) fn flip() {
    if let Err(e) = bridge::call_void("flipCamera") {
        log::error!("cannot switch the camera: {e}");
    }
}

/// One `YUV_420_888` picture. The buffers are valid for the length of the call.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_CameraFeed_nativeFrame<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    id: i64,
    y: JByteBuffer<'local>,
    y_stride: i32,
    u: JByteBuffer<'local>,
    v: JByteBuffer<'local>,
    uv_stride: i32,
    uv_step: i32,
    width: i32,
    height: i32,
    sensor: i32,
    display: i32,
    front: bool,
) {
    env.with_env(|env| {
        let Some(session) = session(id) else {
            return Ok(());
        };
        let bytes = |buffer: &JByteBuffer<'_>| {
            let data = env.get_direct_buffer_address(buffer)?;
            let len = env.get_direct_buffer_capacity(buffer)?;
            // SAFETY: a direct buffer's address and capacity; the image that owns it is not
            // closed until this method returns.
            Ok::<_, jni::errors::Error>(unsafe { std::slice::from_raw_parts(data, len) })
        };
        let size = |n: i32| usize::try_from(n).unwrap_or(0);
        let planes = Planes {
            y: bytes(&y)?,
            y_stride: size(y_stride),
            u: bytes(&u)?,
            v: bytes(&v)?,
            uv_stride: size(uv_stride),
            uv_step: size(uv_step),
        };
        let rotation = upright_rotation(sensor.cast_unsigned(), display.cast_unsigned(), front);
        if let Some(frame) = from_yuv420(
            &planes,
            width.cast_unsigned(),
            height.cast_unsigned(),
            rotation,
        ) {
            (session
                .frames
                .lock()
                .unwrap_or_else(PoisonError::into_inner))(frame);
        }
        Ok::<_, jni::errors::Error>(())
    })
    .resolve::<zalor_ui::jni_policy::Quiet>();
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_CameraFeed_nativeError<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    id: i64,
    message: JString<'local>,
) {
    env.with_env(|env| {
        let message = message.try_to_string(env)?;
        if let Some(s) = session(id) {
            (s.errors)(message);
        }
        Ok::<_, jni::errors::Error>(())
    })
    .resolve::<zalor_ui::jni_policy::Quiet>();
}
