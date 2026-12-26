//! zalor-ui's [`Platform`] on Android: the calls go to `FileActions.java`, and its natives bring
//! the results back.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use jni::objects::{JByteArray, JClass, JObject, JObjectArray, JString, JValue};
use jni::refs::Global;
use jni::{Env, EnvUnowned, JavaVM, jni_sig, jni_str};
use zalor_ui::Speech;
use zalor_ui::outward::{Dragged, TextAction};
use zalor_ui::platform::drop_target;
use zalor_ui::platform::system_config::{self, SystemConfig};
use zalor_ui::platform::{
    CalendarEvent, ExportTo, Incoming, Notice, PickKind, Platform, Share, allowed_content_uri,
    deliver, deliver_notice, safe_file_name, set_platform, shared_text, wake,
};

/// The pickers still open, by request number.
static PICKS: Mutex<Option<HashMap<i32, Sender<Vec<PathBuf>>>>> = Mutex::new(None);
static NEXT_PICK: AtomicI32 = AtomicI32::new(0);
static PLATFORM: OnceLock<Arc<Android>> = OnceLock::new();

fn picks() -> std::sync::MutexGuard<'static, Option<HashMap<i32, Sender<Vec<PathBuf>>>>> {
    PICKS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Makes the app's file, share, link and clipboard actions go to Android.
pub(crate) fn install() {
    let platform = PLATFORM.get_or_init(|| Arc::new(Android));
    set_platform(platform.clone());
    // The backend opens downloaded files itself.
    zalor_backend::real::set_file_opener(|path| {
        if let Some(platform) = PLATFORM.get() {
            platform.open_file(path);
        }
    });
}

/// How long an answer to "save data or power?" is believed.
const EVERY: std::time::Duration = std::time::Duration::from_secs(30);

/// Tells the UI where to read whether Android asks to save data or power, so that videos do not
/// play by themselves then. Asked when a frame wants to know and the last answer is old: no
/// thread wakes the phone for it.
pub(crate) fn watch_saving() {
    static LAST: Mutex<Option<(std::time::Instant, bool)>> = Mutex::new(None);
    zalor_ui::set_autoplay_restriction(|| {
        let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((at, saving)) = *last
            && at.elapsed() < EVERY
        {
            return saving;
        }
        let mut saving = false;
        if let Some(platform) = PLATFORM.get() {
            platform.with_files(|env, files| {
                saving = env
                    .call_method(
                        files,
                        jni_str!("savesResources"),
                        jni_sig!(() -> jboolean),
                        &[],
                    )?
                    .z()?;
                Ok(())
            });
        }
        *last = Some((std::time::Instant::now(), saving));
        saving
    });
}

/// What the battery page shows (`FileActions.powerState`).
pub(crate) fn watch_power() {
    zalor_ui::set_power_reader(|| {
        let mut bits = None;
        PLATFORM.get()?.with_files(|env, files| {
            bits = Some(
                env.call_method(files, jni_str!("powerState"), jni_sig!(() -> jint), &[])?
                    .i()?,
            );
            Ok(())
        });
        bits.map(|bits| zalor_ui::PowerState {
            power_saver: bits & 1 != 0,
            data_saver: bits & 2 != 0,
            metered: bits & 4 != 0,
            unrestricted: bits & 8 != 0,
        })
    });
}

/// How long the voice's state is believed.
const SPEECH_EVERY: std::time::Duration = std::time::Duration::from_millis(500);

static SPEECH: Mutex<Option<(std::time::Instant, Speech)>> = Mutex::new(None);

fn speech_read() -> std::sync::MutexGuard<'static, Option<(std::time::Instant, Speech)>> {
    SPEECH.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Holds no activity: each call goes to the one that shows, or nowhere.
struct Android;

impl Android {
    fn drag_files(&self, paths: &[PathBuf]) {
        self.with_files(|env, files| {
            let paths = strings(env, paths)?;
            env.call_method(
                files,
                jni_str!("dragFiles"),
                jni_sig!((java.lang.String[]) -> void),
                &[JValue::Object(&paths)],
            )?;
            Ok(())
        });
    }
}

