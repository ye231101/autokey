//! Build script: embeds the application icon, version information and manifest
//! into `AutoKey.exe` when building for Windows. macOS needs nothing here: it gets
//! its icon from the `.app` bundle.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/AutoKey.ico");
    println!("cargo:rerun-if-changed=packaging/windows/AutoKey.manifest");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let version = env!("CARGO_PKG_VERSION");
    let manifest = std::fs::read_to_string("packaging/windows/AutoKey.manifest")
        .expect("packaging/windows/AutoKey.manifest is missing");

    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/AutoKey.ico")
        .set("ProductName", "AutoKey")
        .set("FileDescription", "AutoKey")
        .set("InternalName", "AutoKey")
        .set("OriginalFilename", "AutoKey.exe")
        .set("CompanyName", "AutoKey")
        .set("LegalCopyright", "Copyright (c) 2026 AutoKey")
        .set("ProductVersion", version)
        .set("FileVersion", version)
        .set_manifest(&manifest);

    if let Err(err) = res.compile() {
        panic!("failed to embed Windows resources (icon/manifest): {err}");
    }
}
