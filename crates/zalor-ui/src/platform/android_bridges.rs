//! The bridges to Android that live as long as the process, not as a window.
//!
//! A process may be started by a service and never have an activity (apps/zalor-android's
//! headless start), and a bridge that is missing then ignores what the model says: what an
//! earlier run published would not be withdrawn. So a bridge is installed from here, with the
//! application's context, and never from `launch_android` (platform/tests.rs checks that).

use std::path::Path;

use jni::Env;
use jni::objects::JObject;

/// Installs this crate's process-wide bridges. The app calls it once, before the model thread
/// starts. `context` is any `Context` of the app: a bridge keeps only its application context,
/// and takes the VM from `env`. `files` is `Context.getFilesDir()`.
pub fn install_process_bridges(env: &mut Env<'_>, context: &JObject<'_>, files: &Path) {
    // None yet. The file picker and call shortcuts (`android_phone`) go here.
    let _ = (env, context, files);
}
