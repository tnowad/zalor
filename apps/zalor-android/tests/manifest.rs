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

/// The one other exported component is a way into the app's files: only the system's picker may
/// call it, and it is off until the user turns it on.
#[test]
fn the_document_provider_is_off_and_the_systems_alone() {
    let tag = MANIFEST
        .split_once("android:name=\".ZalorDocuments\"")
        .and_then(|(_, rest)| rest.split_once('>'))
        .expect("the provider")
        .0;
    for needed in [
        r#"android:enabled="false""#,
        r#"android:exported="true""#,
        r#"android:grantUriPermissions="true""#,
        r#"android:permission="android.permission.MANAGE_DOCUMENTS""#,
    ] {
        assert!(tag.contains(needed), "{needed}");
    }
    // Contacts are reached through the system's screens, which need no permission.
    assert!(!MANIFEST.contains("_CONTACTS\""));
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
/// activity, which also takes shares and Zalo links; the widget's chat picker, which the
/// launcher starts; the two tiles, which only the system can bind; the service Telecom binds,
/// which only the system may; and the document provider, for the system's file picker.
#[test]
fn only_these_components_are_exported() {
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
            ("activity", ".ChatWidgetConfigure", true),
            ("activity", ".ChatWindowActivity", false),
            ("activity", ".HeadTrampolineActivity", false),
            ("activity", ".IncomingCallActivity", false),
            ("activity", ".PhoneContacts", false),
            ("activity", ".ZalorActivity", true),
            // For the system's file picker alone (MANAGE_DOCUMENTS, checked below).
            ("provider", ".ZalorDocuments", true),
            ("provider", "androidx.core.content.FileProvider", false),
            ("receiver", ".BootReceiver", false),
            ("receiver", ".ChatWidget", false),
            ("receiver", ".ChatsWidget", false),
            ("receiver", ".DeviceCheck", false),
            ("receiver", ".NotificationActionReceiver", false),
            ("receiver", ".ReminderAlarms", false),
            ("service", ".CallService", false),
            ("service", ".ChatsWidgetService", false),
            ("service", ".DeliveryService", false),
            ("service", ".MuteTile", true),
            ("service", ".PlaybackService", false),
            ("service", ".StatusTile", true),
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

#[test]
fn what_the_system_binds_is_guarded_by_its_permission() {
    let manifest = MANIFEST.replace("\r\n", "\n");
    for (name, permission) in [
        (".MuteTile", "BIND_QUICK_SETTINGS_TILE"),
        (".StatusTile", "BIND_QUICK_SETTINGS_TILE"),
        (".ChatsWidgetService", "BIND_REMOTEVIEWS"),
    ] {
        let element = manifest
            .split("<service\n")
            .find(|e| e.contains(&format!("android:name=\"{name}\"")))
            .expect(name);
        let tag = element.split_once('>').expect("an element").0;
        let guarded = format!("android:permission=\"android.permission.{permission}\"");
        assert!(tag.contains(&guarded), "{name}");
    }
}

/// The process may exit as soon as a sign-out is handled: what takes names off the home screen
/// is on disk before that, and whose they were is noted only once they are gone.
#[test]
fn what_clears_the_home_screen_is_written_at_once() {
    let java =
        include_str!("../android/app/src/main/java/io/github/tnowad/zalor/HomeSurfaces.java");
    let home = java
        .split_once("public synchronized boolean home(String json)")
        .and_then(|(_, rest)| rest.split_once("private boolean recent("))
        .map(|(inside, _)| inside)
        .expect("HomeSurfaces.home");
    assert!(!home.contains(".apply()"));
    let data = home.find("editor.commit()").expect("the data");
    let owner = home
        .find(r#"putString("home_account""#)
        .expect("the account");
    assert!(data < home.find("Shortcuts.clear").expect("clear") && data < owner);
    assert!(home.find("placed(data)").expect("placed") < owner);
}

/// An activity or a headless start may be first to make `Notify`: what follows the activities is
/// registered where it is made, so once in either case, and never taken back.
#[test]
fn the_activities_are_followed_whichever_start_comes_first() {
    let java = include_str!("../android/app/src/main/java/io/github/tnowad/zalor/Notify.java")
        .replace("\r\n", "\n");
    assert_eq!(
        java.matches("registerActivityLifecycleCallbacks(").count(),
        1
    );
    assert!(!java.contains("unregisterActivityLifecycleCallbacks("));
    let constructor = java
        .split_once("private Notify(Context context) {")
        .and_then(|(_, rest)| rest.split_once("\n    }"))
        .map(|(body, _)| body)
        .expect("the constructor");
    assert!(constructor.contains("registerActivityLifecycleCallbacks(this)"));
    for start in [
        "static synchronized void attach(Activity activity",
        "static synchronized void attachWithoutActivity(",
    ] {
        let body = java
            .split_once(start)
            .and_then(|(_, rest)| rest.split_once("\n    }"))
            .map(|(body, _)| body)
            .expect(start);
        assert!(body.contains("instance = new Notify("), "{start}");
    }
}

/// The system refuses to remove a manifest shortcut, also a pinned one ("New message"), and one
/// refusal would keep every chat in the call.
#[test]
fn a_sign_out_removes_no_manifest_shortcut() {
    let java = include_str!("../android/app/src/main/java/io/github/tnowad/zalor/Shortcuts.java");
    let kept = java
        .split_once("private static void removeKept(")
        .map(|(_, rest)| rest)
        .expect("Shortcuts.removeKept");
    let skip = kept.find("!shortcut.isDeclaredInManifest()").expect("skip");
    assert!(skip < kept.find("removeLongLivedShortcuts(ids)").expect("remove"));
}

/// The first widget kept chat names in preferences nothing reads any more: an upgrade drops them.
#[test]
fn the_first_widgets_names_are_deleted() {
    let java =
        include_str!("../android/app/src/main/java/io/github/tnowad/zalor/HomeSurfaces.java");
    let attach = java
        .split_once("void attach() {")
        .and_then(|(_, rest)| rest.split_once('}'))
        .map(|(body, _)| body)
        .expect("HomeSurfaces.attach");
    assert!(attach.contains(r#"deleteSharedPreferences("widget")"#));
}

/// Telecom shows the name on car kits and watches: it gets one only where the ringing
/// notification would, whether the call rings or already runs.
#[test]
fn the_system_is_told_a_name_only_where_it_may_be_shown() {
    let java = include_str!("../android/app/src/main/java/io/github/tnowad/zalor/CallNotify.java");
    for told in ["CallTelecom.ringing(", "CallTelecom.running("] {
        let (_, rest) = java.split_once(told).expect(told);
        let call = rest.split_once(';').expect("a statement").0;
        assert!(call.contains(r#"named(false) ? name : "Zalo""#), "{told}");
    }
}

/// The system refuses to change pinned shortcuts too often: a refusal is not taken for done.
#[test]
fn a_refused_shortcut_change_is_not_taken_for_done() {
    let java = include_str!("../android/app/src/main/java/io/github/tnowad/zalor/Shortcuts.java");
    assert!(java.contains("return shortcuts.isEmpty() || manager.updateShortcuts(shortcuts);"));
    assert!(java.contains("static boolean unname("));
    let home =
        include_str!("../android/app/src/main/java/io/github/tnowad/zalor/HomeSurfaces.java");
    assert!(home.contains("if (done && !account.equals(before))"));
}

/// Chats are taken off by several clean-ups; one that fails never keeps the others from running.
#[test]
fn a_failed_clean_up_step_does_not_stop_the_others() {
    // A Windows checkout ends the lines with CR LF.
    let notify = include_str!("../android/app/src/main/java/io/github/tnowad/zalor/Notify.java")
        .replace("\r\n", "\n");
    for method in [
        "public void gone(String conv) {",
        "public void emptied(String conv) {",
        "public void cancelAll() {",
        "void forgetChats() {",
        "void forgetConversations() {",
    ] {
        let (_, rest) = notify.split_once(method).expect(method);
        let body = rest.split_once("\n    }\n").expect("the end").0;
        assert!(body.contains("HomeSurfaces.cleanUp("), "{method}");
    }
    for method in ["public void cancelAll() {", "void forgetChats() {"] {
        let (_, rest) = notify.split_once(method).expect(method);
        let body = rest.split_once("\n    }\n").expect("the end").0;
        assert!(body.contains("BubbleActivity::closeAll"), "{method}");
    }
    for (method, step) in [
        (
            "public void gone(String conv) {",
            "() -> ChatHeads.remove(conv)",
        ),
        ("void forgetChats() {", "ChatHeads::removeAll"),
    ] {
        let (_, rest) = notify.split_once(method).expect(method);
        let body = rest.split_once("\n    }\n").expect("the end").0;
        assert!(body.contains(step), "{method}");
    }
    let documents =
        include_str!("../android/app/src/main/java/io/github/tnowad/zalor/ZalorDocuments.java")
            .replace("\r\n", "\n");
    let (_, apply) = documents.split_once("void apply(").expect("apply");
    let apply = apply.split_once("\n    }\n").expect("the end").0;
    assert_eq!(apply.matches("HomeSurfaces.cleanUp(").count(), 3);
}

/// With no activity `HeadlessHost` hands out the `ChatViews`, and the chat heads are attached:
/// Android may bring a window back by itself, and a message may want a head.
#[test]
fn a_headless_start_has_the_chat_windows_and_heads() {
    let host =
        include_str!("../android/app/src/main/java/io/github/tnowad/zalor/HeadlessHost.java");
    assert!(host.contains("public ChatViews chatViews()"));
    let runtime = include_str!("../src/runtime.rs");
    assert!(runtime.contains("chat_windows::install_without_activity("));
    let java = include_str!("../android/app/src/main/java/io/github/tnowad/zalor/Notify.java")
        .replace("\r\n", "\n");
    let body = java
        .split_once("static synchronized void attachWithoutActivity(")
        .and_then(|(_, rest)| rest.split_once("\n    }"))
        .map(|(body, _)| body)
        .expect("attachWithoutActivity");
    assert!(body.contains("ChatHeads.attach("));
}

/// What lives as long as the process keeps no activity, which would stay in memory with it:
/// `runtime.rs` alone holds the one on screen, and only while it shows.
#[test]
fn no_activity_is_kept_for_the_life_of_the_process() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut dirs = vec![src];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).expect("the sources").flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
            let code = std::fs::read_to_string(&path).expect("a source file");
            assert!(
                !code.contains("new_global_ref(&activity)")
                    && !code.contains("new_global_ref(activity)"),
                "{}: keep the application's context, not the activity",
                path.display()
            );
            let holds_app = code.lines().any(|line| {
                line.trim_start().starts_with("static ") && line.contains("AndroidApp")
            });
            assert!(
                !holds_app || path.ends_with("runtime.rs"),
                "{}: only runtime.rs keeps the AndroidApp",
                path.display()
            );
        }
    }
    let views = include_str!("../android/app/src/main/java/io/github/tnowad/zalor/ChatViews.java");
    assert!(views.contains("super(context.getApplicationContext());"));
}
