//! The JNI side of [`crate::a11y_bridge`] and [`crate::pointer`]: `InputLayer.java`'s reports
//! come in on the activity's UI thread, and the views go back through `ZalorActivity`.

use std::sync::{Mutex, PoisonError};

use eframe::egui;
use jni::objects::{JClass, JObject, JString, JValue};
use jni::refs::Global;
use jni::{Env, EnvUnowned, JavaVM, jni_sig, jni_str};
use winit::platform::android::activity::AndroidApp;

use crate::a11y_bridge::{Ask, Bridge, Change, Snapshot};
use crate::pointer::{Pointers, Raw, kind};

/// More than this waiting, with no frame drawn to take it, is stale.
const MOST_WAITING: usize = 512;

enum From {
    Ask(i32, Ask, String),
    Pointer(Raw),
}

struct Inbox {
    waiting: Vec<From>,
    /// Whether a screen reader is there; `None` until the layer said.
    reader: Option<bool>,
}

static INBOX: Mutex<Inbox> = Mutex::new(Inbox {
    waiting: Vec::new(),
    reader: None,
});

fn inbox() -> std::sync::MutexGuard<'static, Inbox> {
    INBOX.lock().unwrap_or_else(PoisonError::into_inner)
}

fn deliver(from: From) {
    let mut inbox = inbox();
    if inbox.waiting.len() >= MOST_WAITING {
        inbox.waiting.clear();
    }
    inbox.waiting.push(from);
    drop(inbox);
    crate::platform::wake();
}

/// A stylus's pointer, which comes through winit's handler and not the layer (`desktop_mode`).
pub(crate) fn pointer(raw: Raw) {
    deliver(From::Pointer(raw));
}

/// Drops hovering that no frame has taken: a touch that just began would come before it.
pub(crate) fn drop_hover() {
    inbox().waiting.retain(|from| {
        !matches!(from, From::Pointer(raw)
            if matches!(raw.kind, kind::MOUSE_MOVE | kind::MOUSE_GONE))
    });
}

/// What the UI thread keeps between frames.
#[derive(Default)]
pub(crate) struct State {
    bridge: Bridge,
    pointers: Pointers,
    reading: bool,
}

impl State {
    /// Before a pass: turns the tree on or off, and adds what the layer reported.
    pub fn before_frame(&mut self, ctx: &egui::Context, events: &mut Vec<egui::Event>) {
        let (waiting, reader) = {
            let mut inbox = inbox();
            (std::mem::take(&mut inbox.waiting), inbox.reader.take())
        };
        if let Some(on) = reader {
            if on {
                ctx.enable_accesskit();
            } else {
                ctx.disable_accesskit();
            }
            // Java may have dropped its list meanwhile.
            self.bridge.forget();
            self.reading = on;
            ctx.request_repaint();
        }
        let ppp = ctx.pixels_per_point();
        for from in waiting {
            match from {
                From::Ask(id, ask, text) => events.extend(self.bridge.ask(id, ask, &text, ppp)),
                From::Pointer(raw) => self.pointers.push(raw, ppp, events),
            }
        }
    }

    /// After a pass: sends the views that changed.
    pub fn after_frame(&mut self, app: &AndroidApp, output: &egui::PlatformOutput) {
        if !self.reading {
            return;
        }
        let Some(update) = &output.accesskit_update else {
            return;
        };
        let Change { snapshot, announce } = self.bridge.update(update);
        if snapshot.is_some() || !announce.is_empty() {
            send(app, snapshot.as_ref(), &announce);
        }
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

#[expect(unsafe_code, reason = "android-activity hands out raw JNI pointers")]
fn send(app: &AndroidApp, snapshot: Option<&Snapshot>, announce: &[String]) {
    // Safety: both pointers come from android-activity, which keeps them (the activity as a
    // global reference) for as long as `app` lives.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    let done = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
        let raw: jni::sys::jobject = app.activity_as_ptr().cast();
        // Safety: as above.
        let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&raw)? };
        env.with_local_frame(16, |env| -> jni::errors::Result<()> {
            if let Some(snapshot) = snapshot {
                let mut ints = Vec::with_capacity(snapshot.nodes.len() * 10);
                let mut words = Vec::with_capacity(snapshot.nodes.len() * 3);
                for n in &snapshot.nodes {
                    ints.extend([n.id, n.parent, n.role, n.flags]);
                    ints.extend(n.bounds);
                    ints.extend(n.selection);
                    words.extend([n.name.as_str(), n.text.as_str(), n.hint.as_str()]);
                }
                let array = env.new_int_array(ints.len())?;
                array.set_region(env, 0, &ints)?;
                let words = strings(env, &words)?;
                env.call_method(
                    activity.as_ref(),
                    jni_str!("a11yUpdate"),
                    jni_sig!("([I[Ljava/lang/String;I)V"),
                    &[
                        JValue::Object(&array),
                        JValue::Object(&words),
                        JValue::Int(snapshot.focus),
                    ],
                )?;
            }
            if !announce.is_empty() {
                let said: Vec<&str> = announce.iter().map(String::as_str).collect();
                let said = strings(env, &said)?;
                env.call_method(
                    activity.as_ref(),
                    jni_str!("a11yAnnounce"),
                    jni_sig!("([Ljava/lang/String;)V"),
                    &[JValue::Object(&said)],
                )?;
            }
            Ok(())
        })
    });
    if done.is_err() {
        // The details could quote what is on screen.
        log::warn!("cannot tell the screen reader");
    }
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_InputLayer_nativeReader<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    on: bool,
) {
    inbox().reader = Some(on);
    crate::platform::wake();
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_InputLayer_nativeAsk<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    id: i32,
    ask: i32,
    text: JString<'local>,
) {
    env.with_env(|env| {
        if let Some(ask) = Ask::from_code(ask) {
            deliver(From::Ask(id, ask, text.try_to_string(env)?));
        }
        Ok::<_, jni::errors::Error>(())
    })
    .resolve::<crate::jni_policy::Quiet>();
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_InputLayer_nativePointer<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    kind: i32,
    x: f32,
    y: f32,
    id: i32,
    dx: f32,
    dy: f32,
    modifiers: i32,
) {
    deliver(From::Pointer(Raw {
        kind,
        x,
        y,
        id,
        dx,
        dy,
        modifiers,
    }));
}
