use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use egui::{
    Align, Color32, ColorImage, CornerRadius, Frame, Layout, Margin, RichText, Sense, Stroke,
    TextureHandle, TextureOptions, Vec2,
};
use image::DynamicImage;

use crate::ascii_engine::{
    generate_ginkgo_sample, load_image_from_path, normalize_source_image, AsciiRenderer,
};
use crate::gif_export::{export_animated_gif, GifExportProgress};
use crate::model::{AnimationMode, CharRamp, ColorMode, WallpaperRecord, WallpaperSettings};
use crate::share_code::{
    decode_share_code, encode_full_share_code, encode_preset_code, DecodedShareCode,
};
use crate::storage::{render_thumbnail_png, AppPaths, LibraryDb};
use crate::ui::theme;
use crate::wallpaper::{
    apply_live_wallpaper, apply_static_os_wallpaper, is_daemon_running, patch_live_engine_settings,
    read_active_config, stop_live_wallpaper,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveView {
    Wallpapers,
    Studio,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InspectorTab {
    Frame,
    Tone,
    Motion,
    Export,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VaultFilter {
    All,
    Animated,
    StaticOnly,
    Favorites,
}

enum ExportEvent {
    Progress(GifExportProgress),
    Done(PathBuf),
    Error(String),
}

struct ShareModalState {
    full_code: String,
    preset_code: String,
    title: String,
}

pub struct AsciiWallApp {
    paths: AppPaths,
    db: LibraryDb,
    wallpapers: Vec<WallpaperRecord>,
    thumb_textures: HashMap<i64, TextureHandle>,

    active_view: ActiveView,
    inspector_tab: InspectorTab,
    vault_filter: VaultFilter,
    search_query: String,

    // --- Studio State ---
    editing_id: Option<i64>,
    wallpaper_name: String,
    source_image: DynamicImage,
    source_png: Vec<u8>,
    settings: WallpaperSettings,
    preview_playing: bool,
    preview_phase: f32,
    last_frame_time: Instant,
    last_preview_render: Instant,
    renderer: AsciiRenderer,
    box_scratch: Vec<u8>,
    preview_rgba: Vec<u8>,
    preview_texture: Option<TextureHandle>,
    preview_dirty: bool,

    // --- Live Background Daemon Status ---
    daemon_running: bool,
    active_daemon_name: Option<String>,
    last_daemon_poll: Instant,

    // --- Background GIF Export ---
    export_rx: Option<Receiver<ExportEvent>>,
    export_progress: Option<(usize, usize)>,

    // --- Modals & Toasts ---
    share_modal: Option<ShareModalState>,
    import_modal_open: bool,
    import_code_input: String,
    import_error: Option<String>,
    delete_confirm_modal: Option<(i64, String)>,
    toast: Option<(String, Color32, Instant)>,
}

impl AsciiWallApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::apply_studio_theme(&cc.egui_ctx);

        let paths = AppPaths::resolve().expect("Failed to initialize ASCIIWALL app data directory");
        let db = LibraryDb::open(&paths).expect("Failed to open local SQLite library");
        let wallpapers = db.list_wallpapers().unwrap_or_default();

        let daemon_running = is_daemon_running(&paths);
        let active_cfg = if daemon_running {
            read_active_config(&paths)
        } else {
            None
        };
        let active_daemon_name = active_cfg.as_ref().map(|c| c.name.clone());

        // Prefer initializing Studio from the currently active live wallpaper (if any) so UI controls
        // like Live FPS and Battery Saver ALWAYS match what is actually running on the desktop!
        let (editing_id, wallpaper_name, settings, source_image, source_png) =
            if let Some(cfg) = active_cfg.as_ref() {
                if let Ok((img, png)) = load_image_from_path(std::path::Path::new(&cfg.source_image_path)) {
                    (
                        cfg.wallpaper_id,
                        cfg.name.clone(),
                        cfg.settings.clone(),
                        img,
                        png,
                    )
                } else if let Some(first) = wallpapers.first() {
                    match db.load_source_image(first.id) {
                        Ok((img, png)) => (
                            Some(first.id),
                            first.name.clone(),
                            first.settings.clone(),
                            img,
                            png,
                        ),
                        Err(_) => {
                            let (img, png) = normalize_source_image(generate_ginkgo_sample());
                            (
                                None,
                                "Autumn Ginkgo".to_string(),
                                WallpaperSettings::default_ginkgo_preset(),
                                img,
                                png,
                            )
                        }
                    }
                } else {
                    let (img, png) = normalize_source_image(generate_ginkgo_sample());
                    (
                        None,
                        "Autumn Ginkgo".to_string(),
                        WallpaperSettings::default_ginkgo_preset(),
                        img,
                        png,
                    )
                }
            } else if let Some(first) = wallpapers.first() {
                match db.load_source_image(first.id) {
                    Ok((img, png)) => (
                        Some(first.id),
                        first.name.clone(),
                        first.settings.clone(),
                        img,
                        png,
                    ),
                    Err(_) => {
                        let (img, png) = normalize_source_image(generate_ginkgo_sample());
                        (
                            None,
                            "Autumn Ginkgo".to_string(),
                            WallpaperSettings::default(),
                            img,
                            png,
                        )
                    }
                }
            } else {
                let (img, png) = normalize_source_image(generate_ginkgo_sample());
                (
                    None,
                    "Autumn Ginkgo".to_string(),
                    WallpaperSettings::default_ginkgo_preset(),
                    img,
                    png,
                )
            };

        let now = Instant::now();
        Self {
            paths,
            db,
            wallpapers,
            thumb_textures: HashMap::new(),

            active_view: ActiveView::Wallpapers,
            inspector_tab: InspectorTab::Tone,
            vault_filter: VaultFilter::All,
            search_query: String::new(),

            editing_id,
            wallpaper_name,
            source_image,
            source_png,
            settings,
            preview_playing: true,
            preview_phase: 0.0,
            last_frame_time: now,
            last_preview_render: now - Duration::from_secs(1),
            renderer: AsciiRenderer::new(),
            box_scratch: Vec::new(),
            preview_rgba: Vec::new(),
            preview_texture: None,
            preview_dirty: true,

            daemon_running,
            active_daemon_name,
            last_daemon_poll: now,

            export_rx: None,
            export_progress: None,

            share_modal: None,
            import_modal_open: false,
            import_code_input: String::new(),
            import_error: None,
            delete_confirm_modal: None,
            toast: None,
        }
    }

    fn set_toast(&mut self, msg: impl Into<String>, color: Color32) {
        self.toast = Some((msg.into(), color, Instant::now()));
    }

    fn refresh_library(&mut self) {
        if let Ok(list) = self.db.list_wallpapers() {
            self.wallpapers = list;
        }
    }

    fn poll_daemon_status(&mut self) {
        if self.last_daemon_poll.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.last_daemon_poll = Instant::now();
        self.daemon_running = is_daemon_running(&self.paths);
        self.active_daemon_name = if self.daemon_running {
            read_active_config(&self.paths).map(|c| c.name)
        } else {
            None
        };
    }

    fn poll_export_events(&mut self) {
        let mut finished = false;
        let mut pending_toast: Option<(String, Color32)> = None;
        if let Some(rx) = &self.export_rx {
            while let Ok(ev) = rx.try_recv() {
                match ev {
                    ExportEvent::Progress(p) => {
                        self.export_progress = Some((p.current_frame, p.total_frames));
                    }
                    ExportEvent::Done(path) => {
                        finished = true;
                        let fname = path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("export.gif");
                        pending_toast = Some((format!("Exported GIF: {fname}"), theme::STATUS_MINT));
                    }
                    ExportEvent::Error(err) => {
                        finished = true;
                        pending_toast =
                            Some((format!("GIF export failed: {err}"), theme::STATUS_CORAL));
                    }
                }
            }
        }
        if finished {
            self.export_rx = None;
            self.export_progress = None;
        }
        if let Some((msg, color)) = pending_toast {
            self.set_toast(msg, color);
        }
    }

    fn import_image_dialog(&mut self) {
        let picked = rfd::FileDialog::new()
            .set_title("Import Image (PNG / JPEG / WebP)")
            .add_filter("Images", &["png", "jpg", "jpeg", "webp"])
            .pick_file();

        if let Some(path) = picked {
            self.load_image_file(&path);
        }
    }

    fn load_image_file(&mut self, path: &std::path::Path) {
        match load_image_from_path(path) {
            Ok((img, png)) => {
                self.source_image = img;
                self.source_png = png;
                self.editing_id = None;
                // Always reset style/color settings to clean defaults for a newly imported image!
                self.settings = WallpaperSettings::default();
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    self.wallpaper_name = stem.to_string();
                }
                self.renderer.invalidate_image();
                self.preview_dirty = true;
                self.active_view = ActiveView::Studio;
                self.set_toast("Imported image with clean default colors", theme::STATUS_MINT);
            }
            Err(err) => self.set_toast(err, theme::STATUS_CORAL),
        }
    }

    fn save_current_to_library(&mut self, as_new: bool) {
        let name = if self.wallpaper_name.trim().is_empty() {
            "Untitled ASCII".to_string()
        } else {
            self.wallpaper_name.trim().to_string()
        };
        let thumb = match render_thumbnail_png(&self.source_image, &self.settings) {
            Ok(bytes) => bytes,
            Err(err) => {
                self.set_toast(err, theme::STATUS_CORAL);
                return;
            }
        };

        let result = if !as_new {
            if let Some(id) = self.editing_id {
                self.db
                    .update_wallpaper(id, &name, &self.settings, &self.source_png, &thumb)
                    .map(|()| id)
            } else {
                self.db
                    .insert_wallpaper(&name, &self.settings, &self.source_png, &thumb)
            }
        } else {
            self.db
                .insert_wallpaper(&name, &self.settings, &self.source_png, &thumb)
        };

        match result {
            Ok(id) => {
                self.editing_id = Some(id);
                self.thumb_textures.remove(&id);
                self.refresh_library();
                self.set_toast(format!("Saved \"{name}\" to Wallpapers"), theme::STATUS_MINT);
            }
            Err(err) => self.set_toast(err, theme::STATUS_CORAL),
        }
    }

    fn apply_current_as_live(&mut self) {
        let name = if self.wallpaper_name.trim().is_empty() {
            "Untitled ASCII".to_string()
        } else {
            self.wallpaper_name.trim().to_string()
        };
        match apply_live_wallpaper(
            &self.paths,
            self.editing_id,
            &name,
            &self.settings,
            &self.source_png,
        ) {
            Ok(()) => {
                #[cfg(target_os = "macos")]
                {
                    self.daemon_running = true;
                    self.active_daemon_name = Some(name.clone());
                    self.set_toast(
                        format!("Live wallpaper active: \"{name}\" — safe to close window"),
                        theme::STATUS_MINT,
                    );
                }
                #[cfg(not(target_os = "macos"))]
                {
                    self.set_toast(
                        format!("Applied desktop wallpaper: \"{name}\""),
                        theme::STATUS_MINT,
                    );
                }
            }
            Err(err) => self.set_toast(err, theme::STATUS_CORAL),
        }
    }

    fn apply_record_as_live(&mut self, rec: &WallpaperRecord) {
        match self.db.load_source_image(rec.id) {
            Ok((_, source_png)) => {
                match apply_live_wallpaper(
                    &self.paths,
                    Some(rec.id),
                    &rec.name,
                    &rec.settings,
                    &source_png,
                ) {
                    Ok(()) => {
                        #[cfg(target_os = "macos")]
                        {
                            self.daemon_running = true;
                            self.active_daemon_name = Some(rec.name.clone());
                            self.set_toast(
                                format!("Live wallpaper active: \"{}\"", rec.name),
                                theme::STATUS_MINT,
                            );
                        }
                        #[cfg(not(target_os = "macos"))]
                        {
                            self.set_toast(
                                format!("Applied desktop wallpaper: \"{}\"", rec.name),
                                theme::STATUS_MINT,
                            );
                        }
                    }
                    Err(err) => self.set_toast(err, theme::STATUS_CORAL),
                }
            }
            Err(err) => self.set_toast(err, theme::STATUS_CORAL),
        }
    }

    fn open_record_in_studio(&mut self, rec: &WallpaperRecord) {
        match self.db.load_source_image(rec.id) {
            Ok((img, png)) => {
                self.editing_id = Some(rec.id);
                self.wallpaper_name = rec.name.clone();
                self.settings = rec.settings.clone();
                self.source_image = img;
                self.source_png = png;
                self.renderer.invalidate_image();
                self.preview_dirty = true;
                self.active_view = ActiveView::Studio;
            }
            Err(err) => self.set_toast(err, theme::STATUS_CORAL),
        }
    }

    fn start_gif_export(&mut self) {
        if self.export_rx.is_some() {
            return;
        }
        let default_name = format!(
            "{}.gif",
            self.wallpaper_name
                .trim()
                .to_lowercase()
                .replace(' ', "_")
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .collect::<String>()
        );
        let default_name = if default_name == ".gif" {
            "ascii_wallpaper.gif".to_string()
        } else {
            default_name
        };

        let Some(out_path) = rfd::FileDialog::new()
            .set_title("Export Animated GIF")
            .set_file_name(&default_name)
            .add_filter("Animated GIF", &["gif"])
            .save_file()
        else {
            return;
        };

        let img = self.source_image.clone();
        let settings = self.settings.clone();
        let (tx, rx) = mpsc::channel();
        self.export_rx = Some(rx);
        self.export_progress = Some((0, 1));

        std::thread::spawn(move || {
            let res = export_animated_gif(&img, &settings, &out_path, |progress| {
                let _ = tx.send(ExportEvent::Progress(progress));
            });
            match res {
                Ok(()) => {
                    let _ = tx.send(ExportEvent::Done(out_path));
                }
                Err(err) => {
                    let _ = tx.send(ExportEvent::Error(err));
                }
            }
        });
    }

    fn open_share_modal_for_current(&mut self) {
        let name = if self.wallpaper_name.trim().is_empty() {
            "ASCII Wallpaper"
        } else {
            self.wallpaper_name.trim()
        };
        let full = encode_full_share_code(name, &self.settings, &self.source_image);
        let preset = encode_preset_code(&self.settings);
        match (full, preset) {
            (Ok(full_code), Ok(preset_code)) => {
                self.share_modal = Some(ShareModalState {
                    full_code,
                    preset_code,
                    title: name.to_string(),
                });
            }
            (Err(e), _) | (_, Err(e)) => self.set_toast(e, theme::STATUS_CORAL),
        }
    }

    fn open_share_modal_for_record(&mut self, rec: &WallpaperRecord) {
        match self.db.load_source_image(rec.id) {
            Ok((img, _)) => {
                let full = encode_full_share_code(&rec.name, &rec.settings, &img);
                let preset = encode_preset_code(&rec.settings);
                match (full, preset) {
                    (Ok(full_code), Ok(preset_code)) => {
                        self.share_modal = Some(ShareModalState {
                            full_code,
                            preset_code,
                            title: rec.name.clone(),
                        });
                    }
                    (Err(e), _) | (_, Err(e)) => self.set_toast(e, theme::STATUS_CORAL),
                }
            }
            Err(err) => self.set_toast(err, theme::STATUS_CORAL),
        }
    }

    fn update_preview_texture(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        let is_animated = self.preview_playing && self.settings.animation.is_animated();
        let target_fps = self.settings.live_fps.clamp(6, 30) as f32;
        let frame_interval = Duration::from_secs_f32(1.0 / target_fps);

        if is_animated && now.duration_since(self.last_preview_render) >= frame_interval {
            let dt = now.duration_since(self.last_frame_time).as_secs_f32().min(0.2);
            self.last_frame_time = now;
            let cycle_secs = self.settings.animation_cycle_secs();
            self.preview_phase = (self.preview_phase + dt / cycle_secs).rem_euclid(1.0);
            self.preview_dirty = true;
        }

        if self.preview_dirty {
            self.last_preview_render = now;
            self.preview_dirty = false;
            // High-DPI crisp Studio preview (1440x810 instead of blurry 960x540!)
            let pw = 1440u32;
            let ph = 810u32;
            self.renderer.render_canvas_rgba(
                &self.source_image,
                &self.settings,
                pw,
                ph,
                self.preview_phase,
                &mut self.box_scratch,
                &mut self.preview_rgba,
            );
            let color_img =
                ColorImage::from_rgba_unmultiplied([pw as usize, ph as usize], &self.preview_rgba);
            if let Some(tex) = &mut self.preview_texture {
                tex.set(color_img, TextureOptions::LINEAR);
            } else {
                self.preview_texture =
                    Some(ctx.load_texture("studio_preview", color_img, TextureOptions::LINEAR));
            }
        }

        if is_animated && self.active_view == ActiveView::Studio {
            ctx.request_repaint_after(frame_interval);
        }
    }

    fn ensure_thumb_texture(
        &mut self,
        ctx: &egui::Context,
        rec: &WallpaperRecord,
    ) -> Option<egui::TextureId> {
        if let Some(tex) = self.thumb_textures.get(&rec.id) {
            return Some(tex.id());
        }
        let img = image::load_from_memory(&rec.thumbnail_png).ok()?.to_rgba8();
        let (w, h) = img.dimensions();
        let color_img = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], img.as_raw());
        let handle = ctx.load_texture(
            format!("thumb_{}", rec.id),
            color_img,
            TextureOptions::LINEAR,
        );
        let id = handle.id();
        self.thumb_textures.insert(rec.id, handle);
        Some(id)
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if let Some(first) = dropped.first() {
            self.load_image_file(first);
        }
    }

    /// Original sleek vertical navigation rail on the left (distinct creative-instrument silhouette).
    fn render_left_rail(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("studio_rail")
            .resizable(false)
            .exact_size(76.0)
            .size_range(76.0..=76.0)
            .frame(
                Frame::new()
                    .fill(theme::BG_RAIL)
                    .inner_margin(Margin::symmetric(10, 14))
                    .stroke(Stroke::new(1.0, theme::BORDER_HAIRLINE)),
            )
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    // Minimal borderless floating brand emblem (clearly a logo, not a button)
                    let (mark_rect, mark_resp) =
                        ui.allocate_exact_size(Vec2::new(40.0, 26.0), Sense::click());
                    let pattern = [
                        [1, 1, 0, 1],
                        [1, 0, 1, 1],
                        [0, 1, 1, 0],
                    ];
                    let start_x = mark_rect.center().x - 10.5;
                    let start_y = mark_rect.center().y - 7.5;
                    for (r, row) in pattern.iter().enumerate() {
                        for (c, &on) in row.iter().enumerate() {
                            let dot = egui::Rect::from_min_size(
                                egui::pos2(start_x + c as f32 * 6.0, start_y + r as f32 * 6.0),
                                Vec2::splat(3.6),
                            );
                            let col = if on == 1 {
                                if r == 0 && c == 3 {
                                    theme::ACCENT_SUNSET
                                } else {
                                    theme::ACCENT_DUSK
                                }
                            } else {
                                theme::BORDER_HAIRLINE
                            };
                            ui.painter().rect_filled(dot, 1.0, col);
                        }
                    }
                    if mark_resp
                        .on_hover_text("ASCIIWALL — Go to Wallpapers")
                        .clicked()
                    {
                        self.active_view = ActiveView::Wallpapers;
                    }

                    ui.add_space(2.0);
                    ui.label(
                        RichText::new("ASCIIWALL")
                            .monospace()
                            .size(8.5)
                            .strong()
                            .color(theme::TEXT_MUTED),
                    );

                    ui.add_space(18.0);

                    // Primary Navigation Buttons (Wallpapers first as default landing page)
                    rail_button(
                        ui,
                        RailIcon::Vault,
                        "Home",
                        self.active_view == ActiveView::Wallpapers,
                        || {
                            self.active_view = ActiveView::Wallpapers;
                        },
                    );
                    ui.add_space(6.0);
                    rail_button(
                        ui,
                        RailIcon::Studio,
                        "Studio",
                        self.active_view == ActiveView::Studio,
                        || {
                            self.active_view = ActiveView::Studio;
                            self.preview_dirty = true;
                        },
                    );

                    ui.add_space(12.0);
                    ui.separator();
                    ui.add_space(10.0);

                    rail_button(ui, RailIcon::Import, "Image", false, || {
                        self.import_image_dialog();
                    });
                    ui.add_space(6.0);
                    rail_button(ui, RailIcon::Code, "Code", false, || {
                        self.import_modal_open = true;
                        self.import_error = None;
                    });
                });

                // Bottom live wallpaper status indicator
                ui.with_layout(Layout::bottom_up(Align::Center), |ui| {
                    if self.daemon_running {
                        if ui
                            .add_sized(
                                [54.0, 24.0],
                                egui::Button::new(
                                    RichText::new("Stop")
                                        .size(10.5)
                                        .color(theme::STATUS_CORAL),
                                )
                                .fill(theme::BG_CONTROL)
                                .corner_radius(CornerRadius::same(6)),
                            )
                            .on_hover_text("Stop the background live wallpaper daemon")
                            .clicked()
                        {
                            let _ = stop_live_wallpaper(&self.paths);
                            self.daemon_running = false;
                            self.active_daemon_name = None;
                            self.set_toast("Background wallpaper stopped", theme::TEXT_SECONDARY);
                        }

                        ui.add_space(4.0);
                        let active_name = self.active_daemon_name.as_deref().unwrap_or("Active");
                        Frame::new()
                            .fill(theme::STATUS_MINT_BG)
                            .stroke(Stroke::new(1.0, Color32::from_rgb(44, 108, 78)))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(6, 5))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new("● LIVE")
                                        .monospace()
                                        .size(9.5)
                                        .strong()
                                        .color(theme::STATUS_MINT),
                                )
                                .on_hover_text(format!(
                                    "Running in background: {active_name}\nNo Dock icon when Studio is closed."
                                ));
                            });
                    } else {
                        Frame::new()
                            .fill(theme::BG_PANEL)
                            .stroke(Stroke::new(1.0, theme::BORDER_HAIRLINE))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(6, 5))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new("o IDLE")
                                        .monospace()
                                        .size(9.5)
                                        .color(theme::TEXT_MUTED),
                                )
                                .on_hover_text("Live wallpaper daemon is currently off");
                            });
                    }
                });
            });
    }

    fn render_studio_view(&mut self, ui: &mut egui::Ui) {
        // Hard-locked Right Tabbed Inspector Panel (zero width jitter across tabs!)
        const INSPECTOR_WIDTH: f32 = 352.0;
        const INNER_W: f32 = 320.0; // 352 - 16*2 margins

        egui::Panel::right("studio_inspector")
            .resizable(false)
            .exact_size(INSPECTOR_WIDTH)
            .size_range(INSPECTOR_WIDTH..=INSPECTOR_WIDTH)
            .frame(
                Frame::new()
                    .fill(theme::BG_PANEL)
                    .inner_margin(Margin::symmetric(16, 14))
                    .stroke(Stroke::new(1.0, theme::BORDER_HAIRLINE)),
            )
            .show(ui, |ui| {
                ui.set_min_width(INNER_W);
                ui.set_max_width(INNER_W);
                ui.style_mut().spacing.slider_width = 132.0;

                // 4 Crisp Rounded Inspector Tabs (locked equal widths)
                Frame::new()
                    .fill(theme::BG_VOID)
                    .stroke(Stroke::new(1.0, theme::BORDER_HAIRLINE))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::same(3))
                    .show(ui, |ui| {
                        ui.set_min_width(INNER_W - 8.0);
                        ui.set_max_width(INNER_W - 8.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 3.0;
                            let tab_w = (INNER_W - 8.0 - 9.0) / 4.0;
                            let tabs = [
                                (InspectorTab::Tone, "Tone"),
                                (InspectorTab::Frame, "Frame"),
                                (InspectorTab::Motion, "Motion"),
                                (InspectorTab::Export, "Export"),
                            ];
                            for (tab, label) in tabs {
                                let active = self.inspector_tab == tab;
                                let btn = egui::Button::new(
                                    RichText::new(label).size(12.0).strong().color(if active {
                                        theme::ACCENT_DUSK_TEXT
                                    } else {
                                        theme::TEXT_SECONDARY
                                    }),
                                )
                                .fill(if active {
                                    theme::ACCENT_DUSK_SOFT
                                } else {
                                    Color32::TRANSPARENT
                                })
                                .stroke(if active {
                                    Stroke::new(1.0, theme::ACCENT_DUSK)
                                } else {
                                    Stroke::NONE
                                })
                                .corner_radius(CornerRadius::same(6));
                                if ui.add_sized([tab_w, 26.0], btn).clicked() {
                                    self.inspector_tab = tab;
                                }
                            }
                        });
                    });

                ui.add_space(12.0);

                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .show(ui, |ui| {
                        ui.set_min_width(INNER_W);
                        ui.set_max_width(INNER_W);
                        let mut changed = false;

                        match self.inspector_tab {
                            InspectorTab::Tone => {
                                group_card(ui, INNER_W, "LUMINANCE & GLOW", |ui| {
                                    if slider_row(ui, "Exposure", &mut self.settings.exposure, 0.4..=2.6, "x") {
                                        changed = true;
                                    }
                                    if slider_row(ui, "Contrast", &mut self.settings.contrast, 0.5..=2.4, "x") {
                                        changed = true;
                                    }
                                    if slider_row(ui, "Brightness", &mut self.settings.brightness, -0.35..=0.35, "") {
                                        changed = true;
                                    }
                                    if slider_row(ui, "Black Floor", &mut self.settings.dark_threshold, 0.0..=0.38, "") {
                                        changed = true;
                                    }
                                    if slider_row(ui, "Phosphor Glow", &mut self.settings.glow, 0.0..=1.0, "") {
                                        changed = true;
                                    }
                                });

                                ui.add_space(10.0);

                                group_card(ui, INNER_W, "BACKGROUND", |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new("Backdrop")
                                                .size(12.0)
                                                .color(theme::TEXT_SECONDARY),
                                        );
                                        if ui
                                            .color_edit_button_srgb(&mut self.settings.bg_color)
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            if ui
                                                .small_button("Pure Black")
                                                .on_hover_text("Reset background to #000000")
                                                .clicked()
                                            {
                                                self.settings.bg_color = [0, 0, 0];
                                                changed = true;
                                            }
                                        });
                                    });

                                    let mut bg_r = self.settings.bg_color[0] as f32;
                                    let mut bg_g = self.settings.bg_color[1] as f32;
                                    let mut bg_b = self.settings.bg_color[2] as f32;
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new("RGB")
                                                .monospace()
                                                .size(11.0)
                                                .color(theme::TEXT_MUTED),
                                        );
                                        if ui
                                            .add(egui::DragValue::new(&mut bg_r).range(0.0..=255.0).prefix("R "))
                                            .changed()
                                        {
                                            self.settings.bg_color[0] = bg_r as u8;
                                            changed = true;
                                        }
                                        if ui
                                            .add(egui::DragValue::new(&mut bg_g).range(0.0..=255.0).prefix("G "))
                                            .changed()
                                        {
                                            self.settings.bg_color[1] = bg_g as u8;
                                            changed = true;
                                        }
                                        if ui
                                            .add(egui::DragValue::new(&mut bg_b).range(0.0..=255.0).prefix("B "))
                                            .changed()
                                        {
                                            self.settings.bg_color[2] = bg_b as u8;
                                            changed = true;
                                        }
                                    });
                                });

                                ui.add_space(10.0);

                                group_card(ui, INNER_W, "GLYPH COLOR", |ui| {
                                    let mode_w = ((ui.available_width() - 12.0) / 3.0).max(70.0);
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        for &mode in ColorMode::ALL {
                                            let selected = self.settings.color_mode == mode;
                                            let btn = egui::Button::new(
                                                RichText::new(match mode {
                                                    ColorMode::Original => "Original",
                                                    ColorMode::Tinted => "Tinted",
                                                    ColorMode::Duotone => "Duotone",
                                                })
                                                .size(11.5)
                                                .color(if selected {
                                                    theme::ACCENT_DUSK_TEXT
                                                } else {
                                                    theme::TEXT_SECONDARY
                                                }),
                                            )
                                            .fill(if selected {
                                                theme::ACCENT_DUSK_SOFT
                                            } else {
                                                theme::BG_CONTROL
                                            })
                                            .stroke(Stroke::new(
                                                1.0,
                                                if selected {
                                                    theme::ACCENT_DUSK
                                                } else {
                                                    theme::BORDER_HAIRLINE
                                                },
                                            ));
                                            if ui.add_sized([mode_w, 26.0], btn).clicked() {
                                                self.settings.color_mode = mode;
                                                changed = true;
                                            }
                                        }
                                    });

                                    ui.add_space(4.0);
                                    match self.settings.color_mode {
                                        ColorMode::Original => {
                                            if slider_row(ui, "Hue Shift", &mut self.settings.hue_shift, -180.0..=180.0, "°") {
                                                changed = true;
                                            }
                                            if slider_row(ui, "Saturation", &mut self.settings.saturation, 0.0..=2.0, "x") {
                                                changed = true;
                                            }
                                        }
                                        ColorMode::Tinted => {
                                            ui.horizontal(|ui| {
                                                ui.label(RichText::new("Tint").size(12.0).color(theme::TEXT_SECONDARY));
                                                if ui.color_edit_button_srgb(&mut self.settings.primary_color).changed() {
                                                    changed = true;
                                                }
                                            });
                                            if slider_row(ui, "Strength", &mut self.settings.tint_strength, 0.0..=1.0, "") {
                                                changed = true;
                                            }
                                            if slider_row(ui, "Hue Shift", &mut self.settings.hue_shift, -180.0..=180.0, "°") {
                                                changed = true;
                                            }
                                        }
                                        ColorMode::Duotone => {
                                            ui.horizontal(|ui| {
                                                ui.label(RichText::new("Highlight").size(12.0).color(theme::TEXT_SECONDARY));
                                                if ui.color_edit_button_srgb(&mut self.settings.primary_color).changed() {
                                                    changed = true;
                                                }
                                                ui.add_space(10.0);
                                                ui.label(RichText::new("Shadow").size(12.0).color(theme::TEXT_SECONDARY));
                                                if ui.color_edit_button_srgb(&mut self.settings.secondary_color).changed() {
                                                    changed = true;
                                                }
                                            });
                                        }
                                    }
                                });
                            }

                            InspectorTab::Frame => {
                                group_card(ui, INNER_W, "DESKTOP BOX LAYOUT", |ui| {
                                    ui.label(
                                        RichText::new("Control the centered ASCII box size over your dark screen")
                                            .size(11.0)
                                            .color(theme::TEXT_MUTED),
                                    );
                                    let mut box_pct = self.settings.box_scale * 100.0;
                                    if slider_row(ui, "Box Size", &mut box_pct, 20.0..=100.0, "%") {
                                        self.settings.box_scale = box_pct / 100.0;
                                        changed = true;
                                    }
                                    let mut ox = self.settings.offset_x * 100.0;
                                    if slider_row(ui, "Offset X", &mut ox, -40.0..=40.0, "%") {
                                        self.settings.offset_x = ox / 100.0;
                                        changed = true;
                                    }
                                    let mut oy = self.settings.offset_y * 100.0;
                                    if slider_row(ui, "Offset Y", &mut oy, -40.0..=40.0, "%") {
                                        self.settings.offset_y = oy / 100.0;
                                        changed = true;
                                    }
                                    ui.horizontal(|ui| {
                                        if ui
                                            .checkbox(&mut self.settings.show_box_border, "Box Outline")
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                        if self.settings.show_box_border
                                            && ui
                                                .color_edit_button_srgb(&mut self.settings.box_border_color)
                                                .changed()
                                        {
                                            changed = true;
                                        }
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            if ui.small_button("Center").clicked() {
                                                self.settings.offset_x = 0.0;
                                                self.settings.offset_y = 0.0;
                                                changed = true;
                                            }
                                        });
                                    });
                                });

                                ui.add_space(10.0);

                                group_card(ui, INNER_W, "ASCII GRID & TYPOGRAPHY", |ui| {
                                    let mut cols_f = self.settings.columns as f32;
                                    if slider_row(ui, "Columns", &mut cols_f, 36.0..=260.0, "") {
                                        self.settings.columns = cols_f.round() as u32;
                                        changed = true;
                                    }
                                    let combo_w = (ui.available_width() - 96.0).max(120.0);
                                    ui.horizontal(|ui| {
                                        ui.allocate_ui(Vec2::new(88.0, 20.0), |ui| {
                                            ui.label(RichText::new("Glyph Set").size(12.0).color(theme::TEXT_SECONDARY));
                                        });
                                        egui::ComboBox::from_id_salt("ramp_combo")
                                            .selected_text(self.settings.ramp.label())
                                            .width(combo_w)
                                            .show_ui(ui, |ui| {
                                                for &ramp in CharRamp::ALL {
                                                    if ui
                                                        .selectable_value(&mut self.settings.ramp, ramp, ramp.label())
                                                        .changed()
                                                    {
                                                        changed = true;
                                                    }
                                                }
                                            });
                                    });
                                    if ui
                                        .checkbox(&mut self.settings.crisp_bitmap_font, "Pixel 8x8 Bitmap Glyphs")
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                });

                                ui.add_space(10.0);

                                group_card(ui, INNER_W, "AI SUBJECT ISOLATION", |ui| {
                                    let backend = crate::subject_mask::active_backend_label();
                                    if ui
                                        .checkbox(
                                            &mut self.settings.remove_background,
                                            "Remove Background (Local AI)",
                                        )
                                        .on_hover_text(format!(
                                            "Backend: {backend}\nIsolates the main subject and turns the background pure black. 100% local & offline."
                                        ))
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                    if self.settings.remove_background
                                        && slider_row(
                                            ui,
                                            "Edge Cutoff",
                                            &mut self.settings.bg_mask_threshold,
                                            0.08..=0.90,
                                            "",
                                        )
                                    {
                                        changed = true;
                                    }
                                });
                            }

                            InspectorTab::Motion => {
                                group_card(ui, INNER_W, "ORGANIC MOTION", |ui| {
                                    let combo_w = (ui.available_width() - 96.0).max(120.0);
                                    ui.horizontal(|ui| {
                                        ui.allocate_ui(Vec2::new(88.0, 20.0), |ui| {
                                            ui.label(RichText::new("Effect").size(12.0).color(theme::TEXT_SECONDARY));
                                        });
                                        egui::ComboBox::from_id_salt("anim_combo")
                                            .selected_text(self.settings.animation.label())
                                            .width(combo_w)
                                            .show_ui(ui, |ui| {
                                                for &mode in AnimationMode::ALL {
                                                    if ui
                                                        .selectable_value(
                                                            &mut self.settings.animation,
                                                            mode,
                                                            mode.label(),
                                                        )
                                                        .changed()
                                                    {
                                                        self.last_frame_time = Instant::now();
                                                        changed = true;
                                                    }
                                                }
                                            });
                                    });

                                    if self.settings.animation.is_animated() {
                                        if slider_row(ui, "Speed", &mut self.settings.anim_speed, 0.2..=2.2, "x") {
                                            changed = true;
                                        }
                                        if slider_row(ui, "Intensity", &mut self.settings.anim_intensity, 0.0..=1.0, "") {
                                            changed = true;
                                        }
                                        if matches!(
                                            self.settings.animation,
                                            AnimationMode::GlimmerBreeze | AnimationMode::DriftParticles
                                        ) && slider_row(
                                            ui,
                                            "Particles",
                                            &mut self.settings.particle_density,
                                            0.0..=1.0,
                                            "",
                                        ) {
                                            changed = true;
                                        }
                                    }
                                });

                                ui.add_space(10.0);

                                group_card(ui, INNER_W, "BATTERY & BACKGROUND ENGINE", |ui| {
                                    let mut engine_changed = false;
                                    if self.settings.animation.is_animated() {
                                        let mut fps_f = self.settings.live_fps as f32;
                                        if slider_row(ui, "Live FPS", &mut fps_f, 6.0..=30.0, " fps") {
                                            self.settings.live_fps = fps_f.round() as u32;
                                            changed = true;
                                            engine_changed = true;
                                        }
                                    }
                                    if ui
                                        .checkbox(
                                            &mut self.settings.battery_saver,
                                            "Battery Saver (0% CPU when covered)",
                                        )
                                        .changed()
                                    {
                                        changed = true;
                                        engine_changed = true;
                                    }
                                    if engine_changed && self.daemon_running {
                                        patch_live_engine_settings(
                                            &self.paths,
                                            self.settings.live_fps,
                                            self.settings.battery_saver,
                                        );
                                    }
                                    ui.label(
                                        RichText::new(
                                            "Runs invisibly in the background with no Dock icon. Control anytime from the [#] Menu Bar icon. Automatically sleeps when apps cover your desktop.",
                                        )
                                        .size(11.0)
                                        .color(theme::TEXT_MUTED),
                                    );
                                });
                            }

                            InspectorTab::Export => {
                                group_card(ui, INNER_W, "ANIMATED GIF EXPORT", |ui| {
                                    let mut gw = self.settings.gif_width as f32;
                                    if slider_row(ui, "Width", &mut gw, 480.0..=1440.0, " px") {
                                        self.settings.gif_width = ((gw / 32.0).round() as u32) * 32;
                                    }
                                    let mut gfps = self.settings.gif_fps as f32;
                                    if slider_row(ui, "GIF FPS", &mut gfps, 8.0..=24.0, " fps") {
                                        self.settings.gif_fps = gfps.round() as u32;
                                    }
                                    slider_row(
                                        ui,
                                        "Loop Length",
                                        &mut self.settings.gif_duration_secs,
                                        2.0..=8.0,
                                        " s",
                                    );

                                    ui.add_space(6.0);
                                    let full_w = ui.available_width();
                                    let exporting = self.export_rx.is_some();
                                    if ui
                                        .add_enabled(
                                            !exporting,
                                            egui::Button::new(
                                                RichText::new("Export Looping GIF...").strong(),
                                            )
                                            .min_size(Vec2::new(full_w, 32.0))
                                            .fill(theme::ACCENT_SUNSET_SOFT)
                                            .stroke(Stroke::new(1.0, theme::ACCENT_SUNSET)),
                                        )
                                        .clicked()
                                    {
                                        self.start_gif_export();
                                    }

                                    if let Some((cur, total)) = self.export_progress {
                                        let pct = (cur as f32 / total.max(1) as f32).clamp(0.0, 1.0);
                                        ui.add(
                                            egui::ProgressBar::new(pct)
                                                .text(format!("Encoding frame {cur}/{total}")),
                                        );
                                    }
                                });

                                ui.add_space(10.0);

                                group_card(ui, INNER_W, "SHARE & STATIC FALLBACK", |ui| {
                                    let full_w = ui.available_width();
                                    if ui
                                        .add_sized([full_w, 30.0], egui::Button::new("Copy Share Code (AW1 / AWP1)"))
                                        .clicked()
                                    {
                                        self.open_share_modal_for_current();
                                    }
                                    if ui
                                        .add_sized([full_w, 30.0], egui::Button::new("Import Share Code..."))
                                        .clicked()
                                    {
                                        self.import_modal_open = true;
                                        self.import_error = None;
                                    }
                                    if self.editing_id.is_some()
                                        && ui
                                            .add_sized([full_w, 30.0], egui::Button::new("Save as New Copy"))
                                            .clicked()
                                    {
                                        self.save_current_to_library(true);
                                    }
                                    ui.add_space(4.0);
                                    if ui
                                        .add_sized(
                                            [full_w, 30.0],
                                            egui::Button::new("Set Static 4K Desktop Wallpaper"),
                                        )
                                        .on_hover_text("Sets a native static 4K PNG wallpaper with zero background process")
                                        .clicked()
                                    {
                                        match apply_static_os_wallpaper(
                                            &self.paths,
                                            &self.source_image,
                                            &self.settings,
                                        ) {
                                            Ok(()) => {
                                                self.daemon_running = false;
                                                self.active_daemon_name = None;
                                                self.set_toast(
                                                    "Applied static ASCII wallpaper",
                                                    theme::STATUS_MINT,
                                                );
                                            }
                                            Err(err) => self.set_toast(err, theme::STATUS_CORAL),
                                        }
                                    }
                                });
                            }
                        }

                        if changed {
                            self.preview_dirty = true;
                        }
                    });
            });

        // Main Center Stage: Minimal Top Bar + Floating Desktop Monitor Preview + Toast Strip
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(theme::BG_VOID)
                    .inner_margin(Margin::symmetric(20, 16)),
            )
            .show(ui, |ui| {
                ui.set_clip_rect(ui.max_rect());

                // Minimal Floating Studio Header Strip (Import always accessible at the top!)
                let header_w = ui.available_width();
                ui.horizontal(|ui| {
                    let title_w = (header_w - 560.0).clamp(110.0, 175.0);
                    Frame::new()
                        .fill(theme::BG_PANEL)
                        .stroke(Stroke::new(1.0, theme::BORDER_HAIRLINE))
                        .corner_radius(CornerRadius::same(7))
                        .inner_margin(Margin::symmetric(10, 5))
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.wallpaper_name)
                                    .frame(Frame::NONE)
                                    .desired_width(title_w)
                                    .hint_text("Wallpaper title..."),
                            );
                        });

                    ui.add_space(6.0);

                    // Always-accessible Import Image button right at the top of Studio
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("+ Import")
                                    .size(12.0)
                                    .strong()
                                    .color(theme::ACCENT_DUSK_TEXT),
                            )
                            .fill(theme::ACCENT_DUSK_SOFT)
                            .stroke(Stroke::new(1.0, theme::ACCENT_DUSK))
                            .corner_radius(CornerRadius::same(7)),
                        )
                        .on_hover_text("Import a new PNG / JPEG / WebP image (starts with clean default colors)")
                        .clicked()
                    {
                        self.import_image_dialog();
                    }

                    ui.add_space(4.0);

                    // One-click Box Size Quick Chips!
                    for (label, pct) in [("45%", 0.45f32), ("62%", 0.62), ("80%", 0.80), ("100%", 1.0)] {
                        let active = (self.settings.box_scale - pct).abs() < 0.03;
                        let chip = egui::Button::new(
                            RichText::new(label).monospace().size(11.0).color(if active {
                                theme::ACCENT_DUSK_TEXT
                            } else {
                                theme::TEXT_SECONDARY
                            }),
                        )
                        .fill(if active {
                            theme::ACCENT_DUSK_SOFT
                        } else {
                            theme::BG_PANEL
                        })
                        .stroke(Stroke::new(
                            1.0,
                            if active {
                                theme::ACCENT_DUSK
                            } else {
                                theme::BORDER_HAIRLINE
                            },
                        ))
                        .corner_radius(CornerRadius::same(6));
                        if ui.add(chip).on_hover_text("Quick box size preset").clicked() {
                            self.settings.box_scale = pct;
                            self.preview_dirty = true;
                        }
                    }

                    // Right Action Cluster
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if green_wallpaper_button(ui, "Set Wallpaper", false, 12.0, 7)
                            .on_hover_text("Set as live background desktop wallpaper (hidden from Dock)")
                            .clicked()
                        {
                            self.apply_current_as_live();
                        }

                        if ui.button("Save").clicked() {
                            self.save_current_to_library(false);
                        }
                        if ui.button("Share").clicked() {
                            self.open_share_modal_for_current();
                        }
                        let exporting = self.export_rx.is_some();
                        if ui.add_enabled(!exporting, egui::Button::new("GIF")).clicked() {
                            self.start_gif_export();
                        }
                    });
                });

                ui.add_space(14.0);

                // Floating Matte-Black Desktop Monitor Preview Stage (strictly bounded inside available_size)
                let footer_h = 38.0;
                let max_w = (ui.available_width() - 4.0).max(280.0);
                let max_h = (ui.available_height() - footer_h).max(160.0);
                let aspect = 16.0 / 9.0;
                let (pw, ph) = if max_w / max_h > aspect {
                    (max_h * aspect, max_h)
                } else {
                    (max_w, max_w / aspect)
                };

                ui.vertical_centered(|ui| {
                    Frame::new()
                        .fill(Color32::from_rgb(4, 4, 5))
                        .stroke(Stroke::new(1.0, theme::BORDER_ELEVATED))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(6))
                        .show(ui, |ui| {
                            let img_w = (pw - 14.0).max(240.0);
                            let img_h = (ph - 14.0).max(135.0);
                            if let Some(tex) = &self.preview_texture {
                                ui.image(egui::load::SizedTexture::new(
                                    tex.id(),
                                    Vec2::new(img_w, img_h),
                                ));
                            } else {
                                ui.allocate_space(Vec2::new(img_w, img_h));
                            }
                        });
                });

                ui.add_space(10.0);

                // Clean Minimal Telemetry & Toast Strip (zero missing-glyph boxes!)
                ui.horizontal(|ui| {
                    let play_label = if self.preview_playing { "|| Pause" } else { "> Play" };
                    if ui.small_button(play_label).clicked() {
                        self.preview_playing = !self.preview_playing;
                        self.last_frame_time = Instant::now();
                    }
                    if ui
                        .small_button("Reset")
                        .on_hover_text("Restore bright default look")
                        .clicked()
                    {
                        self.settings = WallpaperSettings::default();
                        self.preview_dirty = true;
                    }
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!(
                            "BOX {}%  ·  {} COLS  ·  EXP {:.2}x  ·  {} FPS  ·  DROP PNG/JPG",
                            (self.settings.box_scale * 100.0).round() as u32,
                            self.settings.columns,
                            self.settings.exposure,
                            self.settings.live_fps
                        ))
                        .monospace()
                        .size(10.5)
                        .color(theme::TEXT_MUTED),
                    );

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some((cur, total)) = self.export_progress {
                            let pct = (cur as f32 / total.max(1) as f32).clamp(0.0, 1.0);
                            ui.add(
                                egui::ProgressBar::new(pct)
                                    .desired_width(140.0)
                                    .text(format!("GIF {cur}/{total}")),
                            );
                        } else if let Some((msg, color, when)) = &self.toast {
                            if when.elapsed() < Duration::from_secs(6) {
                                ui.label(RichText::new(msg).size(11.5).color(*color));
                            }
                        }
                    });
                });
            });
    }

    /// Default Wallpapers gallery view (quick wallpaper switching, local SQLite library).
    fn render_wallpapers_view(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(theme::BG_VOID)
                    .inner_margin(Margin::symmetric(24, 18)),
            )
            .show(ui, |ui| {
                // Gallery Header
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Wallpapers")
                            .size(21.0)
                            .strong()
                            .color(theme::TEXT_PRIMARY),
                    );
                    ui.label(
                        RichText::new(format!("{} local", self.wallpapers.len()))
                            .monospace()
                            .size(11.5)
                            .color(theme::TEXT_MUTED),
                    );

                    ui.add_space(16.0);

                    // Rounded Filter Chips
                    for (filter, label) in [
                        (VaultFilter::All, "All"),
                        (VaultFilter::Animated, "Animated"),
                        (VaultFilter::StaticOnly, "Static"),
                        (VaultFilter::Favorites, "★ Saved"),
                    ] {
                        let active = self.vault_filter == filter;
                        let chip = egui::Button::new(RichText::new(label).size(12.0).color(
                            if active {
                                theme::ACCENT_DUSK_TEXT
                            } else {
                                theme::TEXT_SECONDARY
                            },
                        ))
                        .fill(if active {
                            theme::ACCENT_DUSK_SOFT
                        } else {
                            theme::BG_PANEL
                        })
                        .stroke(Stroke::new(
                            1.0,
                            if active {
                                theme::ACCENT_DUSK
                            } else {
                                theme::BORDER_HAIRLINE
                            },
                        ))
                        .corner_radius(CornerRadius::same(14));
                        if ui.add(chip).clicked() {
                            self.vault_filter = filter;
                        }
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("+ Import Image")
                                        .strong()
                                        .color(Color32::WHITE),
                                )
                                .fill(theme::ACCENT_SUNSET)
                                .stroke(Stroke::NONE)
                                .corner_radius(CornerRadius::same(7)),
                            )
                            .clicked()
                        {
                            self.import_image_dialog();
                        }
                        if ui.button("Import Code").clicked() {
                            self.import_modal_open = true;
                            self.import_error = None;
                        }

                        // Compact Search Pill
                        Frame::new()
                            .fill(theme::BG_PANEL)
                            .stroke(Stroke::new(1.0, theme::BORDER_HAIRLINE))
                            .corner_radius(CornerRadius::same(14))
                            .inner_margin(Margin::symmetric(12, 4))
                            .show(ui, |ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.search_query)
                                        .frame(Frame::NONE)
                                        .desired_width(170.0)
                                        .hint_text(
                                            RichText::new("Search wallpapers...").color(theme::TEXT_MUTED),
                                        ),
                                );
                            });
                    });
                });

                ui.add_space(16.0);

                let query = self.search_query.trim().to_lowercase();
                let filtered: Vec<WallpaperRecord> = self
                    .wallpapers
                    .iter()
                    .filter(|w| match self.vault_filter {
                        VaultFilter::All => true,
                        VaultFilter::Animated => w.settings.animation.is_animated(),
                        VaultFilter::StaticOnly => !w.settings.animation.is_animated(),
                        VaultFilter::Favorites => w.favorite,
                    })
                    .filter(|w| query.is_empty() || w.name.to_lowercase().contains(&query))
                    .cloned()
                    .collect();

                if filtered.is_empty() {
                    ui.vertical_centered(|ui| {
                        ui.add_space(110.0);
                        ui.label(
                            RichText::new("No saved wallpapers yet")
                                .size(16.0)
                                .color(theme::TEXT_SECONDARY),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("Drop a PNG/JPG image anywhere or import an AW1 share code.")
                                .size(12.5)
                                .color(theme::TEXT_MUTED),
                        );
                    });
                    return;
                }

                let avail_w = ui.available_width();
                let cols = if avail_w >= 960.0 {
                    3
                } else if avail_w >= 620.0 {
                    2
                } else {
                    1
                };
                let gap = 16.0;
                let card_w = ((avail_w - gap * (cols as f32 - 1.0)) / cols as f32).max(260.0);

                let mut action_apply: Option<WallpaperRecord> = None;
                let mut action_edit: Option<WallpaperRecord> = None;
                let mut action_share: Option<WallpaperRecord> = None;
                let mut action_fav: Option<i64> = None;
                let mut action_delete: Option<(i64, String)> = None;

                egui::ScrollArea::vertical().show(ui, |ui| {
                    for row_chunk in filtered.chunks(cols) {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = gap;
                            for rec in row_chunk {
                                let tex_id = self.ensure_thumb_texture(ctx, rec);
                                Frame::new()
                                    .fill(theme::BG_CARD)
                                    .stroke(Stroke::new(1.0, theme::BORDER_HAIRLINE))
                                    .corner_radius(CornerRadius::same(10))
                                    .inner_margin(Margin::same(10))
                                    .show(ui, |ui| {
                                        let inner_w = card_w - 22.0;
                                        ui.set_min_width(inner_w);
                                        ui.set_max_width(inner_w);

                                        // Explicit vertical stack so card content NEVER overlaps inside parent horizontal row!
                                        ui.vertical(|ui| {
                                            ui.set_width(inner_w);

                                            let thumb_h = (inner_w * 9.0 / 16.0).round();
                                            Frame::new()
                                                .fill(Color32::BLACK)
                                                .corner_radius(CornerRadius::same(7))
                                                .show(ui, |ui| {
                                                    if let Some(tid) = tex_id {
                                                        let resp = ui.add(
                                                            egui::Image::new(
                                                                egui::load::SizedTexture::new(
                                                                    tid,
                                                                    Vec2::new(inner_w, thumb_h),
                                                                ),
                                                            )
                                                            .corner_radius(CornerRadius::same(7))
                                                            .sense(Sense::click()),
                                                        );
                                                        if resp.clicked() {
                                                            action_edit = Some(rec.clone());
                                                        }
                                                    }
                                                });

                                            ui.add_space(8.0);

                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(&rec.name)
                                                        .size(14.0)
                                                        .strong()
                                                        .color(theme::TEXT_PRIMARY),
                                                );
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        let star = if rec.favorite { "★" } else { "☆" };
                                                        let color = if rec.favorite {
                                                            theme::ACCENT_SUNSET
                                                        } else {
                                                            theme::TEXT_MUTED
                                                        };
                                                        if ui
                                                            .add(
                                                                egui::Button::new(
                                                                    RichText::new(star)
                                                                        .size(14.0)
                                                                        .color(color),
                                                                )
                                                                .frame(false),
                                                            )
                                                            .clicked()
                                                        {
                                                            action_fav = Some(rec.id);
                                                        }
                                                    },
                                                );
                                            });

                                            ui.label(
                                                RichText::new(format!(
                                                    "{}% box · {} cols · {}",
                                                    (rec.settings.box_scale * 100.0).round() as u32,
                                                    rec.settings.columns,
                                                    rec.settings.animation.label()
                                                ))
                                                .monospace()
                                                .size(10.5)
                                                .color(theme::TEXT_MUTED),
                                            );

                                            ui.add_space(8.0);

                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 6.0;
                                                ui.spacing_mut().button_padding = egui::vec2(9.0, 5.0);
                                                if green_wallpaper_button(ui, "Set Wallpaper", true, 11.5, 6)
                                                    .on_hover_text("Set as live desktop wallpaper")
                                                    .clicked()
                                                {
                                                    action_apply = Some(rec.clone());
                                                }
                                                if ui.button("Edit").clicked() {
                                                    action_edit = Some(rec.clone());
                                                }
                                                if ui.button("Share").clicked() {
                                                    action_share = Some(rec.clone());
                                                }
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        if ui
                                                            .add(
                                                                egui::Button::new(
                                                                    RichText::new("x")
                                                                        .monospace()
                                                                        .color(theme::TEXT_MUTED),
                                                                )
                                                                .frame(false),
                                                            )
                                                            .on_hover_text("Delete from local library")
                                                            .clicked()
                                                        {
                                                            action_delete = Some((rec.id, rec.name.clone()));
                                                        }
                                                    },
                                                );
                                            });
                                        });
                                    });
                            }
                        });
                        ui.add_space(gap);
                    }
                });

                if let Some(rec) = action_apply {
                    self.apply_record_as_live(&rec);
                }
                if let Some(rec) = action_edit {
                    self.open_record_in_studio(&rec);
                }
                if let Some(rec) = action_share {
                    self.open_share_modal_for_record(&rec);
                }
                if let Some(id) = action_fav {
                    let _ = self.db.toggle_favorite(id);
                    self.refresh_library();
                }
                if let Some((id, name)) = action_delete {
                    self.delete_confirm_modal = Some((id, name));
                }
            });
    }

    fn render_modals(&mut self, ctx: &egui::Context) {
        if let Some(modal) = &self.share_modal {
            let mut keep_open = true;
            let title = format!("Share \"{}\"", modal.title);
            let full_code = modal.full_code.clone();
            let preset_code = modal.preset_code.clone();
            let mut copied_msg: Option<&'static str> = None;

            egui::Window::new(title)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .default_width(520.0)
                .max_width(520.0)
                .open(&mut keep_open)
                .show(ctx, |ui| {
                    ui.label(
                        RichText::new("Full Wallpaper Code (AW1)")
                            .strong()
                            .color(theme::TEXT_PRIMARY),
                    );
                    ui.label(
                        RichText::new(
                            "Includes embedded image + all settings. Paste into Import Code on any computer with zero external files.",
                        )
                        .size(11.5)
                        .color(theme::TEXT_SECONDARY),
                    );
                    ui.add_space(4.0);
                    let mut preview_full = full_code.clone();
                    egui::ScrollArea::vertical()
                        .id_salt("full_code_scroll")
                        .max_height(78.0)
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::multiline(&mut preview_full)
                                    .font(egui::TextStyle::Monospace)
                                    .desired_width(f32::INFINITY)
                                    .interactive(false),
                            );
                        });
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Copy Full Wallpaper Code")
                                    .strong()
                                    .color(Color32::WHITE),
                            )
                            .fill(theme::ACCENT_SUNSET)
                            .stroke(Stroke::NONE),
                        )
                        .clicked()
                    {
                        ctx.copy_text(full_code);
                        copied_msg = Some("Copied full wallpaper code (AW1)");
                    }

                    ui.add_space(12.0);
                    ui.separator();
                    ui.add_space(8.0);

                    ui.label(
                        RichText::new("Style Preset Code (AWP1)")
                            .strong()
                            .color(theme::TEXT_PRIMARY),
                    );
                    ui.label(
                        RichText::new(
                            "Short recipe containing only exposure, colors, box size, and motion settings.",
                        )
                        .size(11.5)
                        .color(theme::TEXT_SECONDARY),
                    );
                    ui.add_space(4.0);
                    let mut preview_preset = preset_code.clone();
                    ui.add(
                        egui::TextEdit::singleline(&mut preview_preset)
                            .font(egui::TextStyle::Monospace)
                            .desired_width(f32::INFINITY)
                            .interactive(false),
                    );
                    if ui.button("Copy Style Preset Code").clicked() {
                        ctx.copy_text(preset_code);
                        copied_msg = Some("Copied style preset code (AWP1)");
                    }
                });

            if let Some(msg) = copied_msg {
                self.set_toast(msg, theme::STATUS_MINT);
            }
            if !keep_open {
                self.share_modal = None;
            }
        }

        if self.import_modal_open {
            let mut open = true;
            let mut do_import = false;
            egui::Window::new("Import Share Code")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .default_width(500.0)
                .max_width(500.0)
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.label(
                        RichText::new(
                            "Paste an AW1:... code to import a complete wallpaper, or AWP1:... to apply a style recipe onto your current image.",
                        )
                        .size(12.0)
                        .color(theme::TEXT_SECONDARY),
                    );
                    ui.add_space(8.0);
                    egui::ScrollArea::vertical()
                        .id_salt("import_code_scroll")
                        .max_height(110.0)
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::multiline(&mut self.import_code_input)
                                    .font(egui::TextStyle::Monospace)
                                    .desired_width(f32::INFINITY)
                                    .desired_rows(4)
                                    .hint_text("AW1:... or AWP1:..."),
                            );
                        });

                    if let Some(err) = &self.import_error {
                        ui.add_space(4.0);
                        ui.label(RichText::new(err).size(12.0).color(theme::STATUS_CORAL));
                    }

                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Import").strong().color(Color32::WHITE),
                                )
                                .fill(theme::ACCENT_SUNSET)
                                .stroke(Stroke::NONE),
                            )
                            .clicked()
                        {
                            do_import = true;
                        }
                        if ui.button("Clear").clicked() {
                            self.import_code_input.clear();
                            self.import_error = None;
                        }
                    });
                });

            if !open {
                self.import_modal_open = false;
            }

            if do_import {
                match decode_share_code(&self.import_code_input) {
                    Ok(DecodedShareCode::FullWallpaper {
                        name,
                        settings,
                        image,
                        source_png,
                    }) => {
                        self.wallpaper_name = name.clone();
                        self.settings = settings;
                        self.source_image = image;
                        self.source_png = source_png;
                        self.editing_id = None;
                        self.renderer.invalidate_image();
                        self.preview_dirty = true;
                        self.save_current_to_library(true);
                        self.active_view = ActiveView::Studio;
                        self.import_code_input.clear();
                        self.import_modal_open = false;
                        self.import_error = None;
                        self.set_toast(
                            format!("Imported \"{name}\" from share code"),
                            theme::STATUS_MINT,
                        );
                    }
                    Ok(DecodedShareCode::StylePreset { settings }) => {
                        self.settings = settings;
                        self.preview_dirty = true;
                        self.active_view = ActiveView::Studio;
                        self.import_code_input.clear();
                        self.import_modal_open = false;
                        self.import_error = None;
                        self.set_toast("Applied style preset code", theme::STATUS_MINT);
                    }
                    Err(err) => {
                        self.import_error = Some(err);
                    }
                }
            }
        }

        if let Some((del_id, del_name)) = self.delete_confirm_modal.clone() {
            let mut open = true;
            let mut confirmed = false;
            let mut cancelled = ctx.input(|i| i.key_pressed(egui::Key::Escape));

            egui::Window::new("Delete Wallpaper")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .default_width(360.0)
                .max_width(360.0)
                .open(&mut open)
                .show(ctx, |ui| {
                    ui.label(
                        RichText::new(format!("Are you sure you want to delete \"{del_name}\"?"))
                            .size(13.0)
                            .strong()
                            .color(theme::TEXT_PRIMARY),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("This will permanently remove it from your local library.")
                            .size(11.5)
                            .color(theme::TEXT_SECONDARY),
                    );
                    ui.add_space(14.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if danger_action_button(ui, "Delete").clicked() {
                            confirmed = true;
                        }
                        if ui.button("Cancel").clicked() {
                            cancelled = true;
                        }
                    });
                });

            if confirmed {
                let _ = self.db.delete_wallpaper(del_id);
                self.thumb_textures.remove(&del_id);
                if self.editing_id == Some(del_id) {
                    self.editing_id = None;
                }
                self.refresh_library();
                self.set_toast(format!("Removed \"{del_name}\""), theme::TEXT_SECONDARY);
                self.delete_confirm_modal = None;
            } else if !open || cancelled {
                self.delete_confirm_modal = None;
            }
        }
    }
}

