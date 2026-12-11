use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=windows/gitmanager.manifest");
    println!("cargo:rerun-if-changed=../../src-tauri/icons/icon.ico");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os != "windows" || target_env != "msvc" {
        return;
    }

    let manifest_dir = PathBuf::from(
        env::var_os("CARGO_MANIFEST_DIR")
            .expect("Cargo must provide CARGO_MANIFEST_DIR"),
    );
    let manifest = manifest_dir.join("windows").join("gitmanager.manifest")
        .canonicalize()
        .expect("GitManager's Windows application manifest is missing");
    let icon = manifest_dir.join("../../src-tauri/icons/icon.ico")
        .canonicalize()
        .expect("GitManager's Windows application icon is missing");
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo must provide OUT_DIR"));
    let resource_script = out_dir.join("gitmanager.rc");
    let resource_file = out_dir.join("gitmanager.res");

    // LINK.EXE does not accept /WIN32ICON. Compile the ICO and manifest as
    // standard Win32 resources, then pass the resulting .res to the linker.
    let rc_source = format!(
        "#define IDI_ICON1 101\\n1 24 \"{}\"\nIDI_ICON1 ICON \"{}\"\n",
        escape_rc_path(&manifest),
        escape_rc_path(&icon),
    );
    fs::write(&resource_script, rc_source)
        .expect("Could not write GitManager's Windows resource script");

    let compiler = env::var_os("RC").unwrap_or_else(|| "rc.exe".into());
    let output = Command::new(compiler)
        .arg("/nologo")
        .arg(format!("/fo{}", resource_file.display()))
        .arg(&resource_script)
        .output()
        .expect("Could not run the Windows SDK resource compiler (rc.exe)");
    if !output.status.success() {
        panic!(
            "Could not compile GitManager's Windows resources with rc.exe.\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
    }

    println!("cargo:rustc-link-arg-bin=gitmanager={}", resource_file.display());
}

fn escape_rc_path(path: &std::path::Path) -> String {
    path.to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
}
