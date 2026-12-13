fn main() {
    // Debug builds keep the elements' names, so tests can find them and drive the window
    // with the pointer (src/ui_tests.rs).
    let debug = std::env::var("PROFILE").as_deref() == Ok("debug");
    // The texts are written in French; translations/ holds the other languages, built in.
    let config = slint_build::CompilerConfiguration::new()
        .with_debug_info(debug)
        .with_bundled_translations("translations")
        .with_default_translation_context(slint_build::DefaultTranslationContext::None);
    slint_build::compile_with_config("ui/app.slint", config).expect("Slint UI failed to compile");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        windows_resources();
    }
}

/// The program's icon (resource 1: Explorer, the taskbar, the tray) and its version
/// details (Properties > Details), compiled into the .exe.
fn windows_resources() {
    let ico =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/icon/musecontrol.ico");
    println!("cargo:rerun-if-changed={}", ico.display());
    let version = env!("CARGO_PKG_VERSION");
    let mut parts: Vec<u16> = version
        .split(['.', '-'])
        .take(3)
        .map(|p| p.parse().unwrap_or(0))
        .collect();
    parts.resize(4, 0);
    let numbers = parts
        .iter()
        .map(u16::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let rc = format!(
        r#"1 ICON "{ico}"
1 VERSIONINFO
FILEVERSION {numbers}
PRODUCTVERSION {numbers}
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "Zovelik"
      VALUE "FileDescription", "MuseControl, remote for the Onkyo TX-RZ50"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "musecontrol"
      VALUE "LegalCopyright", "Copyright (c) Zovelik. MIT or Apache-2.0."
      VALUE "OriginalFilename", "musecontrol.exe"
      VALUE "ProductName", "MuseControl"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#,
        ico = ico.display().to_string().replace('\\', "/"),
    );
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("musecontrol.rc");
    std::fs::write(&out, rc).unwrap();
    embed_resource::compile(&out, embed_resource::NONE)
        .manifest_required()
        .unwrap();
}
