//! End-to-end 16-bit big-endian PNG writing example.
//!
//! Generates a 16-bit RGBA gradient with full `0..=65,535` channel precision, demonstrates
//! zero-copy sub-rectangle cropping via [`Image16::with_stride`], buffer reuse via
//! [`write_png_16_into`], and `std::io::Write` streaming via [`write_png_16_to`].
//!
//! Run with:
//! ```sh
//! cargo run --example write_png16
//! cargo run --example write_png16 -- output_16bit.png
//! ```

use std::fs::File;
use std::io::BufWriter;

use stb_image_write_nrp::{
    Channels, Image16, PngFilter, WriteOptions, write_png_16, write_png_16_into, write_png_16_to,
};

fn main() -> std::io::Result<()> {
    let (width, height) = (128u32, 96u32);
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);

    for y in 0..height {
        for x in 0..width {
            let r = (x * 65_535 / (width - 1)) as u16;
            let g = (y * 65_535 / (height - 1)) as u16;
            let b = 65_535u16.saturating_sub(r / 2 + g / 2);
            let a = 65_535u16;
            pixels.extend_from_slice(&[r, g, b, a]);
        }
    }

    let image = Image16::new(&pixels, width, height, Channels::Rgba)
        .expect("dimensions and sample slice match");
    let options = WriteOptions::default();

    // 1. Encode with adaptive per-row filter selection.
    let adaptive_png = write_png_16(&image, &options);
    let bit_depth = adaptive_png[24];
    println!(
        "Full {}x{} 16-bit RGBA PNG (adaptive filter): {} bytes (IHDR bit_depth = {})",
        image.width(),
        image.height(),
        adaptive_png.len(),
        bit_depth,
    );

    // 2. Compare forced filters while reusing a single output allocation.
    let mut scratch = Vec::with_capacity(adaptive_png.len() * 2);
    for filter in [
        PngFilter::None,
        PngFilter::Sub,
        PngFilter::Up,
        PngFilter::Average,
        PngFilter::Paeth,
    ] {
        write_png_16_into(&image, &options.with_png_filter(Some(filter)), &mut scratch);
        println!("  filter {filter:?}: {} bytes", scratch.len());
    }

    // 3. Crop the top-left 64x48 quadrant in-place using `stride_samples`.
    let stride_samples = (width * 4) as usize;
    let crop = Image16::with_stride(&pixels, 64, 48, Channels::Rgba, stride_samples)
        .expect("crop fits within full image stride");
    let crop_png = write_png_16(&crop, &options);
    println!(
        "Cropped {}x{} strided 16-bit RGBA PNG: {} bytes",
        crop.width(),
        crop.height(),
        crop_png.len(),
    );

    // 4. Optionally stream directly to a file path passed on the command line, or verify
    // streaming into an in-memory writer.
    if let Some(path) = std::env::args_os().nth(1) {
        let file = BufWriter::new(File::create(&path)?);
        write_png_16_to(&image, &options, file)?;
        println!(
            "Wrote 16-bit PNG to {}",
            std::path::Path::new(&path).display()
        );
    } else {
        let mut streamed = Vec::with_capacity(adaptive_png.len());
        write_png_16_to(&image, &options, &mut streamed)?;
        assert_eq!(streamed, adaptive_png);
    }

    Ok(())
}