/// Emerald green primary "Set Wallpaper" button that preserves egui's Peach hover highlight outline!
fn green_wallpaper_button(
    ui: &mut egui::Ui,
    label: &str,
    soft: bool,
    font_size: f32,
    radius: u8,
) -> egui::Response {
    ui.scope(|ui| {
        let r = CornerRadius::same(radius);
        let base_fill = if soft {
            theme::ACTION_GREEN_SOFT
        } else {
            theme::ACTION_GREEN
        };
        let hover_fill = if soft {
            theme::ACTION_GREEN_SOFT_HOVER
        } else {
            theme::ACTION_GREEN_HOVER
        };
        let w = &mut ui.visuals_mut().widgets;
        w.inactive.weak_bg_fill = base_fill;
        w.inactive.bg_fill = base_fill;
        w.inactive.bg_stroke = Stroke::new(1.0, theme::ACTION_GREEN_BORDER);
        w.inactive.fg_stroke = Stroke::new(1.0, Color32::WHITE);
        w.inactive.corner_radius = r;

        w.hovered.weak_bg_fill = hover_fill;
        w.hovered.bg_fill = hover_fill;
        w.hovered.bg_stroke = Stroke::new(1.25, theme::ACCENT_DUSK);
        w.hovered.fg_stroke = Stroke::new(1.0, Color32::WHITE);
        w.hovered.corner_radius = r;

        w.active.weak_bg_fill = theme::ACTION_GREEN_SOFT;
        w.active.bg_fill = theme::ACTION_GREEN_SOFT;
        w.active.bg_stroke = Stroke::new(1.25, theme::ACCENT_DUSK_TEXT);
        w.active.fg_stroke = Stroke::new(1.0, Color32::WHITE);
        w.active.corner_radius = r;

        ui.add(egui::Button::new(
            RichText::new(label)
                .size(font_size)
                .strong()
                .color(Color32::WHITE),
        ))
    })
    .inner
}

