use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

use gif::{Encoder, Frame, Repeat};
use image::DynamicImage;

use crate::ascii_engine::{rgba_to_png_bytes, AsciiRenderer};
use crate::model::{AnimationMode, WallpaperSettings};

pub struct GifExportProgress {
    pub current_frame: usize,
    pub total_frames: usize,
}

/// Export a seamlessly looping animated GIF of the full framed canvas (background + centered ASCII box).
pub fn export_animated_gif<F>(
    img: &DynamicImage,
    settings: &WallpaperSettings,
    out_path: &Path,
    mut on_progress: F,
) -> Result<(), String>
where
    F: FnMut(GifExportProgress),
{
    let width = settings.gif_width.clamp(320, 1920);
    // 16:9 desktop framing for exported GIF
    let height = ((width as f32 * 9.0 / 16.0).round() as u32).clamp(180, 1080);

    let fps = settings.gif_fps.clamp(6, 30);
    let total_frames = if settings.animation == AnimationMode::Static {
        1usize
    } else {
        ((settings.gif_duration_secs.clamp(1.5, 10.0) * fps as f32).round() as usize).clamp(12, 180)
    };
    let delay_cs = ((100.0 / fps as f32).round() as u16).max(3);

    let file = File::create(out_path).map_err(|e| format!("Failed to create GIF file: {e}"))?;
    let writer = BufWriter::new(file);
    let mut encoder = Encoder::new(writer, width as u16, height as u16, &[])
        .map_err(|e| format!("Failed to initialize GIF encoder: {e}"))?;
    encoder
        .set_repeat(Repeat::Infinite)
        .map_err(|e| format!("Failed to set GIF loop mode: {e}"))?;

    let mut renderer = AsciiRenderer::new();
    let mut box_scratch = Vec::new();
    let mut canvas_rgba = Vec::new();

    for frame_idx in 0..total_frames {
        let phase = if total_frames <= 1 {
            0.0
        } else {
            frame_idx as f32 / total_frames as f32
        };

        renderer.render_canvas_rgba(
            img,
            settings,
            width,
            height,
            phase,
            &mut box_scratch,
            &mut canvas_rgba,
        );

        let mut frame_pixels = canvas_rgba.clone();
        let mut frame = Frame::from_rgba_speed(width as u16, height as u16, &mut frame_pixels, 10);
        frame.delay = delay_cs;
        encoder
            .write_frame(&frame)
            .map_err(|e| format!("Failed to encode GIF frame {frame_idx}: {e}"))?;

        on_progress(GifExportProgress {
            current_frame: frame_idx + 1,
            total_frames,
        });
    }

    Ok(())
}

