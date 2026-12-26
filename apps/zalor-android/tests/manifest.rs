//! What the manifest and its resources must keep saying, checked without an Android SDK.

const MANIFEST: &str = include_str!("../android/app/src/main/AndroidManifest.xml");
const ACTIVITY: &str =
    include_str!("../android/app/src/main/java/io/github/tnowad/zalor/ZalorActivity.java");
const RULES: &str = include_str!("../android/app/src/main/res/xml/data_extraction_rules.xml");

#[test]
fn nothing_is_backed_up_or_transferred() {
    assert!(MANIFEST.contains(r#"android:allowBackup="false""#));
    // Android 11 and older.
    assert!(MANIFEST.contains(r#"android:fullBackupContent="false""#));
    // Android 12 and later, where allowBackup does not stop a device-to-device transfer.
    assert!(MANIFEST.contains(r#"android:dataExtractionRules="@xml/data_extraction_rules""#));
    assert!(!RULES.contains("<include"));
    for section in ["cloud-backup", "device-transfer"] {
        let rules = RULES
            .split_once(&format!("<{section}>"))
            .and_then(|(_, rest)| rest.split_once(&format!("</{section}>")))
            .map(|(inside, _)| inside)
            .expect(section);
        for domain in ["root", "file", "database", "sharedpref"] {
            for domain in [domain.to_owned(), format!("device_{domain}")] {
                let rule = format!(r#"<exclude domain="{domain}" path="." />"#);
                assert!(rules.contains(&rule), "{section}: {domain}");
            }
        }
        assert!(rules.contains(r#"<exclude domain="external" path="." />"#));
    }
}

/// A recreated activity restarts the process (the event loop cannot be made twice), which drops
/// the connection and a running call: the changes a phone makes by itself are all handled.
#[test]
fn configuration_changes_do_not_recreate_the_activity() {
    let handled = MANIFEST
        .split_once("android:configChanges=\"")
        .and_then(|(_, rest)| rest.split_once('"'))
        .map(|(list, _)| list.split('|').collect::<Vec<_>>())
        .expect("configChanges");
    for change in [
        "orientation",
        "screenSize",
        "smallestScreenSize",
        "screenLayout",
        "keyboard",
        "keyboardHidden",
        "navigation",
        "uiMode",
        "density",
        "fontScale",
        "fontWeightAdjustment",
        "locale",
        "layoutDirection",
        "grammaticalGender",
        "mcc",
        "mnc",
        "touchscreen",
        "colorMode",
    ] {
        assert!(handled.contains(&change), "{change}");
    }
}

/// From target 36 a screen of 600 dp and up ignores these: the app may not rely on one.
#[test]
fn no_screen_is_locked_to_a_shape() {
    for limit in [
        "screenOrientation",
        "resizeableActivity=\"false\"",
        "minAspectRatio",
        "maxAspectRatio",
        "PROPERTY_COMPAT_ALLOW_RESTRICTED_RESIZABILITY",
    ] {
        assert!(!MANIFEST.contains(limit), "{limit}");
    }
}

/// NativeActivity.onCreate replaces the manifest's soft input mode, so the activity sets it again
/// afterwards; without the hidden state the keyboard opens at launch.
#[test]
fn the_keyboard_stays_down_at_launch() {
    let created = ACTIVITY
        .split_once("super.onCreate(savedInstanceState);")
        .expect("onCreate")
        .1;
    let call = created
        .split_once("getWindow().setSoftInputMode(")
        .and_then(|(_, rest)| rest.split_once(';'))
        .expect("setSoftInputMode after super.onCreate")
        .0;
    assert!(call.contains("SOFT_INPUT_STATE_HIDDEN"));
    assert!(call.contains("SOFT_INPUT_ADJUST_RESIZE"));
}

/// Every component the manifest declares, with whether other apps can reach it: the launcher
/// activity, which also takes shares and Zalo links, and the service Telecom binds, which only
/// the system may (its permission is the system's alone).
#[test]
fn only_the_activity_is_exported() {
    // A checkout on Windows ends the lines with CR LF.
    let manifest = MANIFEST.replace("\r\n", "\n");
    let mut components = Vec::new();
    for kind in ["activity", "receiver", "provider", "service"] {
        for element in manifest.split(&format!("<{kind}\n")).skip(1) {
            let tag = element.split_once('>').expect("an element").0;
            let attribute = |name: &str| {
                let start = format!("android:{name}=\"");
                let (_, rest) = tag.split_once(&start).expect(name);
                rest.split_once('"').expect(name).0
            };
            components.push((kind, attribute("name"), attribute("exported") == "true"));
        }
    }
    components.sort_unstable();
    assert_eq!(
        components,
        [
            ("activity", ".BubbleActivity", false),
            ("activity", ".IncomingCallActivity", false),
            ("activity", ".ZalorActivity", true),
            ("provider", "androidx.core.content.FileProvider", false),
            ("receiver", ".ChatsWidget", false),
            ("receiver", ".DeviceCheck", false),
            ("receiver", ".NotificationActionReceiver", false),
            ("receiver", ".ReminderAlarms", false),
            ("service", ".CallService", false),
            ("service", ".DeliveryService", false),
            ("service", ".PlaybackService", false),
            ("service", ".ZalorConnectionService", true),
        ]
    );
    let telecom = manifest
        .split_once("android:name=\".ZalorConnectionService\"")
        .and_then(|(_, rest)| rest.split_once('>'))
        .map(|(tag, _)| tag)
        .expect("the connection service");
    assert!(telecom.contains("android.permission.BIND_TELECOM_CONNECTION_SERVICE"));
    // What a service falls back to when it has nothing to hold (Services.java).
    assert_eq!(MANIFEST.matches("|shortService\"").count(), 2);
}

/// The glue's `onDestroy` waits for the Rust side to close the window: it has to know before
/// that only the window goes (src/runtime.rs).
#[test]
fn the_rust_side_hears_of_the_destroy_before_the_glue_runs() {
    let body = ACTIVITY
        .split_once("protected void onDestroy() {")
        .and_then(|(_, rest)| rest.split_once('}'))
        .map(|(body, _)| body)
        .expect("onDestroy");
    let ours = body.find("nativeDestroying(").expect("nativeDestroying()");
    assert!(ours < body.find("super.onDestroy();").expect("super"));
}
