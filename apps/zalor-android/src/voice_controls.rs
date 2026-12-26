//! A playing voice message for `VoiceControls.java`: what the UI publishes on the media hub goes
//! to the system, and the system's buttons come back through it. Behind another app no frame is
//! drawn: the buttons then work on the audio itself, and a thread says how far it is and goes on
//! to the next message. `Earpiece.java` takes the samples from here at the ear.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use jni::objects::{JClass, JObject, JShortArray, JValue};
use jni::refs::Global;
use jni::{Env, EnvUnowned, JavaVM, jni_sig, jni_str};
use zalor_audio::{Remote, Tap};
use zalor_model::media_hub::{self, MediaControl, MediaKind, NowPlaying};
use zalor_model::{Media, MsgId};
use zalor_ui::{HandBack, Offered, SharedModel};

/// `VoiceControls.java`, kept from its own call: what plays alone is told to the instance that
/// has the notification, which may be of an activity that is gone.
static ALONE_CLASS: OnceLock<(JavaVM, Global<JClass<'static>>)> = OnceLock::new();
static MODEL: OnceLock<SharedModel> = OnceLock::new();
/// What plays without frames.
static ALONE: Mutex<Option<Offered>> = Mutex::new(None);
/// Which thread is the one that watches it.
static WATCH: AtomicU64 = AtomicU64::new(0);
/// The speed asked for in the notification, in percent.
static SPEED: AtomicU32 = AtomicU32::new(100);
/// What the earpiece plays.
static EAR: Mutex<Option<Tap>> = Mutex::new(None);

/// How often the notification is told how far the message is.
const LOOK: Duration = Duration::from_millis(500);
/// How long it goes on looking at a paused message.
const PAUSED: Duration = Duration::from_secs(2);
/// How long the next message may take to arrive.
const FETCH: Duration = Duration::from_secs(30);
/// How often it looks whether it has.
const FETCH_LOOK: Duration = Duration::from_millis(100);

// As in VoiceControls.java.
const PLAY: i32 = 0;
const PAUSE: i32 = 1;
const STOP: i32 = 2;
const SEEK: i32 = 3;
const NEXT: i32 = 4;
const FASTER: i32 = 5;

/// The model is what says whether a message is still there while no frame is drawn.
pub(crate) fn watch_model(model: SharedModel) {
    let _ = MODEL.set(model);
}

fn now_ms() -> i64 {
    std::time::UNIX_EPOCH
        .elapsed()
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// Whether the message is still there to be heard. A call is asked about apart: it pauses.
fn allowed(on: &Offered) -> bool {
    MODEL
        .get()
        .is_some_and(|model| on.may_sound(model.lock().state(), now_ms()))
}

/// The media controls are up, playing or paused not long ago (`VoiceControls.java`).
static HOLDS: AtomicBool = AtomicBool::new(false);

pub(crate) fn holds() -> bool {
    HOLDS.load(Ordering::SeqCst)
}

/// What plays does so without frames.
pub(crate) fn is_alone() -> bool {
    alone().is_some()
}

fn alone() -> Option<Offered> {
    ALONE.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// The message in hand, whether frames are drawn or not.
fn in_hand() -> Option<Offered> {
    alone().or_else(zalor_ui::offered)
}

pub(crate) fn install() {
    let was_playing = AtomicBool::new(false);
    media_hub::hub().set_listener(move || {
        // Of any kind: the process may be staying to play it.
        let playing = media_hub::hub().now().is_some_and(|now| now.playing);
        let was = was_playing.swap(playing, Ordering::SeqCst);
        if crate::lifecycle::playback_stopped(was, playing) {
            crate::runtime::view_closed();
        }
        // Calls have their own controls (CallService, Pip); videos pause with the window.
        let now = media_hub::hub()
            .now()
            .filter(|n| n.kind == MediaKind::Voice);
        // Not from the model: it may be locked by the frame that publishes.
        let has_next = zalor_ui::offered().is_some_and(|o| o.has_next);
        tell(now.as_ref(), has_next);
    });
}

/// Tells the showing activity's controls.
fn tell(now: Option<&NowPlaying>, has_next: bool) {
    let _ = crate::java::with_shown(
        "voiceControls",
        "io/github/tnowad/zalor/VoiceControls",
        |env, controls| update(env, controls, now, has_next),
    );
}

/// Calls the controls whose notification is up, with or without an activity.
fn alone_controls(call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> jni::errors::Result<()>) {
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
                    call(env, &controls)
                }
            });
        if done.is_err() {
            env.exception_clear();
        }
        done
    });
}

fn tell_alone(now: Option<&NowPlaying>, has_next: bool) {
    alone_controls(|env, controls| update(env, controls, now, has_next));
}

