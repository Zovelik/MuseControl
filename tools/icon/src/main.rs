//! Renders the icon: `cargo run -p icon` writes, from `assets/icon/icon.svg` (and
//! `icon-small.svg` below 32 px):
//! - `assets/icon/png/<size>.png`, 16 to 1024 px (Linux's hicolor theme, the window);
//! - `assets/icon/musecontrol.ico`, 16 to 256 px (the program, the installer, the tray).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use resvg::{tiny_skia, usvg};

const PNG_SIZES: [u32; 11] = [16, 20, 24, 32, 40, 48, 64, 128, 256, 512, 1024];
const ICO_SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];

fn main() -> Result<()> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/icon");
    let full = load(&dir.join("icon.svg"))?;
    let small = load(&dir.join("icon-small.svg"))?;
    let out = dir.join("png");
    std::fs::create_dir_all(&out)?;
    let mut ico = Vec::new();
    for size in PNG_SIZES {
        let tree = if size < 32 { &small } else { &full };
        let png = render(tree, size)?;
        std::fs::write(out.join(format!("{size}.png")), &png)?;
        if ICO_SIZES.contains(&size) {
            ico.push((size, png));
        }
    }
    std::fs::write(dir.join("musecontrol.ico"), ico_file(&ico))?;
    println!("icon written in {}", dir.display());
    Ok(())
}

fn load(path: &PathBuf) -> Result<usvg::Tree> {
    let data = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    Ok(usvg::Tree::from_data(&data, &usvg::Options::default())?)
}

fn render(tree: &usvg::Tree, size: u32) -> Result<Vec<u8>> {
    let mut pixmap = tiny_skia::Pixmap::new(size, size).context("pixmap")?;
    let scale = size as f32 / tree.size().width();
    resvg::render(
        tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    Ok(pixmap.encode_png()?)
}

/// An .ico holding PNG images (read by Windows Vista and later at every size).
fn ico_file(images: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len() as u32;
    for (size, png) in images {
        // 256 is written 0.
        let side = if *size >= 256 { 0 } else { *size as u8 };
        out.extend_from_slice(&[side, side, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(png.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += png.len() as u32;
    }
    for (_, png) in images {
        out.extend_from_slice(png);
    }
    out
}
