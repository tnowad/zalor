//! The microphone of voice messages: Android's `AudioRecord` with the plain `MIC` source.
//!
//! Not cpal's `AAudio` stream: it cannot choose the input preset, which is then "voice
//! recognition", and some audio HALs refuse that one. The stream opens and runs, but every read
//! fails inside the HAL and the app gets silence. Mono 16-bit at 44.1 kHz is the one format
//! every Android device records.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use jni::objects::{JObject, JValue};
use jni::{Env, jni_sig, jni_str};
use zalor_audio::{Capture, RecordError, Recorder, Source};

use super::bridge;

const RATE: i32 = 44_100;
/// `MediaRecorder.AudioSource.MIC`.
const SOURCE_MIC: i32 = 1;
/// `AudioFormat.CHANNEL_IN_MONO`.
const CHANNEL_IN_MONO: i32 = 16;
/// `AudioFormat.ENCODING_PCM_16BIT`.
const PCM_16BIT: i32 = 2;
/// `AudioRecord.STATE_INITIALIZED`.
const INITIALIZED: i32 = 1;
/// `AudioRecord.RECORDSTATE_RECORDING`.
const RECORDING: i32 = 3;
/// Samples per read: 20 ms.
const FRAME: usize = 882;
const OPEN_TIMEOUT: Duration = Duration::from_secs(2);

/// Stops the reading thread and waits until it has released the microphone.
struct Guard {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub(super) fn open() -> Result<Recorder, RecordError> {
    let capture = Capture::new(RATE.unsigned_abs()).from_source(Source {
        kind: "android mic",
        format: "i16",
        channels: 1,
    });
    let stop = Arc::new(AtomicBool::new(false));
    let (opened, wait) = mpsc::channel();
    let (samples, running) = (capture.clone(), Arc::clone(&stop));
    let thread = std::thread::Builder::new()
        .name("zalor-voice-mic".into())
        .spawn(move || {
            let done = bridge::with_env(|env| record(env, &samples, &running, &opened));
            if let Err(e) = done {
                // Both: before the microphone opened the caller gets it, after it the bar does.
                // A send can succeed after the caller has already read "opened".
                samples.fail(e.clone());
                let _ = opened.send(Err(e));
            }
        })
        .map_err(|e| RecordError::Device(e.to_string()))?;
    match wait.recv_timeout(OPEN_TIMEOUT) {
        Ok(Ok(())) => Ok(Recorder::new(
            capture,
            Box::new(Guard {
                stop,
                thread: Some(thread),
            }),
        )),
        failed => {
            stop.store(true, Ordering::Relaxed);
            let why = match failed {
                Ok(Err(e)) => e,
                _ => "the microphone did not open".to_owned(),
            };
            log::warn!("cannot record a voice message: {why}");
            Err(RecordError::Device(why))
        }
    }
}

/// Opens the microphone, says so on `opened` and reads it until `running` says stop.
fn record(
    env: &mut Env<'_>,
    capture: &Capture,
    stop: &AtomicBool,
    opened: &mpsc::Sender<Result<(), String>>,
) -> jni::errors::Result<()> {
    let class = jni_str!("android/media/AudioRecord");
    let min = env
        .call_static_method(
            class,
            jni_str!("getMinBufferSize"),
            jni_sig!((jint, jint, jint) -> jint),
            &[
                JValue::Int(RATE),
                JValue::Int(CHANNEL_IN_MONO),
                JValue::Int(PCM_16BIT),
            ],
        )?
        .i()?;
    let bytes = min.max(i32::try_from(FRAME * 2 * 4).unwrap_or(i32::MAX));
    let record = env.new_object(
        class,
        jni_sig!((jint, jint, jint, jint, jint) -> void),
        &[
            JValue::Int(SOURCE_MIC),
            JValue::Int(RATE),
            JValue::Int(CHANNEL_IN_MONO),
            JValue::Int(PCM_16BIT),
            JValue::Int(bytes),
        ],
    )?;
    let read = read(env, &record, capture, stop, opened);
    if read.is_err() {
        env.exception_clear();
    }
    // `release` stops a recording that is still running.
    env.call_method(&record, jni_str!("release"), jni_sig!(() -> void), &[])?;
    read
}

fn read(
    env: &mut Env<'_>,
    record: &JObject<'_>,
    capture: &Capture,
    stop: &AtomicBool,
    opened: &mpsc::Sender<Result<(), String>>,
) -> jni::errors::Result<()> {
    let state = env
        .call_method(record, jni_str!("getState"), jni_sig!(() -> jint), &[])?
        .i()?;
    if state == INITIALIZED {
        env.call_method(
            record,
            jni_str!("startRecording"),
            jni_sig!(() -> void),
            &[],
        )?;
    }
    let recording = env
        .call_method(
            record,
            jni_str!("getRecordingState"),
            jni_sig!(() -> jint),
            &[],
        )?
        .i()?;
    if recording != RECORDING {
        let _ = opened.send(Err("the microphone did not start".to_owned()));
        return Ok(());
    }
    let array = env.new_short_array(FRAME)?;
    let length = i32::try_from(FRAME).unwrap_or(i32::MAX);
    let mut frame = [0_i16; FRAME];
    let _ = opened.send(Ok(()));
    while !stop.load(Ordering::Relaxed) {
        let count = env
            .call_method(
                record,
                jni_str!("read"),
                jni_sig!((jshort[], jint, jint) -> jint),
                &[JValue::Object(&array), JValue::Int(0), JValue::Int(length)],
            )?
            .i()?;
        let Ok(count) = usize::try_from(count) else {
            capture.fail(format!("AudioRecord.read returned {count}"));
            break;
        };
        let read = &mut frame[..count.min(FRAME)];
        array.get_region(env, 0, read)?;
        capture.push_i16(read, 1);
    }
    Ok(())
}
