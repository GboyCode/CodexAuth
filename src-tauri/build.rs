fn main() {
    println!("cargo:rerun-if-changed=../src/ui");
    tauri_build::build();
}
