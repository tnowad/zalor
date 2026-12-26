//! Saving a picture to the phone's gallery through `MediaStore`, for the login QR code: the
//! official Zalo app on the same phone cannot scan the screen it is on, but it may read a picture.
//!
//! Android 10 (API 29) and later let an app add its own pictures without any permission. Older
//! versions would need the storage permission, which this app does not ask for.

use std::time::{SystemTime, UNIX_EPOCH};

use jni::objects::{JObject, JValue};
use jni::{Env, JavaVM, jni_sig, jni_str};

/// The first API level with `MediaStore`'s `relative_path` and permission-free inserts.
const API_SCOPED_STORAGE: i32 = 29;

/// Writes `png` to `Pictures/zalor`.
#[expect(
    unsafe_code,
    reason = "the Java VM and the activity come as raw pointers"
)]
pub(crate) fn save_png(png: &[u8]) -> Result<(), String> {
    let app = crate::runtime::current_app().ok_or("no window")?;
    // SAFETY: the VM pointer is the process's Java VM.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    vm.attach_current_thread(|env| -> Result<(), Error> {
        // SAFETY: the activity is a global reference that `app` holds; a `JObject` does not
        // delete it.
        let activity = unsafe { JObject::from_raw(env, app.activity_as_ptr().cast()) };
        let saved = insert(env, &activity, png);
        if saved.is_err() {
            env.exception_clear();
        }
        saved
    })
    .map_err(|e| e.to_string())
}

#[derive(Debug)]
enum Error {
    Java(jni::errors::Error),
    TooOld,
    NotAdded,
}

impl From<jni::errors::Error> for Error {
    fn from(e: jni::errors::Error) -> Self {
        Self::Java(e)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Java(e) => write!(f, "{e}"),
            Self::TooOld => f.write_str("saving to the gallery needs Android 10 or later"),
            Self::NotAdded => f.write_str("the gallery did not accept the picture"),
        }
    }
}

fn insert(env: &mut Env<'_>, activity: &JObject<'_>, png: &[u8]) -> Result<(), Error> {
    let sdk = env
        .get_static_field(
            jni_str!("android/os/Build$VERSION"),
            jni_str!("SDK_INT"),
            jni_sig!(jint),
        )?
        .i()?;
    if sdk < API_SCOPED_STORAGE {
        return Err(Error::TooOld);
    }
    let values = env.new_object(
        jni_str!("android/content/ContentValues"),
        jni_sig!(() -> void),
        &[],
    )?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    for (key, value) in [
        ("_display_name", format!("zalor-login-qr-{stamp}.png")),
        ("mime_type", "image/png".to_owned()),
        ("relative_path", "Pictures/zalor".to_owned()),
    ] {
        let key = env.new_string(key)?;
        let value = env.new_string(value)?;
        env.call_method(
            &values,
            jni_str!("put"),
            jni_sig!((java.lang.String, java.lang.String) -> void),
            &[JValue::Object(&key), JValue::Object(&value)],
        )?;
    }
    let resolver = env
        .call_method(
            activity,
            jni_str!("getContentResolver"),
            jni_sig!(() -> android.content.ContentResolver),
            &[],
        )?
        .l()?;
    let collection = env
        .get_static_field(
            jni_str!("android/provider/MediaStore$Images$Media"),
            jni_str!("EXTERNAL_CONTENT_URI"),
            jni_sig!(android.net.Uri),
        )?
        .l()?;
    let uri = env
        .call_method(
            &resolver,
            jni_str!("insert"),
            jni_sig!((android.net.Uri, android.content.ContentValues) -> android.net.Uri),
            &[JValue::Object(&collection), JValue::Object(&values)],
        )?
        .l()?;
    if uri.is_null() {
        return Err(Error::NotAdded);
    }
    let stream = env
        .call_method(
            &resolver,
            jni_str!("openOutputStream"),
            jni_sig!((android.net.Uri) -> java.io.OutputStream),
            &[JValue::Object(&uri)],
        )?
        .l()?;
    if stream.is_null() {
        return Err(Error::NotAdded);
    }
    let bytes = env.byte_array_from_slice(png)?;
    env.call_method(
        &stream,
        jni_str!("write"),
        jni_sig!(([jbyte]) -> void),
        &[JValue::Object(&bytes)],
    )?;
    env.call_method(&stream, jni_str!("close"), jni_sig!(() -> void), &[])?;
    Ok(())
}
