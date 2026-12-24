//! The call's audio: `CallAudio` (Java) records and plays, and passes the samples through the
//! native methods here to the backend's 16 kHz mono queues.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use jni::EnvUnowned;
use jni::objects::{JClass, JShortArray, JString};
use zalo_call_media::{FRAME_SAMPLES, PcmQueue};
use zalor_backend::platform_media::ErrorSink;

use super::bridge;

#[derive(Clone)]
struct Session {
    id: i64,
    mic: PcmQueue,
    speaker: PcmQueue,
    errors: Arc<ErrorSink>,
}

static SESSION: Mutex<Option<Session>> = Mutex::new(None);

fn current() -> std::sync::MutexGuard<'static, Option<Session>> {
    SESSION
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The session `id` when it is still the running one.
fn session(id: i64) -> Option<Session> {
    current().as_ref().filter(|s| s.id == id).cloned()
}

/// Closes the audio when the backend drops it: a hang-up, an error, or a panic of the call.
struct Guard(i64);

impl Drop for Guard {
    fn drop(&mut self) {
        {
            let mut running = current();
            if running.as_ref().is_some_and(|s| s.id == self.0) {
                *running = None;
            }
        }
        // Not under the lock: Java waits for its threads, which may be in a native method.
        if let Err(e) = bridge::call_with_session("stopCall", self.0) {
            log::error!("cannot close the call's audio: {e}");
        }
    }
}

pub(super) fn open(
    mic: PcmQueue,
    speaker: PcmQueue,
    errors: ErrorSink,
    ask: bool,
) -> Box<dyn Send> {
    static NEXT: AtomicI64 = AtomicI64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let session = Session {
        id,
        mic,
        speaker,
        errors: Arc::new(errors),
    };
    *current() = Some(session.clone());
    if let Err(e) = bridge::call_with_session_set("startCall", id, ask) {
        (session.errors)(format!("cannot open the audio devices: {e}"));
    }
    Box::new(Guard(id))
}

pub(super) fn speaker_on() -> bool {
    bridge::call_bool("speakerOn").unwrap_or(false)
}

pub(super) fn set_speaker(on: bool) {
    if let Err(e) = bridge::call_set("setSpeaker", on) {
        log::error!("cannot switch the loudspeaker: {e}");
    }
}

/// 20 ms from the microphone.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_CallAudio_nativeCaptured<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    id: i64,
    samples: JShortArray<'local>,
    count: i32,
) {
    env.with_env(|env| {
        let mut frame = [0i16; FRAME_SAMPLES];
        let count = usize::try_from(count).unwrap_or(0).min(FRAME_SAMPLES);
        samples.get_region(env, 0, &mut frame[..count])?;
        if let Some(s) = session(id) {
            s.mic.push(&frame[..count]);
        }
        Ok::<_, jni::errors::Error>(())
    })
    .resolve::<zalor_ui::jni_policy::Quiet>();
}

/// Fills the next 20 ms to play; silence where the call has nothing yet.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_CallAudio_nativePlayback<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    id: i64,
    out: JShortArray<'local>,
) {
    env.with_env(|env| {
        let mut frame = [0i16; FRAME_SAMPLES];
        if let Some(s) = session(id) {
            s.speaker.pop_into(&mut frame);
        }
        let count = out.len(env)?.min(FRAME_SAMPLES);
        out.set_region(env, 0, &frame[..count])
    })
    .resolve::<zalor_ui::jni_policy::Quiet>();
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_CallAudio_nativeError<'local>(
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