fn update(
    env: &mut Env<'_>,
    controls: &JObject<'_>,
    now: Option<&NowPlaying>,
    has_next: bool,
) -> jni::errors::Result<()> {
    // The title is the app's own words, never a name.
    let title = env.new_string(now.map_or("", |n| n.title.as_str()))?;
    let ms = |ms: u64| i64::try_from(ms).unwrap_or(0);
    env.call_method(
        controls,
        jni_str!("update"),
        jni_sig!("(Ljava/lang/String;JJJZZ)V"),
        &[
            JValue::Object(&title),
            JValue::Long(now.map_or(0, |n| n.id.cast_signed())),
            JValue::Long(now.map_or(0, |n| ms(n.length_ms))),
            JValue::Long(now.map_or(0, |n| ms(n.position_ms))),
            JValue::Bool(now.is_some_and(|n| n.playing)),
            JValue::Bool(has_next),
        ],
    )?;
    Ok(())
}

/// The next message is on its way: the phone stays awake for it.
fn tell_loading() {
    alone_controls(|env, controls| {
        env.call_method(controls, jni_str!("loading"), jni_sig!("()V"), &[])?;
        Ok(())
    });
}

/// How fast, as the player is to be told.
#[expect(clippy::cast_precision_loss, reason = "50 to 300")]
fn speed() -> f32 {
    SPEED.load(Ordering::SeqCst) as f32 / 100.0
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_VoiceControls_nativeControl<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    control: i32,
    argument: i64,
) {
    let at = u64::try_from(argument).unwrap_or(0);
    let on = alone();
    match control {
        FASTER => {
            SPEED.store(u32::try_from(at).unwrap_or(100), Ordering::SeqCst);
            if let Some(on) = in_hand() {
                on.audio.set_speed(speed());
            }
        }
        NEXT if on.is_some() => watch_again(true),
        NEXT => {
            if zalor_ui::offered().is_some_and(|o| !o.locked && o.has_next) {
                zalor_ui::ask_next();
                // Also what wakes the frame that does it.
                media_hub::hub().push_control(MediaControl::Pause);
            }
        }
        _ => {
            let control = match control {
                PLAY => MediaControl::Play,
                PAUSE => MediaControl::Pause,
                SEEK => MediaControl::SeekTo(at),
                STOP => MediaControl::Stop,
                _ => return,
            };
            let Some(on) = on else {
                // At once too: a call or the headphones do not wait for a frame.
                if control == MediaControl::Pause
                    && let Some(offered) = zalor_ui::offered()
                {
                    offered.audio.pause();
                }
                media_hub::hub().push_control(control);
                return;
            };
            match control {
                MediaControl::Pause => on.audio.pause(),
                MediaControl::Stop => on.audio.stop(),
                // Looked at again: the message may be gone since.
                _ if !allowed(&on) => on.audio.stop(),
                MediaControl::Play if !crate::notify::in_call() => on.audio.play(),
                MediaControl::SeekTo(ms) => on.audio.seek_ms(ms),
                _ => {}
            }
            watch_again(false);
        }
    }
}

/// Starts looking anew: the notification is told what became of the press. With `skip`, the next
/// message first.
fn watch_again(skip: bool) {
    let mine = WATCH.fetch_add(1, Ordering::SeqCst) + 1;
    let spawned = std::thread::Builder::new()
        .name("zalor-voice-alone".into())
        .spawn(move || watch(mine, skip));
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
    if !on {
        let was = ALONE.lock().unwrap_or_else(PoisonError::into_inner).take();
        if was.is_some() {
            // The frames publish afresh: what was last heard from them is old.
            media_hub::hub().publish(None);
        }
        return false;
    }
    let offered = zalor_ui::offered();
    let goes_on = offered.clone().filter(allowed);
    let went = goes_on.is_some();
    if went {
        *ALONE.lock().unwrap_or_else(PoisonError::into_inner) = goes_on;
        zalor_ui::left_alone();
        watch_again(false);
    } else if let Some(offered) = offered {
        // Nothing to control it with: it does not play on unseen.
        offered.audio.pause();
    }
    went
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_VoiceControls_nativeHolds<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    holds: bool,
) {
    if HOLDS.swap(holds, Ordering::SeqCst)
        && !holds
        && let Err(e) = zalo_redact::catching(crate::runtime::view_closed)
    {
        log::error!("playback: {e:?}");
    }
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_VoiceControls_nativeInCall<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
) -> bool {
    crate::notify::in_call()
}

/// Takes the samples of the message in hand for the earpiece and gives their rate, or gives
/// them back. 0 where there is nothing to take.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_Earpiece_nativeTap<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    on: bool,
) -> i32 {
    let mut ear = EAR.lock().unwrap_or_else(PoisonError::into_inner);
    // The one before lets go first: it may be of the same audio.
    *ear = None;
    let Some(on) = in_hand().filter(|o| on && !o.locked) else {
        return 0;
    };
    *ear = Some(on.audio.tap());
    i32::try_from(on.audio.rate()).unwrap_or(0)
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_Earpiece_nativePull<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    out: JShortArray<'local>,
) {
    env.with_env(|env| {
        let mut samples = vec![0.0f32; out.len(env)?];
        if let Some(tap) = EAR.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
            tap.fill(&mut samples);
        }
        #[expect(clippy::cast_possible_truncation, reason = "clamped")]
        let samples: Vec<i16> = samples
            .iter()
            .map(|s| (s.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16)
            .collect();
        out.set_region(env, 0, &samples)
    })
    .resolve::<zalor_ui::jni_policy::Quiet>();
}

