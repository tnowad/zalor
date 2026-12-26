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

const WINDOW: &str =
    include_str!("../android/app/src/main/java/io/github/tnowad/zalor/ChatWindowActivity.java");
const MANIFEST: &str = include_str!("../android/app/src/main/AndroidManifest.xml");

/// A chat window is opened by the app only, told ids only, and protected before anything of
/// the chat is drawn.
#[test]
fn a_chat_window_takes_ids_only_and_is_protected_first() {
    let entry = MANIFEST
        .split("android:name=\".ChatWindowActivity\"")
        .nth(1)
        .and_then(|rest| rest.split("/>").next())
        .expect("the manifest entry");
    assert!(entry.contains("android:exported=\"false\""), "{entry}");
    assert_eq!(WINDOW.matches(".putExtra(").count(), 2);
    assert!(WINDOW.contains("putExtra(Notify.EXTRA_CONV, conv)"));
    assert!(WINDOW.contains("putExtra(Notify.EXTRA_ACCOUNT, account)"));
    let create = WINDOW
        .split("void onCreate(")
        .nth(1)
        .and_then(|rest| rest.split("@Override").next())
        .expect("onCreate");
    let protect = create.find("protect()").expect("protected");
    assert!(protect < create.find("super.onCreate").expect("super"));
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

/// A window is not recreated for anything the app's own activity is not recreated for.
#[test]
fn a_chat_window_keeps_through_the_changes_the_app_keeps_through() {
    let changes = |name: &str| {
        MANIFEST
            .split(&format!("android:name=\"{name}\""))
            .nth(1)
            .and_then(|rest| rest.split("android:configChanges=\"").nth(1))
            .and_then(|rest| rest.split('"').next())
            .expect("configChanges")
    };
    assert_eq!(changes(".ChatWindowActivity"), changes(".ZalorActivity"));
}