/// The `FileActions` of a bubble, or the `HeadFiles` of a chat head's panel, while it is in
/// front: its pickers and their answers belong to it, and the window may be gone.
static FRONT: Mutex<Option<(JavaVM, Arc<Global<JObject<'static>>>)>> = Mutex::new(None);

fn front() -> std::sync::MutexGuard<'static, Option<(JavaVM, Arc<Global<JObject<'static>>>)>> {
    FRONT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// UI thread: a bubble with its own `FileActions` came to the front, or left. Leaving clears
/// only its own: the one taking the front may have been set before.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_BubbleActivity_nativeFront<'local>(
    env: EnvUnowned<'local>,
    _class: JClass<'local>,
    files: JObject<'local>,
    in_front: bool,
) {
    set_front(env, &files, in_front);
}

/// UI thread: the same for the panel of a chat head, with its `HeadFiles`.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ChatHeads_nativeFront<'local>(
    env: EnvUnowned<'local>,
    _class: JClass<'local>,
    files: JObject<'local>,
    in_front: bool,
) {
    set_front(env, &files, in_front);
}

fn set_front<'local>(mut env: EnvUnowned<'local>, files: &JObject<'local>, in_front: bool) {
    env.with_env(|env| {
        if in_front {
            let next = (env.get_java_vm()?, Arc::new(env.new_global_ref(files)?));
            *front() = Some(next);
        } else {
            let mut held = front();
            let mine = match held.as_ref() {
                Some((_, current)) => env.is_same_object(current.as_ref(), files)?,
                None => false,
            };
            if mine {
                *held = None;
            }
        }
        Ok::<_, jni::errors::Error>(())
    })
    .resolve::<zalor_ui::jni_policy::Quiet>();
}

/// Runs `call` with the main activity's `FileActions`, where there is an activity.
#[expect(unsafe_code, reason = "android-activity hands out raw JNI pointers")]
fn with_main(call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> Result<(), jni::errors::Error>) {
    let Some(app) = crate::runtime::current_app() else {
        return;
    };
    // SAFETY: the VM pointer is the process's Java VM.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    let done = vm.attach_current_thread(|env| -> Result<(), jni::errors::Error> {
        // SAFETY: the activity is a global reference that outlives `android_main`; a
        // `JObject` does not delete it.
        let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr().cast()) };
        let done = env
            .call_method(
                &activity,
                jni_str!("files"),
                jni_sig!(() -> io.github.tnowad.zalor.FileActions),
                &[],
            )
            .and_then(jni::objects::JValueOwned::l)
            .and_then(|files| call(env, &files));
        if done.is_err() {
            env.exception_clear();
        }
        done
    });
    if done.is_err() {
        log::warn!("a system action failed");
    }
}

impl Android {
    /// Runs `call` with the `FileActions` of whoever is in front. A failure is logged without its details,
    /// which may quote a path or a link.
    #[expect(
        clippy::unused_self,
        reason = "the handle holds no activity of its own"
    )]
    fn with_files(
        &self,
        call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> Result<(), jni::errors::Error>,
    ) {
        let bubble = front()
            .as_ref()
            .map(|(vm, files)| (vm.clone(), files.clone()));
        if let Some((vm, files)) = bubble {
            let done = vm.attach_current_thread(|env| -> Result<(), jni::errors::Error> {
                let done = call(env, files.as_ref().as_ref());
                if done.is_err() {
                    env.exception_clear();
                }
                done
            });
            if done.is_err() {
                log::warn!("a system action failed");
            }
            return;
        }
        with_main(call);
    }

    /// `FileActions.<method>(String)`.
    fn with_string(&self, method: &'static jni::strings::JNIStr, value: &str) {
        self.with_files(|env, files| {
            let value = env.new_string(value)?;
            env.call_method(
                files,
                method,
                jni_sig!((java.lang.String) -> void),
                &[JValue::Object(&value)],
            )?;
            Ok(())
        });
    }

    fn with_path(&self, method: &'static jni::strings::JNIStr, path: &Path) {
        if let Some(path) = path.to_str() {
            self.with_string(method, path);
        }
    }
}

/// A Java `String[]` of `paths`; a path that is not text is left out.
fn strings<'local>(
    env: &mut Env<'local>,
    paths: &[PathBuf],
) -> Result<JObjectArray<'local, JString<'local>>, jni::errors::Error> {
    let paths: Vec<&str> = paths.iter().filter_map(|p| p.to_str()).collect();
    let array = JObjectArray::<JString>::new(env, paths.len(), JString::null())?;
    for (i, path) in paths.iter().enumerate() {
        let path = env.new_string(path)?;
        array.set_element(env, i, &path)?;
    }
    Ok(array)
}

