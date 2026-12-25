//! The Android Keystore as `zalo-client`'s [`Sealer`]: the calls go to `Vault.java`.

use std::sync::{Arc, OnceLock};

use jni::objects::{JByteArray, JObject, JValue};
use jni::refs::Global;
use jni::{Env, JavaVM, jni_sig, jni_str};
use zalo_client::seal::{SealError, Sealer, decode_reply};
use zalor_ui::AndroidApp;

struct Keystore {
    vm: JavaVM,
    vault: Global<JObject<'static>>,
}

static KEPT: OnceLock<Arc<Keystore>> = OnceLock::new();

/// Seals a few bytes and opens them again, for "Check this device". `None` with no key store.
pub(crate) fn round_trip() -> Option<bool> {
    const CONTEXT: &str = "device-check";
    const PLAIN: &[u8] = b"zalor";
    let keystore = KEPT.get()?;
    let opened = keystore
        .seal(CONTEXT, PLAIN)
        .and_then(|sealed| keystore.open(CONTEXT, &sealed));
    Some(opened.is_ok_and(|opened| opened == PLAIN))
}

/// Makes the secrets on disk sealed. Call before anything reads them.
#[expect(unsafe_code, reason = "android-activity hands out raw JNI pointers")]
pub(crate) fn install(app: &AndroidApp) -> Result<(), String> {
    // SAFETY: the VM pointer is the process's Java VM.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    let vault = vm
        .attach_current_thread(|env| -> Result<_, jni::errors::Error> {
            // SAFETY: the activity is a global reference that outlives `android_main`; a
            // `JObject` does not delete it.
            let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr().cast()) };
            let vault = env
                .call_method(
                    &activity,
                    jni_str!("vault"),
                    jni_sig!(() -> io.github.tnowad.zalor.Vault),
                    &[],
                )
                .and_then(jni::objects::JValueOwned::l)
                .and_then(|vault| env.new_global_ref(vault));
            if vault.is_err() {
                env.exception_clear();
            }
            vault
        })
        .map_err(|e| e.to_string())?;
    let keystore = Arc::new(Keystore { vm, vault });
    let _ = KEPT.set(keystore.clone());
    zalo_client::seal::install(keystore);
    Ok(())
}

impl Keystore {
    /// `Vault.<seal or open>(context, data)`.
    fn call(&self, seal: bool, context: &str, data: &[u8]) -> Result<Vec<u8>, SealError> {
        let method = if seal {
            jni_str!("seal")
        } else {
            jni_str!("open")
        };
        let reply = self
            .vm
            .attach_current_thread(|env: &mut Env<'_>| -> Result<_, jni::errors::Error> {
                let done = (|| {
                    let context = env.byte_array_from_slice(context.as_bytes())?;
                    let data = env.byte_array_from_slice(data)?;
                    let reply = env
                        .call_method(
                            self.vault.as_ref(),
                            method,
                            jni_sig!(([jbyte], [jbyte]) -> [jbyte]),
                            &[JValue::Object(&context), JValue::Object(&data)],
                        )?
                        .l()?;
                    let reply = env.cast_local::<JByteArray>(reply)?;
                    env.convert_byte_array(&reply)
                })();
                if done.is_err() {
                    env.exception_clear();
                }
                done
            })
            .map_err(|_| SealError::Unavailable("the call to the key store failed".into()))?;
        decode_reply(&reply)
    }
}

impl Sealer for Keystore {
    fn seal(&self, context: &str, plain: &[u8]) -> Result<Vec<u8>, SealError> {
        self.call(true, context, plain)
    }

    fn open(&self, context: &str, sealed: &[u8]) -> Result<Vec<u8>, SealError> {
        self.call(false, context, sealed)
    }
}
