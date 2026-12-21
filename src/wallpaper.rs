use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use image::DynamicImage;

use crate::gif_export::export_static_png;
use crate::model::{ActiveDaemonConfig, WallpaperSettings};
use crate::storage::AppPaths;

/// If another ASCIIWALL Studio GUI process is already running, focus it and return `true`.
/// Prevents duplicate Studio windows / Dock icons!
pub fn focus_existing_studio_if_running(paths: &AppPaths) -> bool {
    let my_pid = std::process::id();
    let Some(pid) = read_daemon_pid(&paths.studio_pid_path) else {
        return false;
    };
    if pid == my_pid || !is_pid_alive(pid) {
        return false;
    }
    focus_pid(pid)
}

pub fn register_studio_pid(paths: &AppPaths) {
    let _ = fs::write(&paths.studio_pid_path, std::process::id().to_string());
}

pub fn clear_studio_pid(paths: &AppPaths) {
    if read_daemon_pid(&paths.studio_pid_path) == Some(std::process::id()) {
        let _ = fs::remove_file(&paths.studio_pid_path);
    }
}

#[cfg(target_os = "macos")]
fn focus_pid(pid: u32) -> bool {
    use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};
    if let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid as i32) {
        let _ = app.unhide();
        #[allow(deprecated)]
        let _ = app.activateWithOptions(
            NSApplicationActivationOptions::ActivateIgnoringOtherApps
                | NSApplicationActivationOptions::ActivateAllWindows,
        );
        return true;
    }
    false
}

#[cfg(not(target_os = "macos"))]
fn focus_pid(_pid: u32) -> bool {
    false
}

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