/// A Java `String`, or null.
fn optional<'local>(
    env: &mut Env<'local>,
    text: Option<&str>,
) -> Result<JObject<'local>, jni::errors::Error> {
    Ok(match text {
        Some(text) => env.new_string(text)?.into(),
        None => JObject::null(),
    })
}

impl Platform for Android {
    fn pick(&self, kind: PickKind, done: Sender<Vec<PathBuf>>) {
        // The codes of `FileActions`. There is no folder to pick: the sender is dropped.
        let kind = match kind {
            PickKind::Photos | PickKind::EditPhotos => 0,
            PickKind::Media => 1,
            PickKind::Files => 2,
            PickKind::Folder => return,
        };
        let request = NEXT_PICK.fetch_add(1, Ordering::Relaxed);
        picks()
            .get_or_insert_with(HashMap::new)
            .insert(request, done);
        self.with_files(|env, files| {
            env.call_method(
                files,
                jni_str!("pick"),
                jni_sig!((jint, jint) -> void),
                &[JValue::Int(request), JValue::Int(kind)],
            )?;
            Ok(())
        });
    }

    fn export(&self, file: &Path, to: ExportTo) {
        let Some(path) = file.to_str() else { return };
        let to = match to {
            ExportTo::Chosen => 0,
            ExportTo::Gallery => 1,
            ExportTo::Downloads => 2,
        };
        self.with_files(|env, files| {
            let path = env.new_string(path)?;
            env.call_method(
                files,
                jni_str!("export"),
                jni_sig!((java.lang.String, jint) -> void),
                &[JValue::Object(&path), JValue::Int(to)],
            )?;
            Ok(())
        });
    }

    fn open_file(&self, file: &Path) {
        self.with_path(jni_str!("openFile"), file);
    }

    fn share_file(&self, file: &Path) {
        self.with_path(jni_str!("shareFile"), file);
    }

    fn forget_handed_out(&self) {
        self.with_files(|env, files| {
            env.call_method(files, jni_str!("forgetOut"), jni_sig!(() -> void), &[])?;
            Ok(())
        });
    }

    fn drags_out(&self) -> bool {
        true
    }

    fn drag_out(&self, what: Dragged) {
        match what {
            Dragged::File(path) => self.drag_files(std::slice::from_ref(&path)),
            Dragged::Files(paths) => self.drag_files(&paths),
            Dragged::Text(text) => self.with_string(jni_str!("dragText"), &text),
        }
    }

    fn text_actions(&self) -> Vec<TextAction> {
        let mut found = 0;
        self.with_files(|env, files| {
            found = env
                .call_method(files, jni_str!("textActions"), jni_sig!(() -> jint), &[])?
                .i()?;
            Ok(())
        });
        let each = [(1, TextAction::Translate), (2, TextAction::Define)];
        each.iter()
            .filter(|(bit, _)| found & bit != 0)
            .map(|(_, action)| *action)
            .collect()
    }

    fn text_action(&self, action: TextAction, text: &str) {
        self.with_files(|env, files| {
            let text = env.new_string(text)?;
            env.call_method(
                files,
                jni_str!("textAction"),
                jni_sig!((jint, java.lang.String) -> void),
                &[
                    JValue::Int(i32::from(action == TextAction::Define)),
                    JValue::Object(&text),
                ],
            )?;
            Ok(())
        });
    }

    fn open_url(&self, url: &str) {
        self.with_string(jni_str!("openUrl"), url);
    }

    fn copy_text(&self, text: &str) {
        self.with_string(jni_str!("copyText"), text);
    }

    fn copy_image(&self, png: &[u8]) {
        self.with_files(|env, files| {
            let png = env.byte_array_from_slice(png)?;
            env.call_method(
                files,
                jni_str!("copyImage"),
                jni_sig!(([jbyte]) -> void),
                &[JValue::Object(&png)],
            )?;
            Ok(())
        });
    }

    fn clipboard_text(&self) -> Option<String> {
        let mut text = None;
        self.with_files(|env, files| {
            let value = env
                .call_method(
                    files,
                    jni_str!("clipboardText"),
                    jni_sig!(() -> java.lang.String),
                    &[],
                )?
                .l()?;
            if !value.is_null() {
                text = Some(env.cast_local::<JString>(value)?.try_to_string(env)?);
            }
            Ok(())
        });
        text
    }

