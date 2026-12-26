//! What the runtime takes from Android: a `Context` and the private directory. The activity's,
//! or with no activity the one a service made (`HeadlessHost.java`).

use std::path::PathBuf;
use std::sync::Arc;

use jni::objects::{JObject, JString};
use jni::refs::Global;
use jni::{Env, JavaVM, jni_sig, jni_str};
use zalor_ui::AndroidApp;

#[derive(Clone)]
pub(crate) enum Host {
    Window(AndroidApp),
    Service(Arc<Service>),
}

pub(crate) struct Service {
    vm: JavaVM,
    /// A `HeadlessHost`: a context over the application's, with the same holder methods as
    /// `ZalorActivity` for what needs no window.
    context: Global<JObject<'static>>,
    files: PathBuf,
    language: Option<String>,
}

impl Host {
    /// From the `HeadlessHost` Java handed over.
    pub(crate) fn service(env: &mut Env<'_>, context: &JObject<'_>) -> jni::errors::Result<Self> {
        let dir = env
            .call_method(
                context,
                jni_str!("filesPath"),
                jni_sig!(() -> java.lang.String),
                &[],
            )?
            .l()?;
        let dir = env.cast_local::<JString>(dir)?.try_to_string(env)?;
        let language = env
            .call_method(
                context,
                jni_str!("language"),
                jni_sig!(() -> java.lang.String),
                &[],
            )?
            .l()?;
        let language = env.cast_local::<JString>(language)?.try_to_string(env)?;
        Ok(Self::Service(Arc::new(Service {
            vm: env.get_java_vm()?,
            context: env.new_global_ref(context)?,
            files: PathBuf::from(dir),
            language: (!language.is_empty()).then_some(language),
        })))
    }

    #[expect(unsafe_code, reason = "android-activity hands out raw JNI pointers")]
    pub(crate) fn vm(&self) -> JavaVM {
        match self {
            // SAFETY: the VM pointer is the process's Java VM.
            Self::Window(app) => unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) },
            Self::Service(service) => service.vm.clone(),
        }
    }

    /// Runs `call` with the context, on this thread. A Java exception is cleared.
    #[expect(unsafe_code, reason = "android-activity hands out raw JNI pointers")]
    pub(crate) fn with_context<T>(
        &self,
        call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> jni::errors::Result<T>,
    ) -> jni::errors::Result<T> {
        self.vm().attach_current_thread(|env| {
            let done = match self {
                Self::Window(app) => {
                    // SAFETY: the activity is a global reference that outlives `android_main`;
                    // a `JObject` does not delete it.
                    let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr().cast()) };
                    call(env, &activity)
                }
                Self::Service(service) => call(env, service.context.as_ref()),
            };
            if done.is_err() {
                env.exception_clear();
            }
            done
        })
    }

    /// `Context.getFilesDir()`.
    pub(crate) fn files_dir(&self) -> Option<PathBuf> {
        match self {
            Self::Window(app) => app.internal_data_path(),
            Self::Service(service) => Some(service.files.clone()),
        }
    }

    pub(crate) fn language(&self) -> Option<String> {
        match self {
            Self::Window(app) => app.config().language(),
            Self::Service(service) => service.language.clone(),
        }
    }
}