/// Destructive crimson confirmation button with matching Peach hover highlight outline.
fn danger_action_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.scope(|ui| {
        let r = CornerRadius::same(6);
        let w = &mut ui.visuals_mut().widgets;
        w.inactive.weak_bg_fill = theme::ACCENT_SUNSET;
        w.inactive.bg_fill = theme::ACCENT_SUNSET;
        w.inactive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(212, 54, 74));
        w.inactive.fg_stroke = Stroke::new(1.0, Color32::WHITE);
        w.inactive.corner_radius = r;

        w.hovered.weak_bg_fill = Color32::from_rgb(206, 36, 58);
        w.hovered.bg_fill = Color32::from_rgb(206, 36, 58);
        w.hovered.bg_stroke = Stroke::new(1.25, theme::ACCENT_DUSK);
        w.hovered.fg_stroke = Stroke::new(1.0, Color32::WHITE);
        w.hovered.corner_radius = r;

        w.active.weak_bg_fill = theme::ACCENT_SUNSET_SOFT;
        w.active.bg_fill = theme::ACCENT_SUNSET_SOFT;
        w.active.bg_stroke = Stroke::new(1.25, theme::ACCENT_DUSK_TEXT);
        w.active.fg_stroke = Stroke::new(1.0, Color32::WHITE);
        w.active.corner_radius = r;

        ui.add(egui::Button::new(
            RichText::new(label)
                .size(12.0)
                .strong()
                .color(Color32::WHITE),
        ))
    })
    .inner
}

