//! Gives the Windows app its icon, name and version.
#[cfg(windows)]
const ASSETS: &str = "assets";
#[cfg(windows)]
include!("assets/windows_resource.rs");

fn main() {
    println!("cargo:rerun-if-changed=assets/windows_resource.rs");
    println!("cargo:rerun-if-changed=assets/Mesh.ico");
    println!("cargo:rerun-if-env-changed=MESH_APP_VERSION");
    #[cfg(windows)]
    {
        embed("mesh-tray.exe");
        ask_for_current_controls();
    }
}

/// Windows still gives a program the controls of 2001 unless its manifest asks
/// for version 6. The questions need that version: without it Windows refuses to
/// start the program, and its tests, which is why every target gets this.
#[cfg(windows)]
fn ask_for_current_controls() {
    println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
    println!(
        "cargo:rustc-link-arg=/MANIFESTDEPENDENCY:type='win32' \
         name='Microsoft.Windows.Common-Controls' version='6.0.0.0' \
         processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'"
    );
}
