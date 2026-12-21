use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use image::DynamicImage;

use crate::gif_export::export_static_png;
use crate::model::{ActiveDaemonConfig, WallpaperSettings};
use crate::storage::AppPaths;

/// Check whether the background live wallpaper daemon is currently running.
pub fn is_daemon_running(paths: &AppPaths) -> bool {
    let Some(pid) = read_daemon_pid(&paths.daemon_pid_path) else {
        return false;
    };
    is_pid_alive(pid)
}

/// Read the active wallpaper configuration if any.
pub fn read_active_config(paths: &AppPaths) -> Option<ActiveDaemonConfig> {
    let text = fs::read_to_string(&paths.daemon_config_path).ok()?;
    serde_json::from_str(&text).ok()
}

fn current_exe_fingerprint() -> String {
    let Ok(exe) = std::env::current_exe() else {
        return "unknown".to_string();
    };
    let Ok(meta) = fs::metadata(&exe) else {
        return "unknown".to_string();
    };
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{}:{}", meta.len(), mtime)
}

/// Apply (or hot-reload) a wallpaper on the live desktop wallpaper daemon.
/// The daemon runs as a background macOS Accessory app (no Dock icon, menu bar control,
/// occlusion-culled for minimal battery usage).
pub fn apply_live_wallpaper(
    paths: &AppPaths,
    wallpaper_id: Option<i64>,
    name: &str,
    settings: &WallpaperSettings,
    source_png: &[u8],
) -> Result<(), String> {
    // Write source image atomically
    let tmp_img = paths.data_dir.join("active_source.png.tmp");
    fs::write(&tmp_img, source_png).map_err(|e| format!("Failed to write wallpaper image: {e}"))?;
    fs::rename(&tmp_img, &paths.daemon_source_path)
        .map_err(|e| format!("Failed to swap wallpaper image: {e}"))?;

    let revision = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(1);

    let cfg = ActiveDaemonConfig {
        wallpaper_id,
        name: name.to_string(),
        settings: settings.clone(),
        source_image_path: paths.daemon_source_path.to_string_lossy().to_string(),
        revision,
    };

    let json = serde_json::to_string_pretty(&cfg).map_err(|e| format!("Serialize error: {e}"))?;
    let tmp_cfg = paths.data_dir.join("active_wallpaper.json.tmp");
    fs::write(&tmp_cfg, json).map_err(|e| format!("Failed to write daemon config: {e}"))?;
    fs::rename(&tmp_cfg, &paths.daemon_config_path)
        .map_err(|e| format!("Failed to swap daemon config: {e}"))?;

    let ver_path = paths.data_dir.join("daemon.ver");
    let expected_ver = current_exe_fingerprint();
    let running_ver = fs::read_to_string(&ver_path).unwrap_or_default();

    if is_daemon_running(paths) {
        if running_ver.trim() == expected_ver {
            // Same binary already running -> hot-reloads the new revision automatically!
            return Ok(());
        }
        // Binary was rebuilt/updated -> cleanly restart the background daemon!
        let _ = stop_live_wallpaper(paths);
        std::thread::sleep(std::time::Duration::from_millis(80));
    }

    let _ = fs::write(&ver_path, &expected_ver);

    // Launch detached background daemon
    let exe = std::env::current_exe().map_err(|e| format!("Cannot locate executable: {e}"))?;
    Command::new(exe)
        .arg("--wallpaper-daemon")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to launch background wallpaper engine: {e}"))?;

    Ok(())
}

/// Stop the background live wallpaper daemon cleanly.
pub fn stop_live_wallpaper(paths: &AppPaths) -> Result<(), String> {
    if let Some(pid) = read_daemon_pid(&paths.daemon_pid_path) {
        if is_pid_alive(pid) {
            let _ = Command::new("kill")
                .args(["-TERM", &pid.to_string()])
                .status();
        }
    }
    let _ = fs::remove_file(&paths.daemon_pid_path);
    Ok(())
}

