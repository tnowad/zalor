//! The natives of `ZalorSurfaceView.java`: a chat on a surface of its own, drawn and fed by
//! `zalor_ui::host`. Failures are logged without their details, which may quote a chat.

use jni::objects::{JClass, JObject, JString};
use jni::refs::Global;
use jni::signature::MethodSignature;
use jni::strings::JNIStr;
use jni::{Env, EnvUnowned, JValue, JavaVM, jni_sig, jni_str};
use zalor_ui::host::{
    self, Blocked, Geometry, KeyboardCommand, NativeWindow, SurfaceInput, SurfaceSink,
};
use zalor_ui::jni_policy::Quiet;

/// Calls back into the view, from the render thread. The view hands everything to the UI thread.
struct View {
    vm: JavaVM,
    view: Global<JObject<'static>>,
}

impl View {
    fn call(&self, call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> jni::errors::Result<()>) {
        let done = self
            .vm
            .attach_current_thread(|env| -> jni::errors::Result<()> {
                let done = env.with_local_frame(16, |env| call(env, self.view.as_ref()));
                if done.is_err() {
                    env.exception_clear();
                }
                done
            });
        if done.is_err() {
            log::warn!("surface: a call into the view failed");
        }
    }

    fn plain(&self, method: &'static JNIStr) {
        self.call(|env, view| {
            const NONE: MethodSignature<'static, 'static> = jni_sig!(() -> void);
            env.call_method(view, method, NONE, &[])?;
            Ok(())
        });
    }
}

fn strings<'local>(
    env: &mut Env<'local>,
    all: &[&str],
) -> jni::errors::Result<jni::objects::JObjectArray<'local, JString<'local>>> {
    let empty = env.new_string("")?;
    let array = env.new_object_type_array::<JString>(all.len(), &empty)?;
    for (i, text) in all.iter().enumerate() {
        env.with_local_frame(4, |env| -> jni::errors::Result<()> {
            let text = env.new_string(text)?;
            array.set_element(env, i, &text)
        })?;
    }
    Ok(array)
}

impl SurfaceSink for View {
    fn keyboard(&mut self, command: KeyboardCommand) {
        match command {
            KeyboardCommand::Start {
                epoch,
                text,
                start,
                end,
                password,
                kind,
            } => self.call(|env, view| {
                let text = env.new_string(&text)?;
                env.call_method(
                    view,
                    jni_str!("keyboardStart"),
                    jni_sig!("(ILjava/lang/String;IIZI)V"),
                    &[
                        JValue::Int(epoch),
                        JValue::Object(&text),
                        JValue::Int(start),
                        JValue::Int(end),
                        JValue::Bool(password),
                        JValue::Int(kind),
                    ],
                )?;
                Ok(())
            }),
            KeyboardCommand::Select { epoch, start, end } => self.call(|env, view| {
                env.call_method(
                    view,
                    jni_str!("keyboardSelect"),
                    jni_sig!("(III)V"),
                    &[JValue::Int(epoch), JValue::Int(start), JValue::Int(end)],
                )?;
                Ok(())
            }),
            KeyboardCommand::Show => self.plain(jni_str!("keyboardShow")),
            KeyboardCommand::Stop => self.plain(jni_str!("keyboardStop")),
        }
    }

    fn reader_tree(&mut self, numbers: &[i32], words: &[&str], focus: i32) {
        self.call(|env, view| {
            let array = env.new_int_array(numbers.len())?;
            array.set_region(env, 0, numbers)?;
            let words = strings(env, words)?;
            env.call_method(
                view,
                jni_str!("readerTree"),
                jni_sig!("([I[Ljava/lang/String;I)V"),
                &[
                    JValue::Object(&array),
                    JValue::Object(&words),
                    JValue::Int(focus),
                ],
            )?;
            Ok(())
        });
    }

    fn announce(&mut self, words: &[String]) {
        self.call(|env, view| {
            let words: Vec<&str> = words.iter().map(String::as_str).collect();
            let words = strings(env, &words)?;
            env.call_method(
                view,
                jni_str!("announce"),
                jni_sig!("([Ljava/lang/String;)V"),
                &[JValue::Object(&words)],
            )?;
            Ok(())
        });
    }

    fn shown(&mut self) {
        self.plain(jni_str!("shown"));
    }

    fn close(&mut self, _why: Blocked) {
        self.plain(jni_str!("closed"));
    }

    fn failed(&mut self) {
        self.plain(jni_str!("failed"));
    }

    fn open_app(&mut self) {
        self.plain(jni_str!("openApp"));
    }

    fn sounding(&mut self, on: bool) {
        self.call(|env, view| {
            env.call_method(
                view,
                jni_str!("sounding"),
                jni_sig!("(Z)V"),
                &[JValue::Bool(on)],
            )?;
            Ok(())
        });
    }

    fn titled(&mut self, name: &str) {
        self.call(|env, view| {
            let name = env.new_string(name)?;
            env.call_method(
                view,
                jni_str!("titled"),
                jni_sig!("(Ljava/lang/String;)V"),
                &[JValue::Object(&name)],
            )?;
            Ok(())
        });
    }

    fn backable(&mut self, can: bool) {
        self.call(|env, view| {
            env.call_method(
                view,
                jni_str!("backable"),
                jni_sig!("(Z)V"),
                &[JValue::Bool(can)],
            )?;
            Ok(())
        });
    }
}

#[expect(
    clippy::cast_sign_loss,
    reason = "a handle is a positive number that went through Java"
)]
fn handle(raw: i64) -> u64 {
    raw as u64
}

