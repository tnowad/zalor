//! The process has to end with its activity (src/ending.rs), checked without an Android SDK.

const ACTIVITY: &str =
    include_str!("../android/app/src/main/java/io/github/tnowad/zalor/ZalorActivity.java");
const ENDING: &str = include_str!("../src/ending.rs");

/// The glue's `onDestroy` blocks the main thread for good: ours must end the process first.
#[test]
fn destroy_ends_the_process_before_the_glue_runs() {
    let body = ACTIVITY
        .split_once("protected void onDestroy() {")
        .and_then(|(_, rest)| rest.split_once('}'))
        .map(|(body, _)| body)
        .expect("onDestroy");
    let ours = body.find("nativeDestroyed();").expect("nativeDestroyed()");
    assert!(ours < body.find("super.onDestroy();").expect("super"));
    assert!(ACTIVITY.contains("private static native void nativeDestroyed();"));
    assert!(ENDING.contains("fn Java_io_github_tnowad_zalor_ZalorActivity_nativeDestroyed<"));
}