impl eframe::App for AsciiWallApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_daemon_status();
        self.poll_export_events();
        self.handle_dropped_files(&ctx);

        if self.active_view == ActiveView::Studio {
            self.update_preview_texture(&ctx);
        }

        self.render_left_rail(ui);

        match self.active_view {
            ActiveView::Wallpapers => self.render_wallpapers_view(&ctx, ui),
            ActiveView::Studio => self.render_studio_view(ui),
        }

        self.render_modals(&ctx);

        if self.export_rx.is_some() {
            ctx.request_repaint_after(Duration::from_millis(80));
        }
    }
}

#[derive(Clone, Copy)]
enum RailIcon {
    Studio,
    Vault,
    Import,
    Code,
}

fn rail_button(
    ui: &mut egui::Ui,
    icon: RailIcon,
    label: &str,
    active: bool,
    on_click: impl FnOnce(),
) {
    let desired = Vec2::new(54.0, 48.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    if resp.clicked() {
        on_click();
    }
    let fill = if active {
        theme::ACCENT_DUSK_SOFT
    } else if resp.hovered() {
        theme::BG_CONTROL
    } else {
        Color32::TRANSPARENT
    };
    let stroke = if active {
        Stroke::new(1.0, theme::ACCENT_DUSK)
    } else {
        Stroke::NONE
    };
    let painter = ui.painter();
    painter.rect_filled(rect, 9.0, fill);
    painter.rect_stroke(rect, 9.0, stroke, egui::StrokeKind::Inside);

    let fg = if active {
        theme::ACCENT_DUSK_TEXT
    } else if resp.hovered() {
        theme::TEXT_PRIMARY
    } else {
        theme::TEXT_SECONDARY
    };

    // Crisp vector icon centered at top half of rail button
    let c = egui::pos2(rect.center().x, rect.top() + 18.0);
    let s = Stroke::new(1.5, fg);
    match icon {
        RailIcon::Studio => {
            // Monitor + inner ASCII dot icon
            let mon = egui::Rect::from_center_size(c, Vec2::new(16.0, 11.0));
            painter.rect_stroke(mon, 2.0, s, egui::StrokeKind::Middle);
            painter.rect_filled(egui::Rect::from_center_size(c, Vec2::new(5.0, 4.0)), 1.0, fg);
            painter.line_segment([egui::pos2(c.x - 4.0, mon.bottom() + 2.5), egui::pos2(c.x + 4.0, mon.bottom() + 2.5)], s);
        }
        RailIcon::Vault => {
            // 2x2 gallery grid icon
            for dy in [-4.0f32, 4.0] {
                for dx in [-4.0f32, 4.0] {
                    let sq = egui::Rect::from_center_size(egui::pos2(c.x + dx, c.y + dy), Vec2::splat(5.5));
                    painter.rect_stroke(sq, 1.2, s, egui::StrokeKind::Middle);
                }
            }
        }
        RailIcon::Import => {
            // Crisp plus icon
            painter.line_segment([egui::pos2(c.x - 6.0, c.y), egui::pos2(c.x + 6.0, c.y)], s);
            painter.line_segment([egui::pos2(c.x, c.y - 6.0), egui::pos2(c.x, c.y + 6.0)], s);
        }
        RailIcon::Code => {
            // Crisp < > code brackets
            painter.line_segment([egui::pos2(c.x - 2.5, c.y - 4.5), egui::pos2(c.x - 7.0, c.y)], s);
            painter.line_segment([egui::pos2(c.x - 7.0, c.y), egui::pos2(c.x - 2.5, c.y + 4.5)], s);
            painter.line_segment([egui::pos2(c.x + 2.5, c.y - 4.5), egui::pos2(c.x + 7.0, c.y)], s);
            painter.line_segment([egui::pos2(c.x + 7.0, c.y), egui::pos2(c.x + 2.5, c.y + 4.5)], s);
        }
    }

    painter.text(
        egui::pos2(rect.center().x, rect.bottom() - 11.0),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(10.0),
        fg,
    );
}

fn group_card(ui: &mut egui::Ui, outer_w: f32, title: &str, add_contents: impl FnOnce(&mut egui::Ui)) {
    Frame::new()
        .fill(theme::BG_CARD)
        .stroke(Stroke::new(1.0, theme::BORDER_HAIRLINE))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            let inner_w = (outer_w - 26.0).max(200.0);
            ui.set_min_width(inner_w);
            ui.set_max_width(inner_w);
            ui.vertical(|ui| {
                ui.set_min_width(inner_w);
                ui.set_max_width(inner_w);
                ui.label(
                    RichText::new(title)
                        .monospace()
                        .size(10.0)
                        .strong()
                        .color(theme::TEXT_MUTED),
                );
                ui.add_space(6.0);
                add_contents(ui);
            });
        });
}

fn slider_row(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    suffix: &str,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.allocate_ui(Vec2::new(88.0, 20.0), |ui| {
            ui.label(RichText::new(label).size(12.0).color(theme::TEXT_SECONDARY));
        });
        let slider = egui::Slider::new(value, range)
            .suffix(suffix)
            .max_decimals(2);
        if ui.add(slider).changed() {
            changed = true;
        }
    });
    changed
}
