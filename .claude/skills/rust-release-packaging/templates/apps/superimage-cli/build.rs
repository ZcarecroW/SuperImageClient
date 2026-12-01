//! Windows only: embeds the app icon and a VERSIONINFO resource in `superimage-cli.exe`.
//!
//! The file version comes from the package version (the workspace version), so Explorer, the
//! taskbar and Windows Installer's file-version rules all see the release number. Needs `rc.exe`
//! from the Windows SDK (present on GitHub's Windows runners and with the VS Build Tools).

use std::error::Error;

const ICON: &str = "../../assets/app-icon/superimage.ico";

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-changed={ICON}");
    // `cfg!(windows)` would test the host; the target is only known at build-script run time.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return Ok(());
    }
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon(ICON)
        .set("ProductName", "SuperImage Studio")
        .set("FileDescription", "SuperImage Studio command line")
        .set("LegalCopyright", "GPL-3.0-or-later");
    resource.compile()?;
    Ok(())
}