fn current(mine: u64) -> bool {
    WATCH.load(Ordering::SeqCst) == mine
}

/// Tells the notification how far the message is, until it ends, has been paused for a moment
/// or the frames are back.
fn watch(mine: u64, skip: bool) {
    let Some(model) = MODEL.get() else {
        return;
    };
    if skip {
        advance(model, mine, false);
    }
    let mut heard = Instant::now();
    let mut was_playing = alone().is_some_and(|on| on.audio.is_playing());
    while current(mine) {
        std::thread::sleep(LOOK);
        let Some(mut on) = alone() else {
            return;
        };
        if !current(mine) {
            return;
        }
        // A recall, a hidden chat, signing out: it ends.
        if !allowed(&on) {
            on.audio.stop();
            tell_alone(None, false);
            return;
        }
        if crate::notify::in_call() {
            on.audio.pause();
        }
        let mut playing = on.audio.is_playing();
        // A message at its end is back at its start and stopped.
        if was_playing && !playing && on.audio.position_ms() == 0 {
            if on.in_sequence && !crate::notify::in_call() && advance(model, mine, true) {
                was_playing = true;
                heard = Instant::now();
                continue;
            }
            if current(mine) {
                tell_alone(None, false);
            }
            return;
        }
        on.audio.revive();
        playing &= on.audio.is_playing();
        was_playing = playing;
        if playing {
            heard = Instant::now();
        }
        on.has_next = on.next(model.lock().state(), now_ms(), false).is_some();
        tell_alone(
            Some(&now_playing(&on, playing, on.audio.position_ms())),
            on.has_next,
        );
        if heard.elapsed() >= PAUSED {
            return;
        }
    }
}

fn now_playing(on: &Offered, playing: bool, position_ms: u64) -> NowPlaying {
    NowPlaying {
        kind: MediaKind::Voice,
        id: on.id,
        title: zalor_ui::voice_title(),
        artist: String::new(),
        length_ms: on.audio.duration_ms(),
        position_ms,
        playing,
        can_seek: true,
    }
}

/// The bytes of `url`, asked of the backend where they are not there. `None` when the download
/// failed or took too long, or something else was asked for since.
fn fetch(model: &SharedModel, mine: u64, url: &str) -> Option<Arc<[u8]>> {
    let start = Instant::now();
    model.lock().state_mut().retry_media(url);
    while current(mine) && start.elapsed() < FETCH {
        {
            let mut core = model.lock();
            match core.state().media(url) {
                Some(Media::Loaded(_)) => return core.state_mut().take_media(url),
                Some(Media::Failed) => return None,
                Some(Media::Pending) => {}
                None => {
                    let command = core.state_mut().request_media(url)?;
                    core.dispatch(command);
                }
            }
        }
        std::thread::sleep(FETCH_LOOK);
    }
    None
}

/// Goes on with the voice message after the one in hand. With `unheard`, the first one that was
/// not played yet.
fn advance(model: &SharedModel, mine: u64, unheard: bool) -> bool {
    let Some(on) = alone() else {
        return false;
    };
    let next: Option<(Option<MsgId>, String)> = on.next(model.lock().state(), now_ms(), unheard);
    let Some((message, url)) = next else {
        return false;
    };
    tell_loading();
    let Some(bytes) = fetch(model, mine, &url) else {
        return false;
    };
    let Ok(pcm) = zalor_audio::decode(&bytes) else {
        log::warn!("cannot play the next voice message");
        return false;
    };
    let pcm = Arc::new(pcm);
    let audio = Remote::of((*pcm).clone());
    audio.set_speed(speed());
    let mut next = Offered {
        audio: audio.clone(),
        id: media_hub::id_of(&url),
        message,
        url: url.clone(),
        ..on
    };
    if !allowed(&next) || crate::notify::in_call() {
        return false;
    }
    next.has_next = next.next(model.lock().state(), now_ms(), false).is_some();
    {
        let mut slot = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
        // The frames came back, or a button was pressed meanwhile.
        if !current(mine) || slot.is_none() {
            return false;
        }
        if let Some(before) = slot.as_ref() {
            before.audio.stop();
        }
        zalor_ui::hand_back(HandBack {
            account: next.account.clone(),
            conv: next.conv.clone(),
            url,
            pcm,
            audio,
        });
        *slot = Some(next.clone());
    }
    next.audio.play();
    tell_alone(Some(&now_playing(&next, true, 0)), next.has_next);
    true
}
