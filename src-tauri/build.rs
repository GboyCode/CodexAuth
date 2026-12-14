use image::{imageops, GrayImage, Luma};
use resvg::{tiny_skia, usvg};
use std::{env, fs, path::PathBuf};

fn build_menu_bar_logo() {
    // Render directly from the vector at 4x the Retina resolution. Keep the
    // original 40 px slot so the quota glyphs never move or get resampled.
    const SLOT: u32 = 40;
    const SIDE: u32 = SLOT * 4;
    const SCALE: f32 = 0.88;
    let tree = usvg::Tree::from_data(
        include_bytes!("../src/ui/assets/codex-trayTemplate.svg"),
        &usvg::Options::default(),
        &usvg::Resolvers::default(),
    )
    .expect("parse menu bar SVG");
    let mut pixmap = tiny_skia::Pixmap::new(SIDE, SIDE).unwrap();
    let scale = SIDE as f32 * SCALE / tree.size().width();
    let inset = SIDE as f32 * (1.0 - SCALE) / 2.0;
    let transform = tiny_skia::Transform::from_row(scale, 0., 0., scale, inset, inset);
    resvg::render(&tree, transform, &mut pixmap.as_mut());

    // macOS colors template images using the alpha channel.
    let mask = GrayImage::from_fn(SIDE, SIDE, |x, y| {
        Luma([pixmap.pixel(x, y).unwrap().alpha()])
    });
    let alpha = imageops::resize(&mask, SLOT, SLOT, imageops::FilterType::Lanczos3);
    let rgba: Vec<u8> = alpha
        .into_raw()
        .into_iter()
        .flat_map(|a| [0, 0, 0, a])
        .collect();
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("menu-bar-logo.rgba"), rgba).expect("write menu bar template");
}

fn main() {
    println!("cargo:rerun-if-changed=../src/ui");
    build_menu_bar_logo();
    tauri_build::build();
}