/// Export a crisp full-HD static PNG wallpaper.
pub fn export_static_png(
    img: &DynamicImage,
    settings: &WallpaperSettings,
    out_path: &Path,
    width: u32,
    height: u32,
) -> Result<(), String> {
    let mut renderer = AsciiRenderer::new();
    let mut box_scratch = Vec::new();
    let mut canvas_rgba = Vec::new();
    renderer.render_canvas_rgba(img, settings, width, height, 0.12, &mut box_scratch, &mut canvas_rgba);
    let png_bytes = rgba_to_png_bytes(&canvas_rgba, width, height)?;
    std::fs::write(out_path, png_bytes).map_err(|e| format!("Failed to write PNG file: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ascii_engine::generate_ginkgo_sample;

    #[test]
    fn renders_transparent_purple_logo_vividly() {
        // Synthetic transparent RGBA logo with deep purple strokes (#4E008E) on transparent background
        let mut rgba = image::RgbaImage::from_pixel(440, 140, image::Rgba([0, 0, 0, 0]));
        for y in 30..110 {
            for x in 40..400 {
                if (x / 20) % 2 == 0 || (y > 60 && y < 80) {
                    rgba.put_pixel(x, y, image::Rgba([78, 0, 142, 255]));
                }
            }
        }
        let img = DynamicImage::ImageRgba8(rgba);
        let settings = WallpaperSettings::default();
        let out = std::env::temp_dir().join("ascii_wall_transparent_logo_test.png");
        export_static_png(&img, &settings, &out, 1280, 720).unwrap();
        let rendered = image::open(&out).unwrap().to_rgb8();
        let _ = std::fs::remove_file(&out);
        let lit_pixels = rendered
            .pixels()
            .filter(|p| p[0] > 70 || p[2] > 120)
            .count();
        assert!(
            lit_pixels > 4_000,
            "Expected vivid purple ASCII rendering of transparent logo (>4000 lit pixels), got {lit_pixels}"
        );
    }

    #[test]
    fn desktop_box_matches_preview_brightness() {
        let img = generate_ginkgo_sample();
        let mut settings = WallpaperSettings::default();
        settings.box_scale = 0.45;

        let mut renderer = AsciiRenderer::new();
        let mut small_box = Vec::new();
        let mut desktop_box = Vec::new();

        // Studio preview box (~324x243) vs Desktop live wallpaper box (~770x580)
        let (sw, sh) = renderer.render_box_rgba(&img, &settings, 324, 243, 0.12, &mut small_box);
        let (dw, dh) = renderer.render_box_rgba(&img, &settings, 770, 580, 0.12, &mut desktop_box);

        let mean_luma = |buf: &[u8]| -> f64 {
            let mut sum = 0u64;
            let px = buf.len() / 4;
            for c in buf.chunks_exact(4) {
                sum += (c[0] as u64 * 2 + c[1] as u64 * 3 + c[2] as u64) / 6;
            }
            sum as f64 / px.max(1) as f64
        };

        let l_small = mean_luma(&small_box);
        let l_desktop = mean_luma(&desktop_box);
        println!("Mean box luma -> studio({sw}x{sh}): {l_small:.2}, desktop({dw}x{dh}): {l_desktop:.2}");

        // Save desktop-resolution PNG so we can inspect visual parity
        let out = std::env::temp_dir().join("ascii_wall_desktop_parity.png");
        let png = crate::ascii_engine::rgba_to_png_bytes(&desktop_box, dw, dh).unwrap();
        std::fs::write(&out, png).unwrap();

        // Desktop wallpaper must be at least 75% as bright as the small editor preview!
        assert!(
            l_desktop >= l_small * 0.75 && l_desktop > 22.0,
            "Desktop brightness ({l_desktop:.2}) dropped compared to preview ({l_small:.2})"
        );
    }

    #[test]
    fn renders_bright_ginkgo_preview_png() {
        let img = generate_ginkgo_sample();
        let settings = WallpaperSettings::default();
        let out = std::env::temp_dir().join("ascii_wall_verify_bright.png");
        export_static_png(&img, &settings, &out, 1280, 720).unwrap();
        let rendered = image::open(&out).unwrap().to_rgb8();
        // Verify the centered ASCII box actually has strong bright pixels (not dim!)
        let bright_pixels = rendered
            .pixels()
            .filter(|p| p[0] > 180 || p[1] > 160)
            .count();
        assert!(
            bright_pixels > 8_000,
            "Expected vivid luminous ASCII art (>8000 bright pixels), got {bright_pixels}"
        );
    }

    #[test]
    fn exports_valid_looping_gif() {
        let img = generate_ginkgo_sample();
        let mut settings = WallpaperSettings::default();
        settings.gif_width = 320;
        settings.gif_fps = 8;
        settings.gif_duration_secs = 1.5;

        let tmp = std::env::temp_dir().join("ascii_wall_test_export.gif");
        let mut frames_seen = 0usize;
        export_animated_gif(&img, &settings, &tmp, |p| {
            frames_seen = p.current_frame;
        })
        .unwrap();

        let bytes = std::fs::read(&tmp).unwrap();
        let _ = std::fs::remove_file(&tmp);
        assert!(bytes.starts_with(b"GIF89a"));
        assert!(bytes.len() > 2000);
        assert_eq!(frames_seen, 12);
    }
}