/// Render and apply a static PNG directly to the OS desktop wallpaper (zero background process).
pub fn apply_static_os_wallpaper(
    paths: &AppPaths,
    img: &DynamicImage,
    settings: &WallpaperSettings,
) -> Result<(), String> {
    // Stop live daemon first so the native OS wallpaper is visible
    let _ = stop_live_wallpaper(paths);

    // Use unique filename so macOS refreshes its wallpaper cache immediately
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let out_path = paths.data_dir.join(format!("static_wallpaper_{ts}.png"));
    export_static_png(img, settings, &out_path, 2560, 1440)?;

    // Clean up older static wallpaper files
    if let Ok(entries) = fs::read_dir(&paths.data_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p != out_path {
                if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                    if name.starts_with("static_wallpaper_") && name.ends_with(".png") {
                        let _ = fs::remove_file(p);
                    }
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        let escaped = out_path.to_string_lossy().replace('"', "\\\"");
        let script = format!(
            "tell application \"System Events\" to tell every desktop to set picture to POSIX file \"{escaped}\""
        );
        let status = Command::new("osascript")
            .args(["-e", &script])
            .status()
            .map_err(|e| format!("Failed to run osascript: {e}"))?;
        if !status.success() {
            return Err("macOS denied setting static wallpaper (check System Events permission).".to_string());
        }
    }

    #[cfg(target_os = "windows")]
    {
        let escaped = out_path.to_string_lossy().replace('\'', "''");
        let ps = format!(
            "Add-Type -TypeDefinition 'using System.Runtime.InteropServices; public class W {{ [DllImport(\"user32.dll\", CharSet=CharSet.Auto)] public static extern int SystemParametersInfo(int uAction, int uParam, string lpvParam, int fuWinIni); }}'; [W]::SystemParametersInfo(20, 0, '{escaped}', 3)"
        );
        let status = Command::new("powershell")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps])
            .status()
            .map_err(|e| format!("Failed to set Windows wallpaper: {e}"))?;
        if !status.success() {
            return Err("Windows failed to update desktop wallpaper.".to_string());
        }
    }

    #[cfg(target_os = "linux")]
    {
        let uri = format!("file://{}", out_path.to_string_lossy());
        let gnome_ok = Command::new("gsettings")
            .args(["set", "org.gnome.desktop.background", "picture-uri-dark", &uri])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        let _ = Command::new("gsettings")
            .args(["set", "org.gnome.desktop.background", "picture-uri", &uri])
            .status();
        if !gnome_ok {
            let feh_ok = Command::new("feh")
                .args(["--bg-fill", &out_path.to_string_lossy()])
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !feh_ok {
                return Err("Saved wallpaper PNG, but neither gsettings nor feh was available to apply it automatically.".to_string());
            }
        }
    }

    Ok(())
}

fn read_daemon_pid(pid_path: &Path) -> Option<u32> {
    let text = fs::read_to_string(pid_path).ok()?;
    text.trim().parse::<u32>().ok()
}

fn is_pid_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

// ============================================================================
// macOS Native Background Live Wallpaper Daemon
// - NSApplicationActivationPolicy::Accessory (ZERO Dock icon!)
// - Menu bar status item (Open Studio / Pause / Battery Saver / Quit)
// - Desktop-level NSWindow behind Finder icons on every screen & Space
// - Hardware-composited centered ASCII CALayer (only renders the small box!)
// - Occlusion-culled + Low Power Mode aware for minimal battery drain
// ============================================================================

#[cfg(target_os = "macos")]
pub fn run_wallpaper_daemon() -> Result<(), String> {
    macos_daemon::run()
}

#[cfg(not(target_os = "macos"))]
pub fn run_wallpaper_daemon() -> Result<(), String> {
    Err("Live desktop wallpaper daemon is currently implemented for macOS.".to_string())
}

