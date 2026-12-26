//! A playing voice message for `VoiceControls.java`: what the UI publishes on the media hub goes
//! to the system, and the system's buttons come back through it. Behind another app no frame is
//! drawn: the buttons then work on the audio itself, and a thread says how far it is.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

use jni::objects::{JClass, JObject, JValue};
use jni::refs::Global;
use jni::{Env, EnvUnowned, JavaVM, jni_sig, jni_str};
use zalor_model::media_hub::{self, MediaControl, MediaKind, NowPlaying};
use zalor_ui::{Offered, SharedModel};

/// `VoiceControls.java`, kept from its own call: what plays alone is told to the instance that
/// has the notification, which may be of an activity that is gone.
static ALONE_CLASS: OnceLock<(JavaVM, Global<JClass<'static>>)> = OnceLock::new();
static MODEL: OnceLock<SharedModel> = OnceLock::new();
/// What plays without frames.
static ALONE: Mutex<Option<Offered>> = Mutex::new(None);
/// Which thread is the one that watches it.
static WATCH: AtomicU64 = AtomicU64::new(0);

/// How often the notification is told how far the message is.
const LOOK: Duration = Duration::from_millis(500);

/// The model is what says whether a message is still there while no frame is drawn.
pub(crate) fn watch_model(model: SharedModel) {
    let _ = MODEL.set(model);
}

fn may_sound(on: &Offered) -> bool {
    let now = std::time::UNIX_EPOCH
        .elapsed()
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
    !crate::notify::in_call()
        && MODEL
            .get()
            .is_some_and(|model| on.may_sound(model.lock().state(), now))
}

fn alone() -> Option<Offered> {
    ALONE.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

pub(crate) fn install() {
    media_hub::hub().set_listener(move || {
        // Calls have their own controls (CallService, CallPip); videos pause with the window.
        let now = media_hub::hub()
            .now()
            .filter(|n| n.kind == MediaKind::Voice);
        tell(now.as_ref());
    });
}

/// Tells the showing activity's controls.
fn tell(now: Option<&NowPlaying>) {
    let _ = crate::java::with_shown(
        "voiceControls",
        "io/github/tnowad/zalor/VoiceControls",
        |env, controls| update(env, controls, now),
    );
}

/// Tells the controls whose notification is up, with or without an activity.
fn tell_alone(now: Option<&NowPlaying>) {
    let Some((vm, class)) = ALONE_CLASS.get() else {
        return;
    };
    let _ = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
        let done = env
            .call_static_method(
                class,
                jni_str!("background"),
                jni_sig!(() -> io.github.tnowad.zalor.VoiceControls),
                &[],
            )
            .and_then(jni::JValueOwned::l)
            .and_then(|controls| {
                if controls.is_null() {
                    Ok(())
                } else {
                    update(env, &controls, now)
                }
            });
        if done.is_err() {
            env.exception_clear();
        }
        done
    });
}

fn update(
    env: &mut Env<'_>,
    controls: &JObject<'_>,
    now: Option<&NowPlaying>,
) -> jni::errors::Result<()> {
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
        MediaControl::Pause => on.audio.pause(),
        MediaControl::Stop => on.audio.stop(),
        // Looked at again: the message may be gone since.
        _ if !may_sound(&on) => on.audio.stop(),
        MediaControl::Play => on.audio.play(),
        MediaControl::SeekTo(ms) => on.audio.seek_ms(ms),
        _ => {}
    }
    watch_again();
}

/// Starts looking anew: the notification is told what became of the press.
fn watch_again() {
    let mine = WATCH.fetch_add(1, Ordering::SeqCst) + 1;
    let spawned = std::thread::Builder::new()
        .name("zalor-voice-alone".into())
        .spawn(move || watch(mine));
    if spawned.is_err() {
        log::warn!("cannot follow the voice message");
    }
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_VoiceControls_nativeBackground<'local>(
    mut env: EnvUnowned<'local>,
    class: JClass<'local>,
    on: bool,
) -> bool {
    env.with_env(|env| -> jni::errors::Result<()> {
        if ALONE_CLASS.get().is_none() {
            let _ = ALONE_CLASS.set((env.get_java_vm()?, env.new_global_ref(&class)?));
        }
        Ok(())
    })
    .resolve::<zalor_ui::jni_policy::Quiet>();
    WATCH.fetch_add(1, Ordering::SeqCst);
    let offered = zalor_ui::offered().filter(|o| on && o.audio.is_playing() && may_sound(o));
    let goes_on = offered.is_some();
    *ALONE.lock().unwrap_or_else(PoisonError::into_inner) = offered;
    if goes_on {
        zalor_ui::left_alone();
        watch_again();
    }
    goes_on
}

/// How long it goes on looking at a paused message.
const PAUSED: Duration = Duration::from_secs(2);

/// Tells the notification how far the message is, until it ends, has been paused for a moment
/// or the frames are back.
fn watch(mine: u64) {
    let mut heard = std::time::Instant::now();
    while WATCH.load(Ordering::SeqCst) == mine {
        std::thread::sleep(LOOK);
        let Some(on) = alone() else {
            return;
        };
        if WATCH.load(Ordering::SeqCst) != mine {
            return;
        }
        let playing = on.audio.is_playing();
        let position_ms = on.audio.position_ms();
        // A message at its end is back at its start. A call, a recall, signing out: it ends.
        if !may_sound(&on) || (!playing && position_ms == 0) {
            on.audio.stop();
            tell_alone(None);
            return;
        }
        on.audio.revive();
        if playing {
            heard = std::time::Instant::now();
        }
        tell_alone(Some(&NowPlaying {
            kind: MediaKind::Voice,
            id: on.id,
            title: zalor_ui::voice_title(),
            artist: String::new(),
            length_ms: on.audio.duration_ms(),
            position_ms,
            playing,
            can_seek: true,
        }));
        if heard.elapsed() >= PAUSED {
            return;
        }
    }
}