    /// The main window's `FileActions` alone: a bubble or head in front has no such question.
    fn hide_overlays(&self, on: bool) -> bool {
        let mut done = false;
        with_main(|env, files| {
            done = env
                .call_method(
                    files,
                    jni_str!("hideOverlays"),
                    jni_sig!("(Z)Z"),
                    &[JValue::Bool(on)],
                )?
                .z()?;
            Ok(())
        });
        done
    }

    fn discard(&self, files: &[PathBuf]) {
        for file in files {
            self.with_path(jni_str!("discard"), file);
        }
    }

    fn share(&self, text: Option<&str>, files: &[PathBuf]) {
        self.with_files(|env, object| {
            let text = optional(env, text)?;
            let files = strings(env, files)?;
            env.call_method(
                object,
                jni_str!("share"),
                jni_sig!((java.lang.String, java.lang.String[]) -> void),
                &[JValue::Object(&text), JValue::Object(&files)],
            )?;
            Ok(())
        });
    }

    fn add_to_calendar(&self, event: &CalendarEvent) {
        self.with_files(|env, files| {
            let title = env.new_string(&event.title)?;
            let repeat = optional(env, event.repeat.as_deref())?;
            env.call_method(
                files,
                jni_str!("calendar"),
                jni_sig!((java.lang.String, jlong, java.lang.String) -> void),
                &[
                    JValue::Object(&title),
                    JValue::Long(event.begin_ms),
                    JValue::Object(&repeat),
                ],
            )?;
            Ok(())
        });
    }

    fn speak(&self, text: Option<&str>) {
        *speech_read() = None;
        self.with_files(|env, files| {
            let text = optional(env, text)?;
            env.call_method(
                files,
                jni_str!("speak"),
                jni_sig!((java.lang.String) -> void),
                &[JValue::Object(&text)],
            )?;
            Ok(())
        });
    }

    fn speech(&self) -> Speech {
        // Asked every frame: the answer crosses into Java now and then only.
        let mut last = speech_read();
        if let Some((at, state)) = *last
            && at.elapsed() < SPEECH_EVERY
        {
            return state;
        }
        let mut state = Speech::Unavailable;
        self.with_files(|env, files| {
            state = match env
                .call_method(files, jni_str!("speechState"), jni_sig!(() -> jint), &[])?
                .i()?
            {
                1 => Speech::Idle,
                2 => Speech::Speaking,
                _ => Speech::Unavailable,
            };
            Ok(())
        });
        *last = Some((std::time::Instant::now(), state));
        state
    }
}

fn paths(
    env: &mut Env<'_>,
    array: &JObjectArray<'_, JString<'_>>,
) -> Result<Vec<PathBuf>, jni::errors::Error> {
    let mut paths = Vec::new();
    for i in 0..array.len(env)? {
        let path = array.get_element(env, i)?;
        paths.push(PathBuf::from(path.try_to_string(env)?));
    }
    Ok(paths)
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_FileActions_nativePicked<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    request: i32,
    picked: JObjectArray<'local, JString<'local>>,
) -> bool {
    env.with_env(|env| {
        let picked = paths(env, &picked)?;
        let done = picks().as_mut().and_then(|p| p.remove(&request));
        let taken = done.is_some_and(|done| done.send(picked).is_ok());
        wake();
        Ok::<_, jni::errors::Error>(taken)
    })
    .resolve::<zalor_ui::jni_policy::Quiet>()
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_FileActions_nativeShared<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    files: JObjectArray<'local, JString<'local>>,
    text: JString<'local>,
    target: JString<'local>,
    from: JString<'local>,
) {
    env.with_env(|env| {
        let target = if target.is_null() {
            None
        } else {
            Some(zalor_model::ConvId::new(target.try_to_string(env)?))
        };
        let files = paths(env, &files)?;
        let text = if text.is_null() {
            None
        } else {
            shared_text(&text.try_to_string(env)?)
        };
        let from = if from.is_null() {
            None
        } else {
            Some(from.try_to_string(env)?)
        };
        deliver(Incoming::Share(Share {
            files,
            text,
            target,
            from,
        }));
        Ok::<_, jni::errors::Error>(())
    })
    .resolve::<zalor_ui::jni_policy::Quiet>();
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_FileActions_nativeNotice<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    from: JString<'local>,
    notice: i32,
) {
    env.with_env(|env| {
        let chat = if from.is_null() {
            None
        } else {
            Some(zalor_model::ConvId::new(from.try_to_string(env)?))
        };
        let notice = match notice {
            0 => Notice::Saved,
            1 => Notice::SaveFailed,
            2 => Notice::Refused,
            4 => Notice::TooLarge,
            5 => Notice::NotAttached,
            _ => Notice::NoApp,
        };
        deliver_notice(chat, notice);
        Ok::<_, jni::errors::Error>(())
    })
    .resolve::<zalor_ui::jni_policy::Quiet>();
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_FileActions_nativePastedImage<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    image: JByteArray<'local>,
) {
    env.with_env(|env| {
        deliver(Incoming::PastedImage(env.convert_byte_array(&image)?));
        Ok::<_, jni::errors::Error>(())
    })
    .resolve::<zalor_ui::jni_policy::Quiet>();
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_FileActions_nativeSafeName<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    name: JString<'local>,
    extension: JString<'local>,
) -> JString<'local> {
    env.with_env(|env| {
        let name = safe_file_name(&name.try_to_string(env)?, &extension.try_to_string(env)?);
        env.new_string(name)
    })
    .resolve::<zalor_ui::jni_policy::Quiet>()
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_FileActions_nativeAllowUri<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    uri: JString<'local>,
    own: JString<'local>,
) -> bool {
    env.with_env(|env| {
        Ok::<_, jni::errors::Error>(allowed_content_uri(
            &uri.try_to_string(env)?,
            &own.try_to_string(env)?,
        ))
    })
    .resolve::<zalor_ui::jni_policy::Quiet>()
}

