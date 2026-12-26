//! Automatic backups on Android: the folder and the conditions are `BackupFolder.java`'s, the
//! rest is `zalor_backend::backup::auto`.

use std::io;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use jni::objects::{JByteArray, JClass, JObject, JObjectArray, JString, JValue};
use jni::refs::Global;
use jni::{Env, EnvUnowned, JavaVM, jni_sig, jni_str};
use zalo_client::seal::SealedSecrets;
use zalo_client::session::SecretBackend;
use zalor_backend::backup::archive::Dirs;
use zalor_backend::backup::auto::{App, AutoBackup, Host, Work};
use zalor_ui::auto_backup::{AutoBackup as _, Request, set_auto_backup};
use zalor_ui::{AndroidApp, SharedModel, Waker};

static BACKUPS: OnceLock<AutoBackup> = OnceLock::new();
/// The newest activity's `BackupFolder`. It works without its activity (which it lets go of
/// when destroyed), so a backup runs with no window too.
static FOLDER: Mutex<Option<Held>> = Mutex::new(None);

#[derive(Clone)]
struct Held {
    vm: JavaVM,
    folder: Arc<Global<JObject<'static>>>,
}

/// Takes the new activity's folder.
#[expect(unsafe_code, reason = "android-activity hands out raw JNI pointers")]
pub(crate) fn attach(app: &AndroidApp) {
    let folder = crate::java::with_shown(
        "backups",
        "io/github/tnowad/zalor/BackupFolder",
        |env, folder| env.new_global_ref(folder),
    );
    if let Some(folder) = folder {
        // SAFETY: the VM pointer is the process's Java VM.
        let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
        *FOLDER.lock().unwrap_or_else(PoisonError::into_inner) = Some(Held {
            vm,
            folder: Arc::new(folder),
        });
    }
}

/// Starts the scheduled backups, which run while the process does.
pub(crate) fn install(app: &AndroidApp, model: &SharedModel, waker: &Waker) {
    let dirs = Dirs {
        data: zalo_client::session::data_dir().ok(),
        // Where the accounts' preferences are (notify/mod.rs).
        config: app.internal_data_path(),
    };
    // "Move to another device": asks before using a network that may cost money.
    if let Some(data) = dirs.data.clone() {
        let transfer = zalor_backend::transfer::Transfer::new(model.clone(), waker.clone(), data)
            .metered_by(move || Folder.unmetered_wifi() == Some(false));
        zalor_ui::move_api::set_mover(Arc::new(transfer));
    }
    let app_hooks = App::of(model.clone(), waker.clone());
    let backups = BACKUPS.get_or_init(|| AutoBackup::new(dirs, Arc::new(Folder), app_hooks));
    backups.follow();
    set_auto_backup(Arc::new(backups.clone()));
}

struct Folder;

impl Folder {
    #[expect(
        clippy::unused_self,
        reason = "the handle holds no activity of its own"
    )]
    fn call<T>(
        &self,
        call: impl FnOnce(&mut Env<'_>, &JObject<'_>) -> jni::errors::Result<T>,
    ) -> io::Result<T> {
        let held = FOLDER
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        held.and_then(|held| {
            held.vm
                .attach_current_thread(|env| {
                    let done = call(env, held.folder.as_ref());
                    if done.is_err() {
                        env.exception_clear();
                    }
                    done
                })
                .ok()
        })
        .ok_or_else(|| io::Error::other("the folder cannot be used"))
    }

    fn flag(&self, method: &'static jni::strings::JNIStr) -> Option<bool> {
        self.call(|env, folder| env.call_method(folder, method, jni_sig!("()Z"), &[])?.z())
            .ok()
    }
}

impl Host for Folder {
    fn list(&self, folder: &str) -> io::Result<Vec<String>> {
        self.call(|env, object| {
            let folder = env.new_string(folder)?;
            let names = env
                .call_method(
                    object,
                    jni_str!("list"),
                    jni_sig!((java.lang.String) -> java.lang.String[]),
                    &[JValue::Object(&folder)],
                )?
                .l()?;
            let names = env.cast_local::<JObjectArray<JString>>(names)?;
            let mut out = Vec::new();
            for i in 0..names.len(env)? {
                out.push(names.get_element(env, i)?.try_to_string(env)?);
            }
            Ok(out)
        })
    }

