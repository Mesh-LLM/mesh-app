// Icon, name and version of a Windows executable, shared by both build
// scripts. Windows shows them in Task Manager, the startup list, a file's
// properties and its security prompts.

/// Compiles the resource for `file`. `MESH_APP_VERSION` names the build a
/// release makes; the numeric version is always the crate's.
pub fn embed(file: &str) {
    let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(ASSETS);
    let version = env!("CARGO_PKG_VERSION");
    let shown = std::env::var("MESH_APP_VERSION").unwrap_or_else(|_| version.into());
    let icon = assets.join("Mesh.ico").display().to_string();
    let rc = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("mesh.rc");
    std::fs::write(&rc, script(file, version, &shown, &icon)).expect("write the resource script");
    embed_resource::compile(&rc, embed_resource::NONE)
        .manifest_optional()
        .expect("Windows resources");
}

fn script(file: &str, version: &str, shown: &str, icon: &str) -> String {
    let numbers = version.split('.').collect::<Vec<_>>().join(",");
    let icon = icon.replace('\\', "\\\\");
    // GPUI puts icon 1 on the panel's window. 040904B0: US English, Unicode.
    format!(
        r#"1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {numbers},0
PRODUCTVERSION {numbers},0
FILEOS 0x40004L
FILETYPE 0x1L
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "Mesh-LLM"
      VALUE "FileDescription", "Mesh"
      VALUE "FileVersion", "{version}"
      VALUE "OriginalFilename", "{file}"
      VALUE "ProductName", "Mesh"
      VALUE "ProductVersion", "{shown}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x0409, 0x04B0
  END
END
"#
    )
}
