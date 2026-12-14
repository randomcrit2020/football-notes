//! Puts the app icon (assets/icon.ico) into the Windows executable, so Explorer, shortcuts and
//! the taskbar show it; main.rs loads the same resource for the window.

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        // Resource id 1, as `ICON_RESOURCE` in main.rs.
        res.set_icon_with_id("assets/icon.ico", "1");
        if let Err(e) = res.compile() {
            println!("cargo:warning=app icon not embedded: {e}");
        }
    }
}