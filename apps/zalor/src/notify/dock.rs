//! The unread count on the macOS Dock icon. Linux has the launcher badge ([`super::dbus`]),
//! Windows shows the count in the window title.

/// Sets (or with 0 removes) the Dock badge. Call on the main thread; elsewhere it does nothing.
#[cfg(target_os = "macos")]
pub fn set_badge(unread: u32) {
    let Some(main) = objc2::MainThreadMarker::new() else {
        return;
    };
    let text = (unread > 0).then(|| objc2_foundation::NSString::from_str(&unread.to_string()));
    objc2_app_kit::NSApplication::sharedApplication(main)
        .dockTile()
        .setBadgeLabel(text.as_deref());
}

#[cfg(not(target_os = "macos"))]
pub fn set_badge(_unread: u32) {}
