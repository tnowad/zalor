//! What the manifest and its resources must keep saying, checked without an Android SDK.

const MANIFEST: &str = include_str!("../android/app/src/main/AndroidManifest.xml");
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

/// Every component the manifest declares, with whether other apps can reach it: the launcher
/// activity, which also takes shares and Zalo links; the widget's chat picker, which the
/// launcher starts; and the two tiles, which only the system can bind.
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
            ("activity", ".ZalorActivity", true),
            ("provider", "androidx.core.content.FileProvider", false),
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
        ]
    );
    // What a service falls back to when it has nothing to hold (Services.java).
    assert_eq!(MANIFEST.matches("|shortService\"").count(), 2);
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