/// What the keyboard or the clipboard put in (copies of our own).
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_FileActions_nativeInserted<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    files: JObjectArray<'local, JString<'local>>,
) {
    env.with_env(|env| {
        deliver(Incoming::Inserted(paths(env, &files)?));
        Ok::<_, jni::errors::Error>(())
    })
    .resolve::<zalor_ui::jni_policy::Quiet>();
}

/// Where a drag from another app is, so that the chat row under it can light up.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_FileActions_nativeDragAt<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    x: f32,
    y: f32,
) {
    drop_target::moved((x >= 0.0 && y >= 0.0).then_some((x, y)));
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_FileActions_nativeDropTarget<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
) -> JString<'local> {
    env.with_env(|env| match drop_target::over() {
        Some(conv) => env.new_string(conv.as_str()),
        None => Ok(JString::null()),
    })
    .resolve::<zalor_ui::jni_policy::Quiet>()
}

/// What was dropped on the window from another app: offered to the chat whose row it was
/// dropped on, or else the chat in view.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_FileActions_nativeDropped<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    files: JObjectArray<'local, JString<'local>>,
    text: JString<'local>,
    target: JString<'local>,
) {
    env.with_env(|env| {
        let target = if target.is_null() {
            crate::notify::active_chat()
        } else {
            Some(zalor_model::ConvId::new(target.try_to_string(env)?))
        };
        let files = paths(env, &files)?;
        let text = if text.is_null() {
            None
        } else {
            shared_text(&text.try_to_string(env)?)
        };
        deliver(Incoming::Share(Share {
            files,
            text,
            target,
            from: None,
        }));
        Ok::<_, jni::errors::Error>(())
    })
    .resolve::<zalor_ui::jni_policy::Quiet>();
}

/// A size in dp; 0 (unknown) for what no screen has.
fn dp(size: i32) -> f32 {
    u16::try_from(size).map_or(0.0, f32::from)
}

/// What `ZalorActivity` reads from the system's configuration, at start and at each change.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ZalorActivity_nativeConfiguration<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    font_scale: f32,
    dark: bool,
    languages: JString<'local>,
    width_dp: i32,
    height_dp: i32,
) {
    env.with_env(|env| {
        let language = system_config::language_of(&languages.try_to_string(env)?);
        let language_changed = system_config::report(SystemConfig {
            font_scale,
            dark,
            language,
            width_dp: dp(width_dp),
            height_dp: dp(height_dp),
        });
        if language_changed {
            crate::notify::system_language_changed();
        }
        wake();
        Ok::<_, jni::errors::Error>(())
    })
    .resolve::<zalor_ui::jni_policy::Quiet>();
}
