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

    if let Some(pos) = args.iter().position(|a| a == "--generate-demo-gif") {
        let out = args
            .get(pos + 1)
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("assets/demo-ginkgo.gif"));
        let img = ascii_engine::generate_ginkgo_sample();
        let mut settings = model::WallpaperSettings::default_ginkgo_preset();
        settings.box_scale = 0.78;
        settings.gif_width = 896;
        settings.gif_fps = 15;
        settings.gif_duration_secs = settings.animation_cycle_secs();
        if let Err(err) = gif_export::export_animated_gif(&img, &settings, &out, |_| {}) {
            eprintln!("Failed to generate demo GIF: {err}");
            std::process::exit(1);
        }
        return;
    }

    // Single-instance guard: if Studio is already open, focus it and exit immediately!
    let app_paths = storage::AppPaths::resolve().ok();
    if let Some(paths) = &app_paths {
        if wallpaper::focus_existing_studio_if_running(paths) {
            return;
        }
        wallpaper::register_studio_pid(paths);
    }

    let app_icon = render_app_icon_rgba(256);
    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("ASCIIWALL")
            .with_icon(egui::IconData {
                rgba: app_icon,
                width: 256,
                height: 256,
            })
            .with_inner_size([1320.0, 820.0])
            .with_min_inner_size([1060.0, 680.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };

    let run_res = eframe::run_native(
        "ASCIIWALL",
        native_options,
        Box::new(|cc| Ok(Box::new(ui::app::AsciiWallApp::new(cc)))),
    );

    if let Some(paths) = &app_paths {
        wallpaper::clear_studio_pid(paths);
    }

    if let Err(err) = run_res {
        eprintln!("Failed to start ASCIIWALL UI: {err}");
        std::process::exit(1);
    }
}

/// Renders the signature Obsidian + Sunset Peach (#FDA481) + Crimson (#B4182D) dot-matrix app icon
/// as raw RGBA bytes at any square resolution (used both for runtime Dock/Taskbar icon and .icns/.png).
fn render_app_icon_rgba(size: u32) -> Vec<u8> {
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    let s = size as f32 / 1024.0;
    let pad = 64.0 * s;
    let inner_min = pad;
    let inner_max = size as f32 - pad;
    let radius = 210.0 * s;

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
                let cx = (fx - 512.0 * s) / (440.0 * s);
                let cy = (fy - 512.0 * s) / (440.0 * s);
                let r2 = (cx * cx + cy * cy).clamp(0.0, 1.5);
                let glow = (1.0 - r2 * 0.65).clamp(0.0, 1.0);

                let mut r = 13.0 + 34.0 * glow * glow;
                let mut g = 13.0 + 10.0 * glow * glow;
                let mut b = 17.0 + 18.0 * glow * glow;

                if radius - dist < (7.0 * s).max(1.5) {
                    r += 34.0;
                    g += 34.0;
                    b += 40.0;
                }

                let off = ((y * size + x) * 4) as usize;
                rgba[off] = r.clamp(0.0, 255.0) as u8;
                rgba[off + 1] = g.clamp(0.0, 255.0) as u8;
                rgba[off + 2] = b.clamp(0.0, 255.0) as u8;
                rgba[off + 3] = (edge_aa * 255.0).round() as u8;
            }
        }
    }

    // Signature 4x3 dot-matrix ASCII emblem
    let pattern = [
        [1, 1, 0, 2],
        [1, 0, 1, 1],
        [0, 1, 1, 0],
    ];
    let cell = (132.0 * s).round() as i32;
    let gap = (36.0 * s).round() as i32;
    let total_w = 4 * cell + 3 * gap;
    let total_h = 3 * cell + 2 * gap;
    let x0 = (size as i32 - total_w) / 2;
    let y0 = (size as i32 - total_h) / 2;
    let dot_r = (28.0 * s).max(4.0);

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
                    if px < 0 || py < 0 || px >= size as i32 || py >= size as i32 {
                        continue;
                    }
                    let lx = (px - rx0) as f32;
                    let ly = (py - ry0) as f32;
                    let dx = (dot_r - lx).max(0.0).max(lx - (cell as f32 - dot_r));
                    let dy = (dot_r - ly).max(0.0).max(ly - (cell as f32 - dot_r));
                    let d = (dx * dx + dy * dy).sqrt();
                    if d <= dot_r {
                        let off = ((py as u32 * size + px as u32) * 4) as usize;
                        rgba[off] = color[0];
                        rgba[off + 1] = color[1];
                        rgba[off + 2] = color[2];
                        rgba[off + 3] = 255;
                    }
                }
            }
        }
    }

    rgba
}

/// Renders a crisp 1024x1024 macOS/Windows/Linux app icon PNG on disk.
fn generate_app_icon_png(out_path: &std::path::Path) -> Result<(), String> {
    use image::{ImageBuffer, Rgba};

    let size = 1024u32;
    let rgba = render_app_icon_rgba(size);
    let img = ImageBuffer::<Rgba<u8>, Vec<u8>>::from_raw(size, size, rgba)
        .ok_or_else(|| "Failed to build icon image buffer".to_string())?;

    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    img.save(out_path)
        .map_err(|e| format!("Failed to save icon PNG: {e}"))
}
