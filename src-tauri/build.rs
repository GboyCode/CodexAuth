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

// Small original line symbols, rendered at build time to 2x template images on
// macOS and to 16px bitmaps for Windows popup menus.
fn build_menu_symbols() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mac = env::var("CARGO_CFG_TARGET_OS").unwrap() == "macos";
    let size = if mac { 36 } else { 16 };
    let ink = if mac { 0 } else { 82 };
    for (name, path) in [
        ("window", "M5 4.5H19Q21 4.5 21 6.5V17.5Q21 19.5 19 19.5H5Q3 19.5 3 17.5V6.5Q3 4.5 5 4.5Z M3 9H21 M6 6.8H6.2 M9 6.8H9.2"),
        ("settings", "M10 3H14L14.6 5.3L16.7 6.5L19 5.9L21 9.3L19.3 11V13L21 14.7L19 18.1L16.7 17.5L14.6 18.7L14 21H10L9.4 18.7L7.3 17.5L5 18.1L3 14.7L4.7 13V11L3 9.3L5 5.9L7.3 6.5L9.4 5.3Z M15.2 12A3.2 3.2 0 1 1 8.8 12A3.2 3.2 0 1 1 15.2 12"),
        ("widget", "M8 18H5Q3 18 3 16V6Q3 4 5 4H19Q21 4 21 6V9 M11 12H21V20H11Z"),
        ("codex", "M7.5 19H6.5A4 4 0 0 1 3.5 12A5 5 0 0 1 8 6.2A5 5 0 0 1 16.5 6A4.7 4.7 0 0 1 20.5 12A4 4 0 0 1 17.5 19H7.5Z M7 10L10 12.5L7 15 M13 15H16"),
        ("gravity", "M2.5 19.5C6.8 17.5 7.7 4 12 4S17.2 17.5 21.5 19.5C17.7 19.6 16 12 12 12S6.3 19.6 2.5 19.5Z"),
        ("quota", "M4 18A9 9 0 1 1 20 18Z M12 14L16 9 M6.5 12H7 M12 7V7.5 M17 12H17.5"),
        ("restart", "M4 9A8 8 0 1 1 4.6 16 M4 4V9H9"),
        ("startup", "M12 3V12 M6.5 6.5A8 8 0 1 0 17.5 6.5"),
        ("update", "M12 3V15 M7.5 10.5L12 15L16.5 10.5 M4 14V18Q4 20 6 20H18Q20 20 20 18V14"),
        ("exit", "M11 4H5Q3 4 3 6V18Q3 20 5 20H11 M10 12H21 M16.5 7.5L21 12L16.5 16.5"),
    ] {
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24"><path d="{path}" fill="none" stroke="black" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>"#);
        let tree = usvg::Tree::from_data(svg.as_bytes(), &usvg::Options::default(),&usvg::Resolvers::default()).unwrap();
        let mut pixmap = tiny_skia::Pixmap::new(96,96).unwrap();
        resvg::render(&tree,tiny_skia::Transform::from_scale(4.,4.),&mut pixmap.as_mut());
        let mask = GrayImage::from_fn(96,96,|x,y| Luma([pixmap.pixel(x,y).unwrap().alpha()]));
        let alpha = imageops::resize(&mask,size,size,imageops::FilterType::Lanczos3);
        let rgba: Vec<u8> = alpha.into_raw().into_iter().flat_map(|a| [ink,ink,ink,a]).collect();
        fs::write(out.join(format!("menu-{name}.rgba")),rgba).unwrap();
    }
}

fn main() {
    println!("cargo:rerun-if-changed=../src/ui");
    build_menu_bar_logo();
    build_menu_symbols();
    tauri_build::build();
}
