use std::{env, process::Command};
fn main() {
    for path in [
        "policy",
        "../src",
        "src/bridge.js",
        "../scripts/tauri-policy.cjs",
        "../package-lock.json",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    let output = env::var("OUT_DIR").unwrap();
    assert!(Command::new("node")
        .args(["../scripts/tauri-policy.cjs", &output])
        .status()
        .expect("Run npm ci before building")
        .success());
    tauri_build::build()
}
