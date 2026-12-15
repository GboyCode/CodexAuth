use image::{imageops, GrayImage, Luma};
use resvg::{tiny_skia, usvg};
use std::{env, fs, path::PathBuf};

fn build_menu_bar_logo() {
    // Render directly from the vector at 4x the Retina resolution. Keep the
    // original 40 px slot so the quota glyphs never move or get resampled.
    const SLOT: u32 = 40;
    const SIDE: u32 = SLOT * 4;
    let tree = usvg::Tree::from_data(
        include_bytes!("../src/ui/assets/codex-trayTemplate.svg"),
        &usvg::Options::default(),
        &usvg::Resolvers::default(),
    )
    .expect("parse menu bar SVG");
    let mut pixmap = tiny_skia::Pixmap::new(SIDE, SIDE).unwrap();
    // Fit the actual strokes, ignoring SVG padding. The previous solid mark
    // spanned the 34 px quota rows, centered at y = 19 in the Retina slot.
    let bounds = tree
        .root()
        .abs_stroke_bounding_box()
        .expect("menu bar outline");
    let oversample = (SIDE / SLOT) as f32;
    let scale = 34.0 * 0.90 * 1.05 * oversample / bounds.height();
    let x = SIDE as f32 / 2.0 - (bounds.left() + bounds.right()) * 0.5 * scale;
    let y = 19.0 * oversample - (bounds.top() + bounds.bottom()) * 0.5 * scale;
    let transform = tiny_skia::Transform::from_row(scale, 0., 0., scale, x, y);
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
