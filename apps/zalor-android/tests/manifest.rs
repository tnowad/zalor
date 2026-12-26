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

/// Every component the manifest declares, with whether other apps can reach it: only the
/// launcher activity, which also takes shares and Zalo links.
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
            ("activity", ".PhoneContacts", false),
            ("activity", ".ZalorActivity", true),
            // For the system's file picker alone (MANAGE_DOCUMENTS, checked below).
            ("provider", ".ZalorDocuments", true),
            ("provider", "androidx.core.content.FileProvider", false),
            ("receiver", ".ChatsWidget", false),
            ("receiver", ".DeviceCheck", false),
            ("receiver", ".NotificationActionReceiver", false),
            ("receiver", ".ReminderAlarms", false),
            ("service", ".CallService", false),
            ("service", ".DeliveryService", false),
            ("service", ".PlaybackService", false),
        ]
    );
    // What a service falls back to when it has nothing to hold (Services.java).
    assert_eq!(MANIFEST.matches("|shortService\"").count(), 2);
}