#[cfg(target_os = "macos")]
mod macos_daemon {
    use std::cell::RefCell;
    use std::fs;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    use image::DynamicImage;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadOnly};
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationOptions, NSApplicationActivationPolicy,
        NSApplicationDelegate, NSBackingStoreType, NSColor, NSMenu, NSMenuItem,
        NSRunningApplication, NSScreen, NSStatusBar, NSStatusItem, NSVariableStatusItemLength,
        NSWindow, NSWindowCollectionBehavior, NSWindowOcclusionState, NSWindowStyleMask,
    };
    use objc2_core_graphics::{
        CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage,
        CGImageAlphaInfo, CGWindowLevelForKey, CGWindowLevelKey,
    };
    use objc2_foundation::{
        MainThreadMarker, NSData, NSObject, NSObjectProtocol, NSPoint, NSProcessInfo, NSRect,
        NSSize, NSString, NSTimer,
    };
    use objc2_quartz_core::{CALayer, CATransaction};

    use crate::ascii_engine::AsciiRenderer;
    use crate::model::{ActiveDaemonConfig, AnimationMode, WallpaperSettings};
    use crate::storage::AppPaths;

    struct ScreenSurface {
        window: Retained<NSWindow>,
        box_layer: Retained<CALayer>,
        screen_w: f64,
        screen_h: f64,
    }

    struct DaemonState {
        paths: AppPaths,
        surfaces: Vec<ScreenSurface>,
        _status_item: Retained<NSStatusItem>,
        title_menu_item: Retained<NSMenuItem>,
        pause_menu_item: Retained<NSMenuItem>,

        config: ActiveDaemonConfig,
        source_img: DynamicImage,
        renderer: AsciiRenderer,
        box_rgba: Vec<u8>,

        paused: bool,
        static_rendered: bool,
        phase: f32,
        last_tick: Instant,
        last_render: Instant,
        last_config_check: Instant,
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "AsciiWallDaemonController"]
        #[ivars = RefCell<Option<DaemonState>>]
        struct DaemonController;

        unsafe impl NSObjectProtocol for DaemonController {}

        unsafe impl NSApplicationDelegate for DaemonController {
            /// Called by macOS LaunchServices when the user clicks ASCIIWALL.app in Finder,
            /// Spotlight, Applications, or Dock while this background daemon is already running.
            #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
            fn application_should_handle_reopen(
                &self,
                _sender: &NSApplication,
                _has_visible_windows: bool,
            ) -> bool {
                self.open_or_focus_studio();
                false
            }
        }

        impl DaemonController {
            #[unsafe(method(onTick:))]
            fn on_tick(&self, _timer: &NSTimer) {
                let mut borrow = self.ivars().borrow_mut();
                if let Some(state) = borrow.as_mut() {
                    state.tick();
                }
            }

            #[unsafe(method(openStudio:))]
            fn open_studio(&self, _sender: Option<&AnyObject>) {
                self.open_or_focus_studio();
            }

            #[unsafe(method(togglePause:))]
            fn toggle_pause(&self, _sender: Option<&AnyObject>) {
                let mut borrow = self.ivars().borrow_mut();
                if let Some(state) = borrow.as_mut() {
                    state.paused = !state.paused;
                    let label = if state.paused {
                        "Resume Animation"
                    } else {
                        "Pause Animation"
                    };
                    state.pause_menu_item.setTitle(&NSString::from_str(label));
                    state.last_tick = Instant::now();
                }
            }

            #[unsafe(method(stopDaemon:))]
            fn stop_daemon(&self, _sender: Option<&AnyObject>) {
                if let Some(state) = self.ivars().borrow().as_ref() {
                    let _ = fs::remove_file(&state.paths.daemon_pid_path);
                }
                let mtm = MainThreadMarker::from(self);
                let app = NSApplication::sharedApplication(mtm);
                app.terminate(None);
            }
        }
    );

    impl DaemonController {
        fn new(mtm: MainThreadMarker) -> Retained<Self> {
            let this = Self::alloc(mtm).set_ivars(RefCell::new(None));
            unsafe { msg_send![super(this), init] }
        }

        /// Focuses an already-running Studio GUI instance if present, or launches a fresh
        /// Studio instance (`open -n` for `.app` bundles so macOS doesn't route back to this daemon).
        fn open_or_focus_studio(&self) {
            let my_pid = std::process::id() as i32;

            // 1. Check if a non-daemon ASCIIWALL Studio GUI process is already running
            let bundle_id = NSString::from_str("com.asciiwall.app");
            let running = NSRunningApplication::runningApplicationsWithBundleIdentifier(&bundle_id);
            for app in running.iter() {
                if app.processIdentifier() != my_pid {
                    let _ = app.unhide();
                    #[allow(deprecated)]
                    let _ = app.activateWithOptions(
                        NSApplicationActivationOptions::ActivateIgnoringOtherApps
                            | NSApplicationActivationOptions::ActivateAllWindows,
                    );
                    return;
                }
            }

            // 2. Otherwise spawn a new Studio GUI instance cleanly
            if let Ok(exe) = std::env::current_exe() {
                if let Some(bundle_path) = exe
                    .parent()
                    .and_then(|p| p.parent())
                    .and_then(|p| p.parent())
                    .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("app"))
                {
                    // `-n` opens a new instance so macOS LaunchServices launches Studio instead of
                    // routing back to this background Accessory daemon!
                    let _ = Command::new("open")
                        .arg("-n")
                        .arg(bundle_path)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn();
                    return;
                }
                let _ = Command::new(exe)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
            }
        }
    }

    impl DaemonState {
        fn tick(&mut self) {
            let now = Instant::now();

            // 1. Hot-reload config periodically (~350ms)
            if now.duration_since(self.last_config_check) >= Duration::from_millis(350) {
                self.last_config_check = now;
                self.check_hot_reload();
            }

            // 2. Skip if paused or static already painted
            if self.paused {
                return;
            }
            if self.config.settings.animation == AnimationMode::Static && self.static_rendered {
                return;
            }

            // 3. Occlusion culling: if desktop is fully covered by other apps, use 0% CPU!
            if self.config.settings.battery_saver {
                let any_visible = self
                    .surfaces
                    .iter()
                    .any(|s| s.window.occlusionState().contains(NSWindowOcclusionState::Visible));
                if !any_visible {
                    self.last_tick = now;
                    return;
                }
            }

            // 4. Power-aware FPS pacing
            let mut target_fps = self.config.settings.live_fps.clamp(6, 30) as f32;
            if self.config.settings.battery_saver
                && NSProcessInfo::processInfo().isLowPowerModeEnabled()
            {
                target_fps = (target_fps * 0.5).max(5.0);
            }
            let min_interval = Duration::from_secs_f32(1.0 / target_fps);
            if self.static_rendered && now.duration_since(self.last_render) < min_interval {
                return;
            }

            let dt = now.duration_since(self.last_tick).as_secs_f32().min(0.25);
            self.last_tick = now;
            self.last_render = now;

            if self.config.settings.animation.is_animated() {
                let speed = self.config.settings.anim_speed.clamp(0.15, 2.5);
                self.phase = (self.phase + dt * speed / 7.5).rem_euclid(1.0);
            } else {
                self.phase = 0.0;
            }

            self.render_and_present();
            self.static_rendered = true;
        }

        fn check_hot_reload(&mut self) {
            let Ok(text) = fs::read_to_string(&self.paths.daemon_config_path) else {
                return;
            };
            let Ok(new_cfg) = serde_json::from_str::<ActiveDaemonConfig>(&text) else {
                return;
            };
            if new_cfg.revision == self.config.revision {
                return;
            }

            if let Ok(img) = image::open(&new_cfg.source_image_path) {
                self.source_img = img;
                self.renderer.invalidate_image();
            }

            self.config = new_cfg;
            self.static_rendered = false;

            let title_text = format!("ASCIIWALL · {}", self.config.name);
            self.title_menu_item.setTitle(&NSString::from_str(&title_text));

            self.update_window_backgrounds_and_layout();
            self.render_and_present();
            self.static_rendered = true;
        }

        fn update_window_backgrounds_and_layout(&mut self) {
            let bg = self.config.settings.bg_color;
            let ns_bg = NSColor::colorWithSRGBRed_green_blue_alpha(
                bg[0] as f64 / 255.0,
                bg[1] as f64 / 255.0,
                bg[2] as f64 / 255.0,
                1.0,
            );

            let grid_aspect = self
                .renderer
                .ensure_grid(&self.source_img, &self.config.settings)
                .image_aspect;

            CATransaction::begin();
            CATransaction::setDisableActions(true);
            for surf in &self.surfaces {
                surf.window.setBackgroundColor(Some(&ns_bg));
                let (bx, by, bw, bh) = AsciiRenderer::compute_box_rect(
                    surf.screen_w.round() as u32,
                    surf.screen_h.round() as u32,
                    grid_aspect,
                    &self.config.settings,
                );
                // Cocoa / CALayer origin is bottom-left, while compute_box_rect y is top-down
                let cocoa_y = surf.screen_h - (by as f64) - (bh as f64);
                surf.box_layer.setFrame(NSRect::new(
                    NSPoint::new(bx as f64, cocoa_y),
                    NSSize::new(bw as f64, bh as f64),
                ));
            }
            CATransaction::commit();
        }

        fn render_and_present(&mut self) {
            // Pick primary surface box dimensions, capped at ~1120px width for crisp low-CPU rendering
            let (ref_w, ref_h) = self
                .surfaces
                .first()
                .map(|s| (s.screen_w.round() as u32, s.screen_h.round() as u32))
                .unwrap_or((1440, 900));

            let grid_aspect = self
                .renderer
                .ensure_grid(&self.source_img, &self.config.settings)
                .image_aspect;
            let (_, _, raw_bw, raw_bh) =
                AsciiRenderer::compute_box_rect(ref_w, ref_h, grid_aspect, &self.config.settings);

            // Cap raster target width so 5K screens remain blazing fast and cool
            let max_box_w = 1120u32;
            let (target_w, target_h) = if raw_bw > max_box_w {
                let scale = max_box_w as f32 / raw_bw as f32;
                (max_box_w, ((raw_bh as f32 * scale).round() as u32).max(64))
            } else {
                (raw_bw.max(64), raw_bh.max(64))
            };

            let (actual_w, actual_h) = self.renderer.render_box_rgba(
                &self.source_img,
                &self.config.settings,
                target_w,
                target_h,
                self.phase,
                &mut self.box_rgba,
            );

            let Some(cg_img) = rgba_to_cgimage(&self.box_rgba, actual_w, actual_h) else {
                return;
            };

            CATransaction::begin();
            CATransaction::setDisableActions(true);
            for surf in &self.surfaces {
                unsafe {
                    let obj: &AnyObject = &*(objc2_core_graphics::CGImage::as_ref(&cg_img)
                        as *const CGImage
                        as *const AnyObject);
                    surf.box_layer.setContents(Some(obj));
                }
            }
            CATransaction::commit();
        }
    }

    fn rgba_to_cgimage(rgba: &[u8], width: u32, height: u32) -> Option<objc2_core_foundation::CFRetained<CGImage>> {
        let data = NSData::with_bytes(rgba);
        let cf_data: &objc2_core_foundation::CFData =
            unsafe { &*(Retained::as_ptr(&data) as *const objc2_core_foundation::CFData) };
        let provider = CGDataProvider::with_cf_data(Some(cf_data))?;
        let color_space = CGColorSpace::new_device_rgb()?;
        let bitmap_info = CGBitmapInfo(CGImageAlphaInfo::PremultipliedLast.0);
        unsafe {
            CGImage::new(
                width as usize,
                height as usize,
                8,
                32,
                (width * 4) as usize,
                Some(&color_space),
                bitmap_info,
                Some(&provider),
                std::ptr::null(),
                true,
                CGColorRenderingIntent::RenderingIntentDefault,
            )
        }
    }

    fn create_screen_surface(
        mtm: MainThreadMarker,
        screen: &NSScreen,
        settings: &WallpaperSettings,
    ) -> ScreenSurface {
        let frame = screen.frame();
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                frame,
                NSWindowStyleMask::Borderless,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        unsafe { window.setReleasedWhenClosed(false) };

        // Place directly at desktop wallpaper level (behind Finder desktop icons)
        let desktop_level = CGWindowLevelForKey(CGWindowLevelKey::DesktopWindowLevelKey) as isize;
        window.setLevel(desktop_level);

        window.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        window.setIgnoresMouseEvents(true);
        window.setOpaque(true);
        window.setHasShadow(false);

        let bg = settings.bg_color;
        let ns_bg = NSColor::colorWithSRGBRed_green_blue_alpha(
            bg[0] as f64 / 255.0,
            bg[1] as f64 / 255.0,
            bg[2] as f64 / 255.0,
            1.0,
        );
        window.setBackgroundColor(Some(&ns_bg));

        let box_layer = CALayer::layer();
        if let Some(content_view) = window.contentView() {
            content_view.setWantsLayer(true);
            if let Some(root_layer) = content_view.layer() {
                root_layer.addSublayer(&box_layer);
            }
        }

        window.orderBack(None);

        ScreenSurface {
            window,
            box_layer,
            screen_w: frame.size.width,
            screen_h: frame.size.height,
        }
    }

    pub fn run() -> Result<(), String> {
        let paths = AppPaths::resolve()?;
        let cfg_text = fs::read_to_string(&paths.daemon_config_path)
            .map_err(|e| format!("No active wallpaper config found: {e}"))?;
        let config: ActiveDaemonConfig =
            serde_json::from_str(&cfg_text).map_err(|e| format!("Invalid daemon config: {e}"))?;
        let source_img = image::open(&config.source_image_path)
            .map_err(|e| format!("Failed to open active wallpaper source image: {e}"))?;

        // Write PID file so Studio GUI can detect/control this background process
        let pid = std::process::id();
        let _ = fs::write(&paths.daemon_pid_path, pid.to_string());

        let mtm = MainThreadMarker::new()
            .ok_or_else(|| "Wallpaper daemon must run on the main thread".to_string())?;

        let app = NSApplication::sharedApplication(mtm);
        // Accessory policy = completely hidden from the Dock & Cmd+Tab!
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

        let controller = DaemonController::new(mtm);
        let delegate_proto = objc2::runtime::ProtocolObject::from_ref(&*controller);
        app.setDelegate(Some(delegate_proto));

        // Build clean minimal Menu Bar item so the user can reopen Studio or pause/stop anytime
        let status_bar = NSStatusBar::systemStatusBar();
        let status_item = status_bar.statusItemWithLength(NSVariableStatusItemLength);
        if let Some(btn) = status_item.button(mtm) {
            btn.setTitle(&NSString::from_str("[#]"));
        }

        let menu = NSMenu::new(mtm);
        let title_str = format!("ASCIIWALL · {}", config.name);
        let title_menu_item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(&title_str),
                None,
                &NSString::from_str(""),
            )
        };
        title_menu_item.setEnabled(false);
        menu.addItem(&title_menu_item);
        menu.addItem(&NSMenuItem::separatorItem(mtm));

        let open_item = unsafe {
            let item = NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str("Open ASCIIWALL Studio"),
                Some(sel!(openStudio:)),
                &NSString::from_str(""),
            );
            item.setTarget(Some(&controller));
            item
        };
        menu.addItem(&open_item);

        let pause_menu_item = unsafe {
            let item = NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str("Pause Animation"),
                Some(sel!(togglePause:)),
                &NSString::from_str(""),
            );
            item.setTarget(Some(&controller));
            item
        };
        menu.addItem(&pause_menu_item);

        menu.addItem(&NSMenuItem::separatorItem(mtm));

        let stop_item = unsafe {
            let item = NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str("Stop Live Wallpaper"),
                Some(sel!(stopDaemon:)),
                &NSString::from_str(""),
            );
            item.setTarget(Some(&controller));
            item
        };
        menu.addItem(&stop_item);

        status_item.setMenu(Some(&menu));

        // Create desktop-level windows across all connected screens
        let screens = NSScreen::screens(mtm);
        let mut surfaces = Vec::new();
        for screen in screens.iter() {
            surfaces.push(create_screen_surface(mtm, &screen, &config.settings));
        }

        let now = Instant::now();
        let mut state = DaemonState {
            paths,
            surfaces,
            _status_item: status_item,
            title_menu_item,
            pause_menu_item,
            config,
            source_img,
            renderer: AsciiRenderer::new(),
            box_rgba: Vec::new(),
            paused: false,
            static_rendered: false,
            phase: 0.0,
            last_tick: now,
            last_render: now - Duration::from_secs(1),
            last_config_check: now,
        };

        state.update_window_backgrounds_and_layout();
        state.render_and_present();
        state.static_rendered = true;

        *controller.ivars().borrow_mut() = Some(state);

        // Low-overhead timer (~20Hz max wakeup, actual rendering throttled to target FPS + occlusion culled)
        let _timer = unsafe {
            NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(
                0.04,
                &controller,
                sel!(onTick:),
                None,
                true,
            )
        };

        app.run();
        Ok(())
    }
}
