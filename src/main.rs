#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ascii_engine;
mod gif_export;
mod model;
mod share_code;
mod storage;
mod subject_mask;
mod ui;
mod wallpaper;

fn main() {
    let args: Vec<String> = std::env::args().collect();

    if args.iter().any(|a| a == "--wallpaper-daemon") {
        if let Err(err) = wallpaper::run_wallpaper_daemon() {
            eprintln!("ASCIIWALL daemon error: {err}");
            std::process::exit(1);
        }
        return;
    }

    if let Some(pos) = args.iter().position(|a| a == "--generate-icon") {
        let out = args
            .get(pos + 1)
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("AppIcon.png"));
        if let Err(err) = generate_app_icon_png(&out) {
            eprintln!("Failed to generate app icon: {err}");
            std::process::exit(1);
        }
        return;
    }

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("ASCIIWALL")
            .with_inner_size([1320.0, 820.0])
            .with_min_inner_size([1060.0, 680.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };

    if let Err(err) = eframe::run_native(
        "ASCIIWALL",
        native_options,
        Box::new(|cc| Ok(Box::new(ui::app::AsciiWallApp::new(cc)))),
    ) {
        eprintln!("Failed to start ASCIIWALL UI: {err}");
        std::process::exit(1);
    }
}

/// Renders a crisp 1024x1024 macOS/Windows/Linux app icon matching our Obsidian + Crimson/Peach identity.
fn generate_app_icon_png(out_path: &std::path::Path) -> Result<(), String> {
    use image::{ImageBuffer, Rgba};

    let size = 1024u32;
    let mut img = ImageBuffer::<Rgba<u8>, Vec<u8>>::from_pixel(size, size, Rgba([0, 0, 0, 0]));

    let pad = 64.0f32;
    let inner_min = pad;
    let inner_max = size as f32 - pad;
    let radius = 210.0f32;

    // Rounded obsidian squircle backdrop with subtle deep-wine radial glow
    for y in 0..size {
        for x in 0..size {
            let fx = x as f32;
            let fy = y as f32;
            let dx = (inner_min + radius - fx).max(0.0).max(fx - (inner_max - radius));
            let dy = (inner_min + radius - fy).max(0.0).max(fy - (inner_max - radius));
            let dist = (dx * dx + dy * dy).sqrt();
            if dist <= radius {
                let edge_aa = (radius - dist).clamp(0.0, 1.0);
                let cx = (fx - 512.0) / 440.0;
                let cy = (fy - 512.0) / 440.0;
                let r2 = (cx * cx + cy * cy).clamp(0.0, 1.5);
                let glow = (1.0 - r2 * 0.65).clamp(0.0, 1.0);

                // Obsidian charcoal base (#0D0D11) with subtle wine warmth (#54162B) in center
                let mut r = 13.0 + 34.0 * glow * glow;
                let mut g = 13.0 + 10.0 * glow * glow;
                let mut b = 17.0 + 18.0 * glow * glow;

                // Crisp hairline border along squircle edge
                if radius - dist < 7.0 {
                    r += 34.0;
                    g += 34.0;
                    b += 40.0;
                }

                img.put_pixel(
                    x,
                    y,
                    Rgba([
                        r.clamp(0.0, 255.0) as u8,
                        g.clamp(0.0, 255.0) as u8,
                        b.clamp(0.0, 255.0) as u8,
                        (edge_aa * 255.0).round() as u8,
                    ]),
                );
            }
        }
    }

    // Draw our signature 4x3 dot-matrix ASCII emblem in Sunset Peach (#FDA481) + Crimson spark (#B4182D)
    let pattern = [
        [1, 1, 0, 2],
        [1, 0, 1, 1],
        [0, 1, 1, 0],
    ];
    let cell = 132i32;
    let gap = 36i32;
    let total_w = 4 * cell + 3 * gap;
    let total_h = 3 * cell + 2 * gap;
    let x0 = (size as i32 - total_w) / 2;
    let y0 = (size as i32 - total_h) / 2;
    let dot_r = 28.0f32;

    for (row_i, row) in pattern.iter().enumerate() {
        for (col_i, &kind) in row.iter().enumerate() {
            let rx0 = x0 + col_i as i32 * (cell + gap);
            let ry0 = y0 + row_i as i32 * (cell + gap);
            let color = match kind {
                2 => [180u8, 24, 45],   // #B4182D Crimson spark
                1 => [253u8, 164, 129], // #FDA481 Sunset Peach
                _ => [48u8, 46, 56],    // Muted charcoal dot
            };

            for py in ry0..(ry0 + cell) {
                for px in rx0..(rx0 + cell) {
                    let lx = (px - rx0) as f32;
                    let ly = (py - ry0) as f32;
                    let dx = (dot_r - lx).max(0.0).max(lx - (cell as f32 - dot_r));
                    let dy = (dot_r - ly).max(0.0).max(ly - (cell as f32 - dot_r));
                    let d = (dx * dx + dy * dy).sqrt();
                    if d <= dot_r {
                        img.put_pixel(px as u32, py as u32, Rgba([color[0], color[1], color[2], 255]));
                    }
                }
            }
        }
    }

    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    img.save(out_path)
        .map_err(|e| format!("Failed to save icon PNG: {e}"))
}
