//! A playing voice message for `VoiceControls.java`: what the UI publishes on the media hub goes
//! to the system, and the system's buttons come back through it. Behind another app no frame is
//! drawn: the buttons then work on the audio itself, and a thread says how far it is.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

use jni::objects::{JClass, JValue};
use jni::{EnvUnowned, jni_sig, jni_str};
use zalor_model::media_hub::{self, MediaControl, MediaKind, NowPlaying};
use zalor_ui::{AndroidApp, Offered};

static APP: OnceLock<AndroidApp> = OnceLock::new();
/// What plays without frames.
static ALONE: Mutex<Option<Offered>> = Mutex::new(None);
/// Which thread is the one that watches it.
static WATCH: AtomicU64 = AtomicU64::new(0);

/// How often the notification is told how far the message is.
const LOOK: Duration = Duration::from_millis(500);

fn alone() -> Option<Offered> {
    ALONE.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

pub(crate) fn install(app: &AndroidApp) {
    let _ = APP.set(app.clone());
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
    let control = match control {
        0 => MediaControl::Play,
        1 => MediaControl::Pause,
        3 => MediaControl::SeekTo(u64::try_from(position).unwrap_or(0)),
        _ => MediaControl::Stop,
    };
    let Some(on) = alone() else {
        media_hub::hub().push_control(control);
        return;
    };
    match control {
        // Nothing starts to sound behind the lock or into a call.
        MediaControl::Play if !on.locked && !crate::notify::in_call() => {
            on.audio.play();
        }
        MediaControl::Pause => on.audio.pause(),
        MediaControl::SeekTo(ms) if !on.locked => on.audio.seek_ms(ms),
        MediaControl::Stop => on.audio.stop(),
        _ => {}
    }
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_VoiceControls_nativeBackground<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    on: bool,
) -> bool {
    let mine = WATCH.fetch_add(1, Ordering::SeqCst) + 1;
    let mut slot = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(before) = slot.take() {
        before.audio.keep(false);
    }
    if !on || crate::notify::in_call() {
        return false;
    }
    let Some(offered) = zalor_ui::offered().filter(|o| o.audio.is_playing()) else {
        return false;
    };
    offered.audio.keep(true);
    zalor_ui::left_alone();
    *slot = Some(offered);
    std::thread::Builder::new()
        .name("zalor-voice-alone".into())
        .spawn(move || watch(mine))
        .is_ok()
}

/// Tells the notification how far the message is, until it ends or the frames are back.
fn watch(mine: u64) {
    while WATCH.load(Ordering::SeqCst) == mine {
        std::thread::sleep(LOOK);
        let (Some(on), Some(app)) = (alone(), APP.get()) else {
            return;
        };
        if WATCH.load(Ordering::SeqCst) != mine {
            return;
        }
        let playing = on.audio.is_playing();
        let position_ms = on.audio.position_ms();
        // A call has the sound; a message at its end is back at its start.
        if crate::notify::in_call() || (!playing && position_ms == 0) {
            on.audio.pause();
            tell(app, None);
            return;
        }
        tell(
            app,
            Some(&NowPlaying {
                kind: MediaKind::Voice,
                id: on.id,
                title: zalor_ui::voice_title(),
                artist: String::new(),
                length_ms: on.audio.duration_ms(),
                position_ms,
                playing,
                can_seek: true,
            }),
        );
    }
}
