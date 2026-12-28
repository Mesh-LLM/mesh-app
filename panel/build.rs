//! Gives the Windows panel its icon: GPUI puts resource 1 on the window.
fn main() {
    println!("cargo:rerun-if-changed=panel.rc");
    println!("cargo:rerun-if-changed=../assets/Mesh.ico");
    #[cfg(windows)]
    embed_resource::compile("panel.rc", embed_resource::NONE)
        .manifest_optional()
        .expect("panel icon resource");
}
