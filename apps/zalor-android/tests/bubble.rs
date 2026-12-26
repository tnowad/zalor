//! Rules of `BubbleActivity` that only a phone could run, held in its source.

const BUBBLE: &str =
    include_str!("../android/app/src/main/java/io/github/tnowad/zalor/BubbleActivity.java");
const PLATFORM: &str = include_str!("../src/platform.rs");

/// A bubble that closes in the background must not take the front one's pickers away: it names
/// its own, and only those are let go.
#[test]
fn a_bubble_hands_back_only_its_own_pickers() {
    assert!(!BUBBLE.contains("nativeFront(null"));
    assert!(BUBBLE.contains("nativeFront(files, false)"));
    let front = PLATFORM
        .split("BubbleActivity_nativeFront")
        .nth(1)
        .and_then(|rest| rest.split("\nimpl Android").next())
        .expect("nativeFront");
    assert!(front.contains("is_same_object"), "{front}");
}

#[test]
fn a_bubble_passes_on_that_memory_is_short() {
    let trim = BUBBLE
        .split("void onTrimMemory(int level)")
        .nth(1)
        .and_then(|rest| rest.split("@Override").next())
        .expect("onTrimMemory");
    assert!(trim.contains("TRIM_MEMORY_RUNNING_LOW"), "{trim}");
    assert!(trim.contains("chat.trim()"), "{trim}");
}

/// With its process gone a bubble hands the chat to the app with its account, never by the id
/// alone, which another account may have too.
#[test]
fn a_bubble_without_its_process_opens_the_chat_of_its_account_only() {
    let activity =
        include_str!("../android/app/src/main/java/io/github/tnowad/zalor/BubbleActivity.java");
    assert!(activity.contains("ZalorSurfaceView.openInApp(account, conv)"));
    assert!(!activity.contains("Notify.openChat(this, conv));\n            finish"));
}

/// Headphones pulled out of a bubble or a chat head stop its sound: the speaker does not take
/// over. It is listened for exactly as long as the audio focus is held.
#[test]
fn a_surface_that_sounds_pauses_when_headphones_are_pulled_out() {
    let view =
        include_str!("../android/app/src/main/java/io/github/tnowad/zalor/ZalorSurfaceView.java");
    let body = |start: &str| {
        let (_, rest) = view.split_once(start).expect(start);
        rest.split_once("\n    }").expect("the end").0
    };
    assert!(body("BroadcastReceiver noisy = ").contains("nativeSilence(handle)"));
    let take = body("private void takeSound() {");
    assert!(take.contains("ACTION_AUDIO_BECOMING_NOISY"), "{take}");
    assert!(take.contains("registerReceiver(noisy"), "{take}");
    assert!(take.contains("!attached"), "{take}");
    let leave = body("private void leaveSound() {");
    assert!(leave.contains("unregisterReceiver(noisy)"), "{leave}");
}
