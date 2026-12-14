use image::{imageops, RgbaImage};
use std::{env, fs, path::PathBuf};

fn build_menu_bar_logo() {
    // Only the capybara shrinks. The quota text starts after this 40 px slot.
    let source = image::open("../src/ui/assets/codex-trayTemplate@2x.png")
        .expect("read menu bar template")
        .into_rgba8();
    let mark = imageops::resize(&source, 32, 32, imageops::FilterType::Lanczos3);
    let mut slot = RgbaImage::new(40, 40);
    imageops::replace(&mut slot, &mark, 4, 4);
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("menu-bar-logo.rgba"), slot.as_raw()).expect("write menu bar template");
}

fn main() {
    println!("cargo:rerun-if-changed=../src/ui");
    build_menu_bar_logo();
    tauri_build::build();
}
