use std::process::Command;

fn main() {
    println!("cargo:rerun-if-env-changed=GITMANAGER_BUILD_SHA");
    println!("cargo:rerun-if-changed=../../.git/HEAD");

    let supplied = std::env::var("GITMANAGER_BUILD_SHA").ok();
    let from_git = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string());

    let build_sha = supplied
        .filter(|value| is_build_sha(value))
        .or_else(|| from_git.filter(|value| is_build_sha(value)))
        .unwrap_or_else(|| "development".to_string());

    println!("cargo:rustc-env=GITMANAGER_BUILD_SHA={build_sha}");
}

fn is_build_sha(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}