/// Immediately syncs background engine controls (`live_fps`, `battery_saver`) into the running
/// live wallpaper config so changes in Studio take effect right away without requiring a separate Apply!
pub fn patch_live_engine_settings(paths: &AppPaths, live_fps: u32, battery_saver: bool) {
    if !is_daemon_running(paths) {
        return;
    }
    let Some(mut cfg) = read_active_config(paths) else {
        return;
    };
    if cfg.settings.live_fps == live_fps && cfg.settings.battery_saver == battery_saver {
        return;
    }
    cfg.settings.live_fps = live_fps;
    cfg.settings.battery_saver = battery_saver;
    cfg.revision = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(cfg.revision.wrapping_add(1));
    if let Ok(json) = serde_json::to_string_pretty(&cfg) {
        let tmp_cfg = paths.data_dir.join("active_wallpaper.json.tmp");
        if fs::write(&tmp_cfg, json).is_ok() {
            let _ = fs::rename(&tmp_cfg, &paths.daemon_config_path);
        }
    }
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
/// On macOS: runs as a background LSUIElement helper (no Dock icon, menu bar control,
/// occlusion-culled for minimal battery usage).
/// On Windows & Linux: cleanly applies a crisp 1440p static desktop wallpaper until a native
/// live desktop engine is added for those platforms.
pub fn apply_live_wallpaper(
    paths: &AppPaths,
    wallpaper_id: Option<i64>,
    name: &str,
    settings: &WallpaperSettings,
    source_png: &[u8],
) -> Result<(), String> {
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (wallpaper_id, name);
        let img = image::load_from_memory(source_png)
            .map_err(|e| format!("Failed to decode wallpaper image: {e}"))?;
        return apply_static_os_wallpaper(paths, &img, settings);
    }

    #[cfg(target_os = "macos")]
    {
        // Write source image atomically
        let tmp_img = paths.data_dir.join("active_source.png.tmp");
        fs::write(&tmp_img, source_png)
            .map_err(|e| format!("Failed to write wallpaper image: {e}"))?;
        fs::rename(&tmp_img, &paths.daemon_source_path)
            .map_err(|e| format!("Failed to swap wallpaper image: {e}"))?;

        let prev_rev = read_active_config(paths).map(|c| c.revision).unwrap_or(0);
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(1);
        let revision = now_ms.max(prev_rev.saturating_add(1));

        let cfg = ActiveDaemonConfig {
            wallpaper_id,
            name: name.to_string(),
            settings: settings.clone(),
            source_image_path: paths.daemon_source_path.to_string_lossy().to_string(),
            revision,
        };

        let json =
            serde_json::to_string_pretty(&cfg).map_err(|e| format!("Serialize error: {e}"))?;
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
            for _ in 0..10 {
                if !is_daemon_running(paths) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
        }

        let _ = fs::write(&ver_path, &expected_ver);

        // Launch detached background daemon.
        // On macOS, launch the nested `LSUIElement` helper bundle (`ASCIIWALLHelper.app`) via `open -g -n -a`
        // so `launchd` starts it in its OWN separate Process Coalition!
        let exe = std::env::current_exe().map_err(|e| format!("Cannot locate executable: {e}"))?;
        let helper_bundle = exe
            .parent() // Contents/MacOS
            .and_then(|p| p.parent()) // Contents
            .map(|p| p.join("Helpers").join("ASCIIWALLHelper.app"))
            .filter(|p| p.exists());

        if let Some(bundle) = helper_bundle {
            // NOTE: Do NOT pass `-j` (launch hidden) — hiding the helper hides its desktop NSWindow!
            // `-g` launches in background without stealing focus; LaunchServices gives it its own
            // separate coalition (`LSUIElement = true`), so Studio's Dock icon still vanishes cleanly!
            Command::new("open")
                .args(["-g", "-n", "-a"])
                .arg(&bundle)
                .args(["--args", "--wallpaper-daemon"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("Failed to launch background wallpaper helper: {e}"))?;
        } else {
            Command::new(exe)
                .arg("--wallpaper-daemon")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("Failed to launch background wallpaper engine: {e}"))?;
        }

        Ok(())
    }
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
    export_static_png(img, settings, &out_path, 3840, 2160)?;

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
        NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate, NSBackingStoreType,
        NSColor, NSMenu, NSMenuItem, NSScreen, NSStatusBar, NSStatusItem,
        NSVariableStatusItemLength, NSWindow, NSWindowCollectionBehavior, NSWindowOcclusionState,
        NSWindowStyleMask,
    };
    use objc2_core_graphics::{CGWindowLevelForKey, CGWindowLevelKey};
    use objc2_foundation::{
        MainThreadMarker, NSObject, NSObjectProtocol, NSPoint, NSProcessInfo, NSRect, NSSize,
        NSString, NSTimer,
    };
    use objc2_quartz_core::{kCAGravityResizeAspect, CALayer, CATransaction};

    use crate::ascii_engine::AsciiRenderer;
    use crate::model::{ActiveDaemonConfig, AnimationMode, WallpaperSettings};
    use crate::storage::AppPaths;

    #[link(name = "IOSurface", kind = "framework")]
    unsafe extern "C" {
        static kIOSurfaceWidth: *const std::ffi::c_void;
        static kIOSurfaceHeight: *const std::ffi::c_void;
        static kIOSurfaceBytesPerElement: *const std::ffi::c_void;
        static kIOSurfacePixelFormat: *const std::ffi::c_void;
        static kIOSurfaceColorSpace: *const std::ffi::c_void;

        fn IOSurfaceCreate(properties: *const std::ffi::c_void) -> *mut std::ffi::c_void;
        fn IOSurfaceLock(buffer: *mut std::ffi::c_void, options: u32, seed: *mut u32) -> i32;
        fn IOSurfaceUnlock(buffer: *mut std::ffi::c_void, options: u32, seed: *mut u32) -> i32;
        fn IOSurfaceGetBaseAddress(buffer: *mut std::ffi::c_void) -> *mut u8;
        fn IOSurfaceGetBytesPerRow(buffer: *mut std::ffi::c_void) -> usize;
        fn IOSurfaceSetValue(
            buffer: *mut std::ffi::c_void,
            key: *const std::ffi::c_void,
            value: *const std::ffi::c_void,
        );
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(cf: *const std::ffi::c_void);
        fn CFArrayGetCount(the_array: *const std::ffi::c_void) -> isize;
        fn CFArrayGetValueAtIndex(
            the_array: *const std::ffi::c_void,
            idx: isize,
        ) -> *const std::ffi::c_void;
        fn CFDictionaryCreate(
            allocator: *const std::ffi::c_void,
            keys: *const *const std::ffi::c_void,
            values: *const *const std::ffi::c_void,
            num_values: isize,
            key_callbacks: *const std::ffi::c_void,
            value_callbacks: *const std::ffi::c_void,
        ) -> *const std::ffi::c_void;
        fn CFDictionaryGetValue(
            the_dict: *const std::ffi::c_void,
            key: *const std::ffi::c_void,
        ) -> *const std::ffi::c_void;
        fn CFNumberCreate(
            allocator: *const std::ffi::c_void,
            the_type: isize,
            value_ptr: *const std::ffi::c_void,
        ) -> *const std::ffi::c_void;
        fn CFNumberGetValue(
            number: *const std::ffi::c_void,
            the_type: isize,
            value_ptr: *mut std::ffi::c_void,
        ) -> bool;
        static kCFTypeDictionaryKeyCallBacks: u8;
        static kCFTypeDictionaryValueCallBacks: u8;
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct CgPoint {
        x: f64,
        y: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct CgSize {
        width: f64,
        height: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct CgRect {
        origin: CgPoint,
        size: CgSize,
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        static kCGColorSpaceSRGB: *const std::ffi::c_void;
        static kCGWindowLayer: *const std::ffi::c_void;
        static kCGWindowAlpha: *const std::ffi::c_void;
        static kCGWindowOwnerPID: *const std::ffi::c_void;
        static kCGWindowBounds: *const std::ffi::c_void;
        fn CGColorSpaceCreateWithName(name: *const std::ffi::c_void) -> *const std::ffi::c_void;
        fn CGColorSpaceCopyPropertyList(space: *const std::ffi::c_void)
            -> *const std::ffi::c_void;
        fn CGWindowListCopyWindowInfo(
            option: u32,
            relative_to_window: u32,
        ) -> *const std::ffi::c_void;
        fn CGRectMakeWithDictionaryRepresentation(
            dict: *const std::ffi::c_void,
            rect: *mut CgRect,
        ) -> bool;
    }

    /// Zero-copy GPU-accessible macOS `IOSurface` wrapper.
    /// Passing an `IOSurface` directly to `CALayer.setContents` avoids CoreAnimation's
    /// per-frame `CA::Render::copy_image` / `CGContextDrawImage` CPU copies and cuts both
    /// steady-state CPU and RAM dramatically!
    struct OwnedIOSurface(*mut std::ffi::c_void);

    impl OwnedIOSurface {
        fn as_any_object(&self) -> &AnyObject {
            unsafe { &*(self.0 as *const AnyObject) }
        }
    }

    impl Drop for OwnedIOSurface {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0) };
                self.0 = std::ptr::null_mut();
            }
        }
    }

    struct ScreenSurface {
        window: Retained<NSWindow>,
        box_layer: Retained<CALayer>,
        screen_w: f64,
        screen_h: f64,
        backing_scale: f64,
        /// Screen top-left origin in global CoreGraphics display coordinates (top-down from primary display).
        cg_screen_x: f64,
        cg_screen_y: f64,
        /// Exact ASCII box rect in global CoreGraphics display coordinates for accurate occlusion culling.
        cg_box_rect: CgRect,
        occluded: bool,
    }

    struct DaemonState {
        paths: AppPaths,
        surfaces: Vec<ScreenSurface>,
        _status_item: Retained<NSStatusItem>,
        title_menu_item: Retained<NSMenuItem>,
        pause_menu_item: Retained<NSMenuItem>,
        last_title_text: String,

        config: ActiveDaemonConfig,
        source_img: DynamicImage,
        renderer: AsciiRenderer,
        /// Triple-buffered zero-copy GPU `IOSurface` swapchain!
        /// Rendering BGRA directly into the next idle surface delivers exact `6..30 FPS` matching Studio 1:1
        /// with razor-sharp Retina HiDPI, ~40 MB RAM, and zero CoreAnimation CPU image copies!
        swapchain: Vec<OwnedIOSurface>,
        swapchain_dims: (u32, u32),
        swap_idx: usize,
        phase: f32,

        timer: Option<Retained<NSTimer>>,
        timer_interval_secs: f64,

        paused: bool,
        static_rendered: bool,
        last_tick: Instant,
        last_render: Instant,
        last_config_check: Instant,
        last_occlusion_check: Instant,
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
                let desired_interval = {
                    let mut borrow = self.ivars().borrow_mut();
                    borrow.as_mut().and_then(|state| state.tick())
                };
                if let Some(interval) = desired_interval {
                    self.reschedule_timer(interval);
                }
            }

            #[unsafe(method(openStudio:))]
            fn open_studio(&self, _sender: Option<&AnyObject>) {
                self.open_or_focus_studio();
            }

            #[unsafe(method(togglePause:))]
            fn toggle_pause(&self, _sender: Option<&AnyObject>) {
                let desired_interval = {
                    let mut borrow = self.ivars().borrow_mut();
                    borrow.as_mut().map(|state| {
                        state.paused = !state.paused;
                        let label = if state.paused {
                            "Resume Animation"
                        } else {
                            "Pause Animation"
                        };
                        state.pause_menu_item.setTitle(&NSString::from_str(label));
                        let now = Instant::now();
                        state.last_tick = now;
                        state.last_render = now;
                        state.update_menu_title();
                        state.desired_timer_interval()
                    })
                };
                if let Some(interval) = desired_interval {
                    self.reschedule_timer(interval);
                }
            }

            #[unsafe(method(stopDaemon:))]
            fn stop_daemon(&self, _sender: Option<&AnyObject>) {
                if let Some(state) = self.ivars().borrow_mut().as_mut() {
                    if let Some(t) = state.timer.take() {
                        t.invalidate();
                    }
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

        /// Dynamically re-times `NSTimer` to exact `1.0 / live_fps` (or 0.35s idle sleep),
        /// eliminating phase-beating so 6..30 FPS matches Studio accurately while keeping idle wakeups minimal.
        fn reschedule_timer(&self, interval: f64) {
            let mut borrow = self.ivars().borrow_mut();
            let Some(state) = borrow.as_mut() else {
                return;
            };
            if state.timer.is_some() && (state.timer_interval_secs - interval).abs() < 0.001 {
                return;
            }
            if let Some(old) = state.timer.take() {
                old.invalidate();
            }
            let clamped = interval.clamp(1.0 / 30.0, 0.50);
            let timer = unsafe {
                NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(
                    clamped,
                    self,
                    sel!(onTick:),
                    None,
                    true,
                )
            };
            // Tight tolerance during active playback for accurate FPS; generous coalescing when sleeping!
            let tolerance = if clamped >= 0.25 {
                0.05
            } else {
                (clamped * 0.05).min(0.003)
            };
            timer.setTolerance(tolerance);
            state.timer = Some(timer);
            state.timer_interval_secs = clamped;
        }

        /// Opens or focuses the main ASCIIWALL.app Studio bundle cleanly via macOS LaunchServices.
        /// Because the background daemon runs inside the separate `ASCIIWALLHelper.app` (`com.asciiwall.helper`),
        /// plain `open -a <ASCIIWALL.app>` natively focuses the existing Studio window OR launches one
        /// inside the exact pinned Dock icon — NEVER creating duplicate Dock icons!
        fn open_or_focus_studio(&self) {
            if let Ok(paths) = AppPaths::resolve() {
                if super::focus_existing_studio_if_running(&paths) {
                    return;
                }
            }

            if let Ok(exe) = std::env::current_exe() {
                // Case 1: Running from ASCIIWALL.app/Contents/Helpers/ASCIIWALLHelper.app/Contents/MacOS/ascii-wall-helper
                let parent_main_app = exe
                    .ancestors()
                    .find(|p| {
                        p.file_name().and_then(|n| n.to_str()) == Some("ASCIIWALL.app")
                    });

                if let Some(app_bundle) = parent_main_app {
                    let _ = Command::new("open")
                        .arg("-a")
                        .arg(app_bundle)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn();
                    return;
                }

                // Case 2: Running from bare binary during development
                let _ = Command::new(exe)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
            }
        }
    }

    impl DaemonState {
        fn effective_target_fps(&self) -> f32 {
            let mut fps = self.config.settings.live_fps.clamp(6, 30) as f32;
            if self.config.settings.battery_saver
                && NSProcessInfo::processInfo().isLowPowerModeEnabled()
            {
                fps = (fps * 0.5).max(5.0);
            }
            fps
        }

        fn all_screens_occluded(&self) -> bool {
            self.config.settings.battery_saver
                && !self.surfaces.is_empty()
                && self.surfaces.iter().all(|s| s.occluded)
        }

        fn desired_timer_interval(&self) -> f64 {
            if self.paused
                || (self.config.settings.animation == AnimationMode::Static && self.static_rendered)
                || self.all_screens_occluded()
            {
                return 0.35;
            }
            1.0 / (self.effective_target_fps() as f64)
        }

        fn update_menu_title(&mut self) {
            let total = self.surfaces.len();
            let occluded_count = self.surfaces.iter().filter(|s| s.occluded).count();
            let title_text = if self.paused {
                format!("ASCIIWALL · {} (Paused)", self.config.name)
            } else if self.config.settings.battery_saver && total > 0 && occluded_count == total {
                format!("ASCIIWALL · {} (Sleeping)", self.config.name)
            } else if self.config.settings.battery_saver && total > 1 && occluded_count > 0 {
                format!(
                    "ASCIIWALL · {} ({}/{} Sleeping)",
                    self.config.name, occluded_count, total
                )
            } else {
                format!("ASCIIWALL · {}", self.config.name)
            };
            if title_text != self.last_title_text {
                self.title_menu_item
                    .setTitle(&NSString::from_str(&title_text));
                self.last_title_text = title_text;
            }
        }

        /// Queries real on-screen macOS window bounds (`CGWindowListCopyWindowInfo`, zero TCC permissions)
        /// plus `NSWindowOcclusionState` to detect when any screen's centered ASCII box is covered by
        /// normal, maximized, or split-screen app windows!
        fn refresh_occlusion(&mut self) {
            if !self.config.settings.battery_saver {
                for s in &mut self.surfaces {
                    s.occluded = false;
                }
                self.update_menu_title();
                return;
            }

            let occluders = collect_onscreen_occluder_rects(std::process::id() as i32);
            for s in &mut self.surfaces {
                let win_hidden = !s
                    .window
                    .occlusionState()
                    .contains(NSWindowOcclusionState::Visible);
                s.occluded = win_hidden || is_box_occluded_by_windows(s.cg_box_rect, &occluders);
            }
            self.update_menu_title();
        }

        /// Returns `Some(interval)` if `NSTimer` should be rescheduled to a new cadence.
        fn tick(&mut self) -> Option<f64> {
            let now = Instant::now();

            // 1. Hot-reload config periodically (~350ms)
            if now.duration_since(self.last_config_check) >= Duration::from_millis(350) {
                self.last_config_check = now;
                self.check_hot_reload();
            }

            // 2. Refresh real per-screen window occlusion periodically (~300ms) when Battery Saver is on
            if now.duration_since(self.last_occlusion_check) >= Duration::from_millis(300) {
                self.last_occlusion_check = now;
                self.refresh_occlusion();
            }

            let desired = self.desired_timer_interval();
            let needs_reschedule = (desired - self.timer_interval_secs).abs() >= 0.001;

            // 3. Skip rendering if paused, static already painted, or all screens' ASCII boxes are covered!
            if self.paused {
                self.last_tick = now;
                return needs_reschedule.then_some(desired);
            }
            if self.config.settings.animation == AnimationMode::Static && self.static_rendered {
                return needs_reschedule.then_some(desired);
            }
            if self.all_screens_occluded() {
                self.last_tick = now;
                self.last_render = now;
                return needs_reschedule.then_some(desired);
            }

            // 4. Guard only against accidental burst double-fires (dynamic NSTimer drives exact FPS!)
            let target_fps = self.effective_target_fps();
            let min_guard = Duration::from_secs_f32(0.65 / target_fps);
            if self.static_rendered && now.duration_since(self.last_render) < min_guard {
                return needs_reschedule.then_some(desired);
            }

            let dt = now.duration_since(self.last_tick).as_secs_f32().min(0.25);
            self.last_tick = now;
            self.last_render = now;

            if self.config.settings.animation.is_animated() {
                let cycle_secs = self.config.settings.animation_cycle_secs();
                self.phase = (self.phase + dt / cycle_secs).rem_euclid(1.0);
            } else {
                self.phase = 0.0;
            }

            self.present_current_phase();
            self.static_rendered = true;
            needs_reschedule.then_some(desired)
        }

        /// Computes the target Retina/HiDPI physical pixel dimensions for the centered ASCII box.
        /// Scales with `backingScaleFactor` (up to 2200px wide) across currently visible screens,
        /// so covering a huge 6K external monitor drops rendering cost down to the smaller visible screen!
        fn compute_hi_dpi_box_target(&mut self) -> (u32, u32) {
            let any_unoccluded = self.surfaces.iter().any(|s| !s.occluded);
            let mut best_phys_w = 0.0f64;
            let mut best_phys_h = 0.0f64;
            for s in &self.surfaces {
                if any_unoccluded && s.occluded {
                    continue;
                }
                let pw = s.screen_w * s.backing_scale;
                let ph = s.screen_h * s.backing_scale;
                if pw * ph > best_phys_w * best_phys_h {
                    best_phys_w = pw;
                    best_phys_h = ph;
                }
            }
            if best_phys_w <= 0.0 || best_phys_h <= 0.0 {
                best_phys_w = 1440.0;
                best_phys_h = 900.0;
            }

            let grid_aspect = self
                .renderer
                .ensure_grid(&self.source_img, &self.config.settings)
                .image_aspect;
            let (_, _, raw_bw, raw_bh) = AsciiRenderer::compute_box_rect(
                best_phys_w.round() as u32,
                best_phys_h.round() as u32,
                grid_aspect,
                &self.config.settings,
            );

            // Up to 2200px wide physical pixels -> razor-sharp on 14"/16" Retina AND 4K/5K external monitors!
            let max_box_w = 2200u32;
            let max_box_h = 1440u32;
            let scale_w = if raw_bw > max_box_w {
                max_box_w as f32 / raw_bw as f32
            } else {
                1.0
            };
            let scale_h = if raw_bh > max_box_h {
                max_box_h as f32 / raw_bh as f32
            } else {
                1.0
            };
            let s = scale_w.min(scale_h);
            (
                ((raw_bw as f32 * s).round() as u32).max(128),
                ((raw_bh as f32 * s).round() as u32).max(96),
            )
        }

        fn ensure_swapchain(&mut self, actual_w: u32, actual_h: u32) {
            let desired_count = if self.config.settings.animation.is_animated() {
                3
            } else {
                1
            };
            if self.swapchain_dims == (actual_w, actual_h) && self.swapchain.len() == desired_count {
                return;
            }
            self.swapchain.clear();
            for _ in 0..desired_count {
                if let Some(surf) = create_bgra_iosurface(actual_w, actual_h) {
                    self.swapchain.push(surf);
                }
            }
            self.swapchain_dims = (actual_w, actual_h);
            self.swap_idx = 0;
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
            let now = Instant::now();
            self.last_tick = now;

            self.update_window_backgrounds_and_layout();
            self.refresh_occlusion();
            self.present_current_phase();
            self.last_render = now;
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
            for surf in &mut self.surfaces {
                surf.window.setBackgroundColor(Some(&ns_bg));
                let (bx, by, bw, bh) = AsciiRenderer::compute_box_rect(
                    surf.screen_w.round() as u32,
                    surf.screen_h.round() as u32,
                    grid_aspect,
                    &self.config.settings,
                );
                // Store exact top-down CoreGraphics box bounds for accurate per-screen occlusion culling
                surf.cg_box_rect = CgRect {
                    origin: CgPoint {
                        x: surf.cg_screen_x + bx as f64,
                        y: surf.cg_screen_y + by as f64,
                    },
                    size: CgSize {
                        width: bw as f64,
                        height: bh as f64,
                    },
                };
                // Cocoa / CALayer origin is bottom-left, while compute_box_rect y is top-down
                let cocoa_y = surf.screen_h - (by as f64) - (bh as f64);
                surf.box_layer.setFrame(NSRect::new(
                    NSPoint::new(bx as f64, cocoa_y),
                    NSSize::new(bw as f64, bh as f64),
                ));
            }
            CATransaction::commit();
        }

        fn present_current_phase(&mut self) {
            let (target_w, target_h) = self.compute_hi_dpi_box_target();
            let (actual_w, actual_h) = self.renderer.compute_box_dimensions(
                &self.source_img,
                &self.config.settings,
                target_w,
                target_h,
            );
            self.ensure_swapchain(actual_w, actual_h);
            if self.swapchain.is_empty() {
                return;
            }

            let idx = self.swap_idx % self.swapchain.len();
            self.swap_idx = (idx + 1) % self.swapchain.len();

            // Render BGRA pixels directly into the idle GPU-shared IOSurface (zero intermediate buffer!)
            let surface_ptr = self.swapchain[idx].0;
            let locked = unsafe { IOSurfaceLock(surface_ptr, 0, std::ptr::null_mut()) == 0 };
            if !locked {
                return;
            }
            unsafe {
                let base = IOSurfaceGetBaseAddress(surface_ptr);
                let stride = IOSurfaceGetBytesPerRow(surface_ptr);
                if !base.is_null() && stride >= actual_w as usize * 4 {
                    let dst_slice =
                        std::slice::from_raw_parts_mut(base, stride * actual_h as usize);
                    self.renderer.render_box_bgra_strided(
                        &self.source_img,
                        &self.config.settings,
                        target_w,
                        target_h,
                        self.phase,
                        dst_slice,
                        stride,
                    );
                }
                IOSurfaceUnlock(surface_ptr, 0, std::ptr::null_mut());
            }

            let obj = self.swapchain[idx].as_any_object();
            let enforce_per_screen_sleep = self.config.settings.battery_saver && self.static_rendered;
            CATransaction::begin();
            CATransaction::setDisableActions(true);
            for surf in &self.surfaces {
                if enforce_per_screen_sleep && surf.occluded {
                    continue;
                }
                unsafe {
                    surf.box_layer.setContents(Some(obj));
                }
            }
            CATransaction::commit();
        }
    }

    /// Allocates an sRGB `BGRA` GPU-shared `IOSurface` so CoreAnimation composites each Retina
    /// frame directly on the GPU with ZERO CPU image copies!
    fn create_bgra_iosurface(width: u32, height: u32) -> Option<OwnedIOSurface> {
        if width == 0 || height == 0 {
            return None;
        }
        unsafe {
            // kCFNumberSInt32Type = 3
            const K_CF_NUMBER_SINT32: isize = 3;
            let w_val = width as i32;
            let h_val = height as i32;
            let bpe_val = 4i32;
            let fmt_val = u32::from_be_bytes(*b"BGRA") as i32;

            let n_w = CFNumberCreate(std::ptr::null(), K_CF_NUMBER_SINT32, (&w_val as *const i32).cast());
            let n_h = CFNumberCreate(std::ptr::null(), K_CF_NUMBER_SINT32, (&h_val as *const i32).cast());
            let n_bpe = CFNumberCreate(std::ptr::null(), K_CF_NUMBER_SINT32, (&bpe_val as *const i32).cast());
            let n_fmt = CFNumberCreate(std::ptr::null(), K_CF_NUMBER_SINT32, (&fmt_val as *const i32).cast());

            let keys = [
                kIOSurfaceWidth,
                kIOSurfaceHeight,
                kIOSurfaceBytesPerElement,
                kIOSurfacePixelFormat,
            ];
            let values = [n_w, n_h, n_bpe, n_fmt];

            let dict = CFDictionaryCreate(
                std::ptr::null(),
                keys.as_ptr(),
                values.as_ptr(),
                keys.len() as isize,
                &raw const kCFTypeDictionaryKeyCallBacks as *const std::ffi::c_void,
                &raw const kCFTypeDictionaryValueCallBacks as *const std::ffi::c_void,
            );

            CFRelease(n_w);
            CFRelease(n_h);
            CFRelease(n_bpe);
            CFRelease(n_fmt);

            if dict.is_null() {
                return None;
            }

            let surface = IOSurfaceCreate(dict);
            CFRelease(dict);
            if surface.is_null() {
                return None;
            }

            // Tag IOSurface as sRGB so WindowServer color-matches directly in display hardware
            let srgb = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
            if !srgb.is_null() {
                let plist = CGColorSpaceCopyPropertyList(srgb);
                if !plist.is_null() {
                    IOSurfaceSetValue(surface, kIOSurfaceColorSpace, plist);
                    CFRelease(plist);
                }
                CFRelease(srgb);
            }

            Some(OwnedIOSurface(surface))
        }
    }

    /// Collects bounds of all visible, opaque, normal/floating app windows on screen (excluding
    /// Finder desktop elements, Menu Bar, Dock, and our own daemon PID). Requires ZERO permissions.
    fn collect_onscreen_occluder_rects(self_pid: i32) -> Vec<CgRect> {
        const K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY: u32 = 1 << 0;
        const K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS: u32 = 1 << 4;
        const K_CF_NUMBER_SINT32: isize = 3;
        const K_CF_NUMBER_FLOAT64: isize = 6;

        let mut rects = Vec::new();
        unsafe {
            let arr = CGWindowListCopyWindowInfo(
                K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY | K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS,
                0,
            );
            if arr.is_null() {
                return rects;
            }

            let count = CFArrayGetCount(arr);
            for i in 0..count {
                let dict = CFArrayGetValueAtIndex(arr, i);
                if dict.is_null() {
                    continue;
                }

                let mut pid: i32 = -1;
                let pid_num = CFDictionaryGetValue(dict, kCGWindowOwnerPID);
                if !pid_num.is_null() {
                    CFNumberGetValue(pid_num, K_CF_NUMBER_SINT32, (&mut pid as *mut i32).cast());
                }
                if pid == self_pid {
                    continue;
                }

                let mut layer: i32 = -1;
                let layer_num = CFDictionaryGetValue(dict, kCGWindowLayer);
                if !layer_num.is_null() {
                    CFNumberGetValue(
                        layer_num,
                        K_CF_NUMBER_SINT32,
                        (&mut layer as *mut i32).cast(),
                    );
                }
                // Normal app windows (layer 0) and floating utility/PiP windows (< 20);
                // ignores Dock (20), Menu Bar (24), Popups (101), and desktop elements (< 0).
                if !(0..20).contains(&layer) {
                    continue;
                }

                let mut alpha: f64 = 1.0;
                let alpha_num = CFDictionaryGetValue(dict, kCGWindowAlpha);
                if !alpha_num.is_null() {
                    CFNumberGetValue(
                        alpha_num,
                        K_CF_NUMBER_FLOAT64,
                        (&mut alpha as *mut f64).cast(),
                    );
                }
                if alpha < 0.90 {
                    continue;
                }

                let bounds_dict = CFDictionaryGetValue(dict, kCGWindowBounds);
                if bounds_dict.is_null() {
                    continue;
                }
                let mut rect = CgRect::default();
                if CGRectMakeWithDictionaryRepresentation(bounds_dict, &mut rect)
                    && rect.size.width >= 60.0
                    && rect.size.height >= 60.0
                {
                    rects.push(rect);
                }
            }

            CFRelease(arr);
        }
        rects
    }

    /// Tests whether a screen's centered ASCII box is covered (>= 92%) by one or more opaque windows
    /// (handles maximized windows, single windows covering the centered box, AND split-screen side-by-side windows!).
    fn is_box_occluded_by_windows(box_rect: CgRect, occluders: &[CgRect]) -> bool {
        if box_rect.size.width <= 1.0 || box_rect.size.height <= 1.0 || occluders.is_empty() {
            return false;
        }
        // Slight 4% inset avoids false misses from rounded macOS window corners
        let ix = box_rect.origin.x + box_rect.size.width * 0.04;
        let iy = box_rect.origin.y + box_rect.size.height * 0.04;
        let iw = box_rect.size.width * 0.92;
        let ih = box_rect.size.height * 0.92;

        let mut covered = 0u32;
        for gy in 0..5 {
            let py = iy + ih * (gy as f64 / 4.0);
            for gx in 0..5 {
                let px = ix + iw * (gx as f64 / 4.0);
                let hit = occluders.iter().any(|r| {
                    px >= r.origin.x
                        && px <= r.origin.x + r.size.width
                        && py >= r.origin.y
                        && py <= r.origin.y + r.size.height
                });
                if hit {
                    covered += 1;
                }
            }
        }
        // 23/25 (>= 92%) covered -> wallpaper box is hidden behind windows -> sleep!
        covered >= 23
    }

    fn create_screen_surface(
        mtm: MainThreadMarker,
        screen: &NSScreen,
        primary_screen_h: f64,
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
        window.setCanHide(false);

        let bg = settings.bg_color;
        let ns_bg = NSColor::colorWithSRGBRed_green_blue_alpha(
            bg[0] as f64 / 255.0,
            bg[1] as f64 / 255.0,
            bg[2] as f64 / 255.0,
            1.0,
        );
        window.setBackgroundColor(Some(&ns_bg));

        let backing_scale = screen.backingScaleFactor().max(1.0);
        let box_layer = CALayer::layer();
        unsafe {
            box_layer.setContentsGravity(kCAGravityResizeAspect);
        }
        box_layer.setContentsScale(backing_scale);
        box_layer.setOpaque(true);
        if let Some(content_view) = window.contentView() {
            content_view.setWantsLayer(true);
            if let Some(root_layer) = content_view.layer() {
                root_layer.setContentsScale(backing_scale);
                root_layer.addSublayer(&box_layer);
            }
        }

        window.orderBack(None);

        // Convert Cocoa bottom-left screen origin to CoreGraphics top-left global display coordinates
        let cg_screen_x = frame.origin.x;
        let cg_screen_y = primary_screen_h - (frame.origin.y + frame.size.height);

        ScreenSurface {
            window,
            box_layer,
            screen_w: frame.size.width,
            screen_h: frame.size.height,
            backing_scale,
            cg_screen_x,
            cg_screen_y,
            cg_box_rect: CgRect::default(),
            occluded: false,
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
        let primary_screen_h = screens
            .iter()
            .next()
            .map(|s| s.frame().size.height)
            .unwrap_or(900.0);
        let mut surfaces = Vec::new();
        for screen in screens.iter() {
            surfaces.push(create_screen_surface(
                mtm,
                &screen,
                primary_screen_h,
                &config.settings,
            ));
        }

        let now = Instant::now();
        let mut state = DaemonState {
            paths,
            surfaces,
            _status_item: status_item,
            title_menu_item,
            pause_menu_item,
            last_title_text: title_str,
            config,
            source_img,
            renderer: AsciiRenderer::new(),
            swapchain: Vec::new(),
            swapchain_dims: (0, 0),
            swap_idx: 0,
            phase: 0.0,
            timer: None,
            timer_interval_secs: 0.0,
            paused: false,
            static_rendered: false,
            last_tick: now,
            last_render: now - Duration::from_secs(1),
            last_config_check: now,
            last_occlusion_check: now - Duration::from_secs(1),
        };

        state.update_window_backgrounds_and_layout();
        // Paint initial frame across ALL screens before enforcing per-screen sleep
        state.present_current_phase();
        state.static_rendered = true;
        state.refresh_occlusion();
        let initial_interval = state.desired_timer_interval();

        *controller.ivars().borrow_mut() = Some(state);
        controller.reschedule_timer(initial_interval);

        app.run();
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn creates_valid_bgra_iosurface_and_renders_directly() {
            let img = crate::ascii_engine::generate_ginkgo_sample();
            let mut settings = WallpaperSettings::default();
            settings.columns = 64;
            let mut renderer = AsciiRenderer::new();
            let (actual_w, actual_h) = renderer.compute_box_dimensions(&img, &settings, 320, 320);

            let surf = create_bgra_iosurface(actual_w, actual_h).expect("IOSurface creation failed");
            let mut rgba_ref = Vec::new();
            renderer.render_box_rgba(&img, &settings, 320, 320, 0.25, &mut rgba_ref);

            unsafe {
                assert_eq!(IOSurfaceLock(surf.0, 0, std::ptr::null_mut()), 0);
                let base = IOSurfaceGetBaseAddress(surf.0);
                let stride = IOSurfaceGetBytesPerRow(surf.0);
                assert!(!base.is_null());
                assert!(stride >= actual_w as usize * 4);
                let dst = std::slice::from_raw_parts_mut(base, stride * actual_h as usize);
                let (rw, rh) = renderer.render_box_bgra_strided(
                    &img,
                    &settings,
                    320,
                    320,
                    0.25,
                    dst,
                    stride,
                );
                assert_eq!((rw, rh), (actual_w, actual_h));

                // Verify BGRA matches RGBA pixel-for-pixel across multiple rows
                for y in [0usize, (actual_h / 2) as usize, (actual_h - 1) as usize] {
                    for x in (0..actual_w as usize).step_by(7) {
                        let bgra_off = y * stride + x * 4;
                        let rgba_off = (y * actual_w as usize + x) * 4;
                        assert_eq!(dst[bgra_off], rgba_ref[rgba_off + 2], "B mismatch");
                        assert_eq!(dst[bgra_off + 1], rgba_ref[rgba_off + 1], "G mismatch");
                        assert_eq!(dst[bgra_off + 2], rgba_ref[rgba_off], "R mismatch");
                        assert_eq!(dst[bgra_off + 3], 255, "A mismatch");
                    }
                }
                IOSurfaceUnlock(surf.0, 0, std::ptr::null_mut());
            }
            drop(surf);
        }

        #[test]
        fn occlusion_grid_detects_single_split_and_partial_windows() {
            let box_rect = CgRect {
                origin: CgPoint { x: 500.0, y: 300.0 },
                size: CgSize {
                    width: 800.0,
                    height: 600.0,
                },
            };

            // 1. No windows -> NOT occluded
            assert!(!is_box_occluded_by_windows(box_rect, &[]));

            // 2. Single maximized window covering screen below Menu Bar (Y=30..1692) -> OCCLUDED!
            let maximized = CgRect {
                origin: CgPoint { x: 0.0, y: 30.0 },
                size: CgSize {
                    width: 3008.0,
                    height: 1662.0,
                },
            };
            assert!(is_box_occluded_by_windows(box_rect, &[maximized]));

            // 3. Split-screen two windows side-by-side covering the box -> OCCLUDED!
            let left_half = CgRect {
                origin: CgPoint { x: 0.0, y: 30.0 },
                size: CgSize {
                    width: 900.0,
                    height: 1200.0,
                },
            };
            let right_half = CgRect {
                origin: CgPoint { x: 900.0, y: 30.0 },
                size: CgSize {
                    width: 900.0,
                    height: 1200.0,
                },
            };
            assert!(is_box_occluded_by_windows(
                box_rect,
                &[left_half, right_half]
            ));

            // 4. Only left half covered (right half of ASCII box still visible!) -> NOT occluded!
            assert!(!is_box_occluded_by_windows(box_rect, &[left_half]));
        }
    }
}
