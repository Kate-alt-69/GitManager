use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=windows/gitmanager.manifest");
    println!("cargo:rerun-if-changed=../../src-tauri/icons/icon.ico");

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os != "windows" || target_env != "msvc" {
        return;
    }

    let manifest_dir = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR")
            .expect("Cargo must provide CARGO_MANIFEST_DIR"),
    );
    let manifest = manifest_dir.join("windows").join("gitmanager.manifest");
    let manifest = manifest
        .canonicalize()
        .expect("GitManager's Windows application manifest is missing");

    // TaskDialogIndirect is exported by the Common Controls v6 SxS assembly.
    // Embed the dependency request in the executable so Windows activates v6
    // before resolving the executable's comctl32.dll imports.
    println!("cargo:rustc-link-arg-bin=gitmanager-ui=/MANIFEST:EMBED");
    println!(
        "cargo:rustc-link-arg-bin=gitmanager-ui=/MANIFESTINPUT:{}",
        manifest.display()
    );

    // Reuse the repository's canonical Windows icon for the native GPUI app.
    // The ICO is embedded as an executable resource; it is not a runtime DLL.
    let icon = manifest_dir.join("../../src-tauri/icons/icon.ico");
    let icon = icon
        .canonicalize()
        .expect("GitManager's Windows application icon is missing");
    println!(
        "cargo:rustc-link-arg-bin=gitmanager-ui=/WIN32ICON:{}",
        icon.display()
    );
}
