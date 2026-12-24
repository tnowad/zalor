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

/// Only the launcher activity, which also takes shares, is open to other apps.
#[test]
fn only_the_activity_is_exported() {
    assert_eq!(MANIFEST.matches(r#"android:exported="true""#).count(), 1);
    assert_eq!(MANIFEST.matches(r#"android:exported="false""#).count(), 4);
    // What a service falls back to when it has nothing to hold (Services.java).
    assert_eq!(MANIFEST.matches("|shortService\"").count(), 2);
}
