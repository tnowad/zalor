//! The phone's part of "Check this device": `DeviceCheck.java`, the key store and the camera.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use jni::objects::{JLongArray, JObject, JString, JValue};
use jni::{Env, jni_sig, jni_str};
use zalor_ui::{AndroidApp, Answers, DeviceProbe, Part};

static PICTURES: AtomicU32 = AtomicU32::new(0);

struct Probe {
    app: AndroidApp,
    camera: Mutex<Option<Box<dyn Send>>>,
}

pub(crate) fn install(app: &AndroidApp) {
    zalor_ui::set_device_probe(Arc::new(Probe {
        app: app.clone(),
        camera: Mutex::new(None),
    }));
}

impl Probe {
    fn java<T>(
        &self,
        call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> jni::errors::Result<T>,
    ) -> Option<T> {
        crate::java::with_object(
            &self.app,
            "deviceCheck",
            "io/github/tnowad/zalor/DeviceCheck",
            call,
        )
    }
}

impl DeviceProbe for Probe {
    fn system(&self) -> String {
        self.java(|env, check| {
            let words = env
                .call_method(
                    check,
                    jni_str!("system"),
                    jni_sig!(() -> java.lang.String),
                    &[],
                )?
                .l()?;
            env.cast_local::<JString>(words)?.try_to_string(env)
        })
        .unwrap_or_else(|| "Android".into())
    }

    fn has(&self, part: Part) -> bool {
        let part = match part {
            Part::Camera => 0,
            Part::Fingerprint => 1,
            Part::Headset => 2,
        };
        self.java(|env, check| {
            env.call_method(
                check,
                jni_str!("has"),
                jni_sig!((jint) -> jboolean),
                &[JValue::Int(part)],
            )?
            .z()
        })
        .unwrap_or(false)
    }

    fn post_notification(&self, title: &str, text: &str, button: &str, reply: &str) -> bool {
        self.java(|env, check| {
            let title = env.new_string(title)?;
            let text = env.new_string(text)?;
            let button = env.new_string(button)?;
            let reply = env.new_string(reply)?;
            env.call_method(
                check,
                jni_str!("post"),
                jni_sig!(
                    (java.lang.String, java.lang.String, java.lang.String, java.lang.String)
                        -> jboolean
                ),
                &[
                    JValue::Object(&title),
                    JValue::Object(&text),
                    JValue::Object(&button),
                    JValue::Object(&reply),
                ],
            )?
            .z()
        })
        .unwrap_or(false)
    }

    fn set_alarm(&self, title: &str, text: &str) -> bool {
        self.java(|env, check| {
            let title = env.new_string(title)?;
            let text = env.new_string(text)?;
            env.call_method(
                check,
                jni_str!("alarm"),
                jni_sig!((java.lang.String, java.lang.String) -> jboolean),
                &[JValue::Object(&title), JValue::Object(&text)],
            )?
            .z()
        })
        .unwrap_or(false)
    }

    fn answers(&self) -> Answers {
        self.java(|env, check| {
            let answers = env
                .call_method(check, jni_str!("answers"), jni_sig!(() -> [jlong]), &[])?
                .l()?;
            let answers = env.cast_local::<JLongArray>(answers)?;
            let mut all = [0_i64; 4];
            answers.get_region(env, 0, &mut all)?;
            Ok(Answers {
                button: all[0] == 1,
                reply: all[1] == 1,
                alarm_late_s: u64::try_from(all[2]).ok(),
                finger: u8::try_from(all[3]).ok().map(|passed| passed == 1),
            })
        })
        .unwrap_or_default()
    }

    fn ask_finger(&self, title: &str, cancel: &str) {
        let _ = self.java(|env, check| {
            let title = env.new_string(title)?;
            let cancel = env.new_string(cancel)?;
            env.call_method(
                check,
                jni_str!("askFinger"),
                jni_sig!((java.lang.String, java.lang.String) -> void),
                &[JValue::Object(&title), JValue::Object(&cancel)],
            )?;
            Ok(())
        });
    }

    fn check_keys(&self) -> Option<bool> {
        crate::vault::round_trip()
    }

    fn start_camera(&self) {
        // A call's camera is not to be taken from it.
        if crate::notify::in_call() {
            return;
        }
        PICTURES.store(0, Ordering::Relaxed);
        let camera = crate::media::watch_camera(|| {
            PICTURES.fetch_add(1, Ordering::Relaxed);
        });
        *self.camera.lock().unwrap_or_else(PoisonError::into_inner) = Some(camera);
    }

    fn camera_pictures(&self) -> u32 {
        PICTURES.load(Ordering::Relaxed)
    }

    fn stop_camera(&self) {
        let camera = self
            .camera
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        // Dropped outside the lock: closing waits for the camera's thread.
        drop(camera);
    }

    fn reset(&self) {
        let _ = self.java(|env, check| {
            env.call_method(check, jni_str!("reset"), jni_sig!(() -> void), &[])?;
            Ok(())
        });
    }

    fn share_text(&self, text: &str) {
        let _ = self.java(|env, check| {
            let text = env.new_string(text)?;
            env.call_method(
                check,
                jni_str!("share"),
                jni_sig!((java.lang.String) -> void),
                &[JValue::Object(&text)],
            )?;
            Ok(())
        });
    }
}