    fn read(&self, folder: &str, name: &str) -> io::Result<Vec<u8>> {
        self.call(|env, object| {
            let folder = env.new_string(folder)?;
            let name = env.new_string(name)?;
            let bytes = env
                .call_method(
                    object,
                    jni_str!("read"),
                    jni_sig!((java.lang.String, java.lang.String) -> [jbyte]),
                    &[JValue::Object(&folder), JValue::Object(&name)],
                )?
                .l()?;
            let bytes = env.cast_local::<JByteArray>(bytes)?;
            env.convert_byte_array(&bytes)
        })
    }

    fn write(&self, folder: &str, name: &str, bytes: &[u8]) -> io::Result<()> {
        let fitted = self.call(|env, object| {
            let folder = env.new_string(folder)?;
            let name = env.new_string(name)?;
            let bytes = env.byte_array_from_slice(bytes)?;
            env.call_method(
                object,
                jni_str!("write"),
                jni_sig!((java.lang.String, java.lang.String, [jbyte]) -> jboolean),
                &[
                    JValue::Object(&folder),
                    JValue::Object(&name),
                    JValue::Object(&bytes),
                ],
            )?
            .z()
        })?;
        fitted
            .then_some(())
            .ok_or_else(|| io::ErrorKind::StorageFull.into())
    }

    fn remove(&self, folder: &str, name: &str) -> io::Result<()> {
        self.call(|env, object| {
            let folder = env.new_string(folder)?;
            let name = env.new_string(name)?;
            env.call_method(
                object,
                jni_str!("remove"),
                jni_sig!((java.lang.String, java.lang.String) -> void),
                &[JValue::Object(&folder), JValue::Object(&name)],
            )?;
            Ok(())
        })
    }

    fn rename(&self, folder: &str, from: &str, to: &str) -> io::Result<()> {
        self.call(|env, object| {
            let folder = env.new_string(folder)?;
            let from = env.new_string(from)?;
            let to = env.new_string(to)?;
            env.call_method(
                object,
                jni_str!("rename"),
                jni_sig!((java.lang.String, java.lang.String, java.lang.String) -> void),
                &[
                    JValue::Object(&folder),
                    JValue::Object(&from),
                    JValue::Object(&to),
                ],
            )?;
            Ok(())
        })
    }

    /// The files sealed with the Android Keystore (vault.rs).
    fn secrets(&self) -> Option<Arc<dyn SecretBackend>> {
        match SealedSecrets::installed() {
            Ok(sealed) => sealed.map(|s| Arc::new(s) as _),
            Err(e) => {
                log::warn!("no sealed storage: {e}");
                None
            }
        }
    }

    fn choose_folder(&self) {
        let _ = self.call(|env, object| {
            env.call_method(object, jni_str!("choose"), jni_sig!("()V"), &[])?;
            Ok(())
        });
    }

    fn unmetered_wifi(&self) -> Option<bool> {
        self.flag(jni_str!("unmeteredWifi"))
    }

    fn charging(&self) -> Option<bool> {
        self.flag(jni_str!("charging"))
    }

    fn failed(&self) {
        crate::notify::backup_failed();
    }

    fn working(&self, work: Option<Work>) {
        crate::notify::backup_working(work);
    }
}

#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_BackupFolder_nativeFolder<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    tree: JString<'local>,
    name: JString<'local>,
) {
    env.with_env(|env| {
        let path = tree.try_to_string(env)?;
        let name = name.try_to_string(env)?;
        if let Some(backups) = BACKUPS.get() {
            backups.request(Request::Folder { path, name });
            zalor_ui::platform::wake();
        }
        Ok::<_, jni::errors::Error>(())
    })
    .resolve::<zalor_ui::jni_policy::Quiet>();
}
