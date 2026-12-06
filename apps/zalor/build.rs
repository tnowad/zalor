//! Embeds the app icon (and version info) into the Windows executable, so Explorer, the taskbar
//! and the Start menu shortcut show it (docs/packaging.md). Nothing to do on other targets.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../packaging/icons/zalor.ico");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../packaging/icons/zalor.ico")
            .set("ProductName", "zalor")
            .set("FileDescription", "zalor, an unofficial native Zalo client");
        if let Err(e) = res.compile() {
            println!("cargo:warning=cannot embed the Windows icon: {e}");
        }
    }
}
