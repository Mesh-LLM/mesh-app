//! Gives the Windows panel its icon, name and version.
#[cfg(windows)]
const ASSETS: &str = "../assets";
#[cfg(windows)]
include!("../assets/windows_resource.rs");

fn main() {
    println!("cargo:rerun-if-changed=../assets/windows_resource.rs");
    println!("cargo:rerun-if-changed=../assets/Mesh.ico");
    println!("cargo:rerun-if-env-changed=MESH_APP_VERSION");
    #[cfg(windows)]
    embed("mesh-panel.exe");
}
