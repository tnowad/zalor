//! A playing voice message for `VoiceControls.java`: what the UI publishes on the media hub goes
//! to the system, and the system's buttons come back through it.

use jni::objects::{JClass, JValue};
use jni::{EnvUnowned, jni_sig, jni_str};
use zalor_model::media_hub::{self, MediaControl, MediaKind, NowPlaying};
use zalor_ui::AndroidApp;

pub(crate) fn install(app: &AndroidApp) {
    let app = app.clone();
    media_hub::hub().set_listener(move || {
        // Calls have their own controls (CallService, CallPip); videos pause with the window.
        let now = media_hub::hub()
            .now()
            .filter(|n| n.kind == MediaKind::Voice);
        tell(&app, now.as_ref());
    });
}

fn tell(app: &AndroidApp, now: Option<&NowPlaying>) {
    let _ = crate::java::with_object(
        app,
        "voiceControls",
        "io/github/tnowad/zalor/VoiceControls",
        |env, controls| {
            // The title is the app's own words, never a name.
            let title = env.new_string(now.map_or("", |n| n.title.as_str()))?;
            let ms = |ms: u64| i64::try_from(ms).unwrap_or(0);
            env.call_method(
                controls,
                jni_str!("update"),
                jni_sig!("(Ljava/lang/String;JJJZ)V"),
                &[
                    JValue::Object(&title),
                    JValue::Long(now.map_or(0, |n| n.id.cast_signed())),
                    JValue::Long(now.map_or(0, |n| ms(n.length_ms))),
                    JValue::Long(now.map_or(0, |n| ms(n.position_ms))),
                    JValue::Bool(now.is_some_and(|n| n.playing)),
                ],
            )?;
            Ok(())
        },
    );
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_VoiceControls_nativeControl<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    control: i32,
    position: i64,
) {
    media_hub::hub().push_control(match control {
        0 => MediaControl::Play,
        1 => MediaControl::Pause,
        3 => MediaControl::SeekTo(u64::try_from(position).unwrap_or(0)),
        _ => MediaControl::Stop,
    });
}