fn geometry(width: i32, height: i32, density: f32, screen: (i32, i32)) -> Geometry {
    Geometry {
        screen: (
            u32::try_from(screen.0).unwrap_or(0),
            u32::try_from(screen.1).unwrap_or(0),
        ),
        width: u32::try_from(width).unwrap_or(0).max(1),
        height: u32::try_from(height).unwrap_or(0).max(1),
        density: if density > 0.0 { density } else { 1.0 },
    }
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ZalorSurfaceView_nativeSimpleBubble<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
) -> bool {
    host::simple_bubble()
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ZalorSurfaceView_nativeOpenInApp<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    account: JString<'local>,
    conv: JString<'local>,
) {
    env.with_env(|env| {
        host::open_in_app(&account.try_to_string(env)?, &conv.try_to_string(env)?);
        Ok::<_, jni::errors::Error>(())
    })
    .resolve::<Quiet>();
}

/// Whether a chat window that cannot draw its chat may not hand it to the app either.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ZalorSurfaceView_nativeRefused<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    account: JString<'local>,
    conv: JString<'local>,
) -> bool {
    env.with_env(|env| {
        let account = account.try_to_string(env)?;
        let conv = conv.try_to_string(env)?;
        Ok::<_, jni::errors::Error>(host::refused(&conv, &account))
    })
    .resolve::<Quiet>()
}

/// The system's font size changed, which a chat view hears of with no activity of the app's.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ZalorSurfaceView_nativeFontScale<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    font_scale: f32,
) {
    zalor_ui::platform::system_config::report_font_scale(font_scale);
}

/// 0: not offered; the caller shows something else.
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ZalorSurfaceView_nativeOpen<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    view: JObject<'local>,
    conv: JString<'local>,
    account: JString<'local>,
    window: bool,
) -> i64 {
    env.with_env(|env| {
        let conv = conv.try_to_string(env)?;
        let account = if account.is_null() {
            None
        } else {
            Some(account.try_to_string(env)?)
        };
        let sink = View {
            vm: env.get_java_vm()?,
            view: env.new_global_ref(&view)?,
        };
        let id = host::open(&conv, account.as_deref(), window, Box::new(sink));
        Ok::<_, jni::errors::Error>(id.and_then(|id| i64::try_from(id).ok()).unwrap_or(0))
    })
    .resolve::<Quiet>()
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ZalorSurfaceView_nativeAttach<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    id: i64,
    surface: JObject<'local>,
    width: i32,
    height: i32,
    density: f32,
    screen_width: i32,
    screen_height: i32,
) {
    env.with_env(|env| {
        // SAFETY: a live `android.view.Surface` on the thread of this call.
        let window =
            unsafe { NativeWindow::from_surface(env.get_raw().cast(), surface.as_raw().cast()) };
        match window {
            Some(window) => host::attach(
                handle(id),
                window,
                geometry(width, height, density, (screen_width, screen_height)),
            ),
            None => log::warn!("surface: no window behind the view"),
        }
        Ok::<_, jni::errors::Error>(())
    })
    .resolve::<Quiet>();
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ZalorSurfaceView_nativeResize<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    id: i64,
    width: i32,
    height: i32,
    density: f32,
    screen_width: i32,
    screen_height: i32,
) {
    host::resize(
        handle(id),
        geometry(width, height, density, (screen_width, screen_height)),
    );
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ZalorSurfaceView_nativeDetach<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    id: i64,
) {
    host::detach(handle(id));
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ZalorSurfaceView_nativeClose<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    id: i64,
) {
    host::close(handle(id));
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ZalorSurfaceView_nativeTrim<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
) {
    host::trim();
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ZalorSurfaceView_nativeTouch<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    id: i64,
    action: i32,
    finger: i32,
    x: f32,
    y: f32,
) {
    host::input(
        handle(id),
        SurfaceInput::Touch {
            action,
            finger,
            x,
            y,
        },
    );
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ZalorSurfaceView_nativeFocus<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    id: i64,
    focused: bool,
) {
    host::input(handle(id), SurfaceInput::Focus(focused));
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ZalorSurfaceView_nativeMicElsewhere<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    id: i64,
) {
    host::input(handle(id), SurfaceInput::MicElsewhere);
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ZalorSurfaceView_nativeSilence<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    id: i64,
) {
    host::input(handle(id), SurfaceInput::Silence);
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ZalorSurfaceView_nativeBack<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    id: i64,
) {
    host::input(handle(id), SurfaceInput::Back);
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ZalorSurfaceView_nativeImeState<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    id: i64,
    epoch: i32,
    text: JString<'local>,
    start: i32,
    end: i32,
) {
    env.with_env(|env| {
        let text = text.try_to_string(env)?;
        host::input(
            handle(id),
            SurfaceInput::ImeState {
                epoch,
                text,
                start,
                end,
            },
        );
        Ok::<_, jni::errors::Error>(())
    })
    .resolve::<Quiet>();
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ZalorSurfaceView_nativeImeKey<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    id: i64,
    epoch: i32,
    key: i32,
) {
    host::input(handle(id), SurfaceInput::ImeKey { epoch, key });
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ZalorSurfaceView_nativeReader<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    id: i64,
    on: bool,
) {
    host::input(handle(id), SurfaceInput::Reader(on));
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_ZalorSurfaceView_nativeAsk<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    id: i64,
    view: i32,
    ask: i32,
    text: JString<'local>,
) {
    env.with_env(|env| {
        let text = text.try_to_string(env)?;
        host::input(
            handle(id),
            SurfaceInput::ReaderAsks {
                id: view,
                ask,
                text,
            },
        );
        Ok::<_, jni::errors::Error>(())
    })
    .resolve::<Quiet>();
}
