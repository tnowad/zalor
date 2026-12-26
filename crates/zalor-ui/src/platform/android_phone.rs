//! [`crate::shell::phone`]'s bridge to `ZalorDocuments.java` and `PhoneContacts.java`.

use std::sync::Arc;

use jni::objects::{JClass, JObject, JString, JValue};
use jni::refs::Global;
use jni::{Env, EnvUnowned, JavaVM, jni_sig, jni_str};
use winit::platform::android::activity::AndroidApp;

use crate::shell::phone::Bridge;

const DOCUMENTS: &str = "io.github.tnowad.zalor.ZalorDocuments";
const CONTACTS: &str = "io.github.tnowad.zalor.PhoneContacts";

/// Wires [`crate::shell::phone`] to the phone. The bridge outlives the activity (the process may
/// go on without one, or make another), so it takes the application's context here and keeps
/// nothing of the activity: every call it makes needs a context, not a screen.
pub(crate) fn install(app: &AndroidApp) {
    let Some(files) = app.internal_data_path() else {
        return;
    };
    let Some(phone) = Android::new(app) else {
        log::warn!("the phone's own apps are unavailable");
        return;
    };
    crate::shell::phone::install(Arc::new(phone), &files);
}

#[derive(Clone)]
struct Android {
    vm: JavaVM,
    /// The application's context.
    context: Arc<Global<JObject<'static>>>,
}

impl Android {
    #[expect(unsafe_code, reason = "android-activity hands out raw JNI pointers")]
    fn new(app: &AndroidApp) -> Option<Self> {
        // Safety: the VM pointer is the process's Java VM.
        let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
        let context = vm
            .attach_current_thread(|env| -> jni::errors::Result<_> {
                let raw: jni::sys::jobject = app.activity_as_ptr().cast();
                // Safety: the activity is a global reference while `android_main` runs, which
                // it does here; a cast does not delete it.
                let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&raw)? };
                let context = env
                    .call_method(
                        activity.as_ref(),
                        jni_str!("getApplicationContext"),
                        jni_sig!(() -> android.content.Context),
                        &[],
                    )?
                    .l()?;
                env.new_global_ref(context)
            })
            .ok()?;
        Some(Self {
            vm,
            context: Arc::new(context),
        })
    }

    /// Runs `call` with the application's context and its class `name`. False if it failed; the
    /// details, which may quote a name, are not logged.
    fn with_class(
        &self,
        name: &str,
        call: impl FnOnce(&mut Env<'_>, &JObject<'_>, &JClass<'_>) -> jni::errors::Result<bool>,
    ) -> bool {
        let done = self
            .vm
            .attach_current_thread(|env| -> jni::errors::Result<bool> {
                let context: &JObject<'_> = self.context.as_ref();
                // `FindClass` on a thread attached from Rust sees only the system's classes.
                let loader = env
                    .call_method(
                        context,
                        jni_str!("getClassLoader"),
                        jni_sig!(() -> java.lang.ClassLoader),
                        &[],
                    )?
                    .l()?;
                let name = env.new_string(name)?;
                let class = env
                    .call_method(
                        &loader,
                        jni_str!("loadClass"),
                        jni_sig!((java.lang.String) -> java.lang.Class),
                        &[JValue::Object(&name)],
                    )?
                    .l()?;
                let class = env.cast_local::<JClass>(class)?;
                let done = call(env, context, &class);
                if done.is_err() {
                    env.exception_clear();
                }
                done
            });
        done.unwrap_or_else(|_| {
            log::warn!("a phone action failed");
            false
        })
    }

    /// Off the calling thread, which may hold the model.
    fn later(&self, work: impl FnOnce(&Self) + Send + 'static) {
        let this = self.clone();
        let spawned = std::thread::Builder::new()
            .name("zalor-phone".into())
            .spawn(move || work(&this));
        if spawned.is_err() {
            log::warn!("cannot tell the phone");
        }
    }
}

fn strings<'local>(
    env: &mut Env<'local>,
    values: &[String],
) -> jni::errors::Result<jni::objects::JObjectArray<'local, JString<'local>>> {
    let array = jni::objects::JObjectArray::<JString>::new(env, values.len(), JString::null())?;
    for (i, value) in values.iter().enumerate() {
        let value = env.new_string(value)?;
        array.set_element(env, i, &value)?;
    }
    Ok(array)
}

impl Bridge for Android {
    fn documents(&self, on: bool, revoke: Vec<String>) {
        // Order matters: an "off" must not be overtaken by an earlier "on".
        self.with_class(DOCUMENTS, |env, context, class| {
            let revoke = strings(env, &revoke)?;
            env.call_static_method(
                class,
                jni_str!("apply"),
                jni_sig!("(Landroid/content/Context;Z[Ljava/lang/String;)V"),
                &[
                    JValue::Object(context),
                    JValue::Bool(on),
                    JValue::Object(&revoke),
                ],
            )?;
            Ok(true)
        });
    }

    fn unname_calls(&self, keep: Option<&str>, hidden: &[String]) {
        let keep = keep.map(str::to_owned);
        let hidden = hidden.to_vec();
        self.later(move |this| {
            this.with_class(CONTACTS, |env, context, class| {
                let keep = match &keep {
                    Some(keep) => JObject::from(env.new_string(keep)?),
                    None => JObject::null(),
                };
                let hidden = strings(env, &hidden)?;
                env.call_static_method(
                    class,
                    jni_str!("unname"),
                    jni_sig!("(Landroid/content/Context;Ljava/lang/String;[Ljava/lang/String;)V"),
                    &[
                        JValue::Object(context),
                        JValue::Object(&keep),
                        JValue::Object(&hidden),
                    ],
                )?;
                Ok(true)
            });
        });
    }

    fn pin_call(&self, account: &str, conv: &str, name: &str) -> bool {
        self.with_class(CONTACTS, |env, context, class| {
            let account = env.new_string(account)?;
            let conv = env.new_string(conv)?;
            let name = env.new_string(name)?;
            env.call_static_method(
                class,
                jni_str!("pinCall"),
                jni_sig!(
                    "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Z"
                ),
                &[
                    JValue::Object(context),
                    JValue::Object(&account),
                    JValue::Object(&conv),
                    JValue::Object(&name),
                ],
            )?
            .z()
        })
    }

    fn add_contact(&self, name: &str, phone: &str) -> bool {
        self.with_class(CONTACTS, |env, context, class| {
            let name = env.new_string(name)?;
            let phone = env.new_string(phone)?;
            env.call_static_method(
                class,
                jni_str!("add"),
                jni_sig!("(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;)Z"),
                &[
                    JValue::Object(context),
                    JValue::Object(&name),
                    JValue::Object(&phone),
                ],
            )?
            .z()
        })
    }

    fn pick_contact(&self) -> bool {
        self.with_class(CONTACTS, |env, context, class| {
            env.call_static_method(
                class,
                jni_str!("pick"),
                jni_sig!("(Landroid/content/Context;)Z"),
                &[JValue::Object(context)],
            )?
            .z()
        })
    }
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_PhoneContacts_nativePicked<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    name: JString<'local>,
    number: JString<'local>,
) {
    env.with_env(|env| {
        let name = name.try_to_string(env)?;
        let number = number.try_to_string(env)?;
        crate::shell::phone::picked(name, number);
        crate::platform::wake();
        Ok::<_, jni::errors::Error>(())
    })
    .resolve::<crate::jni_policy::Quiet>();
}
