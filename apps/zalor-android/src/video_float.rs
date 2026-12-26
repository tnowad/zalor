//! `VideoFloat.java` for the video player (`zalor_ui::VideoHost`): what may float, and the
//! phone's buttons, audio focus and leaving on the way back.

use std::sync::atomic::{AtomicBool, Ordering};

use jni::objects::{JClass, JObject, JValue};
use jni::{Env, EnvUnowned, jni_sig, jni_str};
use zalor_ui::{VideoButton, VideoHost, VideoShown};

/// The setting as last read or set: the settings page asks at every frame.
static KEEPS: AtomicBool = AtomicBool::new(true);

fn java<T>(call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> jni::errors::Result<T>) -> Option<T> {
    crate::java::with_shown("videoFloat", "io/github/tnowad/zalor/VideoFloat", call)
}

struct Phone;

impl VideoHost for Phone {
    fn show(&self, video: &VideoShown) {
        let float = video.float;
        let size = |v: u32| JValue::Int(i32::try_from(v).unwrap_or(0));
        let [left, top, right, bottom] = float.map_or([0; 4], |f| f.source);
        java(|env, object| {
            env.call_method(
                object,
                jni_str!("show"),
                jni_sig!("(ZZZIIIIII)V"),
                &[
                    JValue::Bool(video.sounding),
                    JValue::Bool(float.is_some()),
                    JValue::Bool(float.is_some_and(|f| f.playing)),
                    size(float.map_or(0, |f| f.width)),
                    size(float.map_or(0, |f| f.height)),
                    JValue::Int(left),
                    JValue::Int(top),
                    JValue::Int(right),
                    JValue::Int(bottom),
                ],
            )?;
            Ok(())
        });
    }

    fn enter(&self) {
        java(|env, object| {
            env.call_method(object, jni_str!("enter"), jni_sig!("()V"), &[])?;
            Ok(())
        });
    }

    fn keeps(&self) -> bool {
        let read = java(|env, object| {
            env.call_method(object, jni_str!("keeps"), jni_sig!("()Z"), &[])?
                .z()
        });
        if let Some(on) = read {
            KEEPS.store(on, Ordering::Relaxed);
        }
        KEEPS.load(Ordering::Relaxed)
    }

    fn set_keeps(&self, on: bool) {
        KEEPS.store(on, Ordering::Relaxed);
        java(|env, object| {
            env.call_method(
                object,
                jni_str!("setKeeps"),
                jni_sig!("(Z)V"),
                &[JValue::Bool(on)],
            )?;
            Ok(())
        });
    }
}

/// Once in a process.
pub(crate) fn install() {
    zalor_ui::install_video_host(Box::new(Phone));
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_VideoFloat_nativeButton<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    button: i32,
) {
    if let Some(button) = VideoButton::from_code(button) {
        zalor_ui::video_button(button);
    }
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_VideoFloat_nativeHidden<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
) {
    zalor_ui::video_hidden();
}
