use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CharRamp {
    GinkgoFine,
    ClassicDense,
    MinimalDots,
    Blocks,
    Matrix,
}

impl CharRamp {
    pub const ALL: &'static [CharRamp] = &[
        CharRamp::GinkgoFine,
        CharRamp::ClassicDense,
        CharRamp::MinimalDots,
        CharRamp::Blocks,
        CharRamp::Matrix,
    ];

    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            CharRamp::GinkgoFine => "Ginkgo Fine",
            CharRamp::ClassicDense => "Classic Dense",
            CharRamp::MinimalDots => "Minimal Dots",
            CharRamp::Blocks => "Blocks & Shade",
            CharRamp::Matrix => "Terminal Matrix",
        }
    }

    /// Characters ordered from darkest (empty) to brightest (densest).
    pub fn chars(self) -> &'static [char] {
        match self {
            CharRamp::GinkgoFine => &[
                ' ', '.', '`', ',', ':', ';', '-', '~', '+', '*', '=', 'x', 'o', '#', '%', '@',
            ],
            CharRamp::ClassicDense => &[
                ' ', '.', ':', '-', '=', '+', '*', '#', '%', '@',
            ],
            CharRamp::MinimalDots => &[
                ' ', '.', ':', ';', '+', 'o', 'O', '@',
            ],
            CharRamp::Blocks => &[
                ' ', '.', ':', '+', '=', '#', '%', '@',
            ],
            CharRamp::Matrix => &[
                ' ', '.', ':', 'i', 'l', 't', '1', '0', 'X', 'W', 'M',
            ],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColorMode {
    /// Keep original image colors (with optional hue/saturation adjustments).
    Original,
    /// Blend original image colors toward a custom accent tint.
    Tinted,
    /// Map luminance across a custom 2-tone palette (shadow -> highlight).
    Duotone,
}

impl ColorMode {
    pub const ALL: &'static [ColorMode] = &[
        ColorMode::Original,
        ColorMode::Tinted,
        ColorMode::Duotone,
    ];

    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            ColorMode::Original => "Original Colors",
            ColorMode::Tinted => "Tinted Original",
            ColorMode::Duotone => "Custom Duotone",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AnimationMode {
    GlimmerBreeze,
    Glimmer,
    BreezeWave,
    DriftParticles,
    ScanlinePulse,
    Static,
}

impl AnimationMode {
    pub const ALL: &'static [AnimationMode] = &[
        AnimationMode::GlimmerBreeze,
        AnimationMode::Glimmer,
        AnimationMode::BreezeWave,
        AnimationMode::DriftParticles,
        AnimationMode::ScanlinePulse,
        AnimationMode::Static,
    ];

    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            AnimationMode::GlimmerBreeze => "Glimmer & Breeze",
            AnimationMode::Glimmer => "Soft Glimmer",
            AnimationMode::BreezeWave => "Breeze Sway",
            AnimationMode::DriftParticles => "Drifting Embers",
            AnimationMode::ScanlinePulse => "Scanline Pulse",
            AnimationMode::Static => "Static (0% CPU)",
        }
    }

    pub fn is_animated(self) -> bool {
        self != AnimationMode::Static
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WallpaperSettings {
    // --- Framing & Box Layout ---
    /// Fraction of the screen height/width occupied by the centered ASCII art box (0.20..=1.0).
    pub box_scale: f32,
    /// Horizontal offset from center (-0.45..=0.45).
    pub offset_x: f32,
    /// Vertical offset from center (-0.45..=0.45).
    pub offset_y: f32,
    /// Optional hairline border around the centered ASCII box.
    pub show_box_border: bool,
    pub box_border_color: [u8; 3],

    // --- AI Subject Detection / Background Removal ---
    /// Automatically isolate the main subject using macOS Vision AI and make background pure black.
    pub remove_background: bool,
    /// Mask cutoff threshold (0.05..=0.95). Higher = tighter subject cutout.
    pub bg_mask_threshold: f32,

    // --- ASCII Density & Tone ---
    /// Number of character columns across the ASCII box (36..=180).
    pub columns: u32,
    pub ramp: CharRamp,
    /// Contrast multiplier (0.5..=2.5).
    pub contrast: f32,
    /// Brightness / exposure gain (0.4..=3.0). Higher = brighter glowing ASCII.
    pub exposure: f32,
    /// Brightness bias (-0.4..=0.4).
    pub brightness: f32,
    /// Pixels darker than this luminance become empty background space (0.0..=0.45).
    pub dark_threshold: f32,
    /// Soft luminous glow around bright glyphs (0.0..=1.0).
    pub glow: f32,
    /// Use crisp 8x8 bitmap font instead of smooth system monospace font.
    pub crisp_bitmap_font: bool,

    // --- Colors ---
    /// Desktop & box background color. Always defaults to pure black [0, 0, 0].
    pub bg_color: [u8; 3],
    pub color_mode: ColorMode,
    /// Hue shift in degrees (-180.0..=180.0) for Original / Tinted modes.
    pub hue_shift: f32,
    /// Saturation multiplier (0.0..=2.0).
    pub saturation: f32,
    /// Tint color for Tinted mode, or highlight color for Duotone mode.
    pub primary_color: [u8; 3],
    /// Secondary/shadow color for Duotone mode.
    pub secondary_color: [u8; 3],
    /// Blend amount for Tinted mode (0.0..=1.0).
    pub tint_strength: f32,

    // --- Animation & Power ---
    pub animation: AnimationMode,
    /// Animation speed (cycles per 8 seconds, 0.2..=2.5).
    pub anim_speed: f32,
    /// Shimmer/sway amplitude (0.0..=1.0).
    pub anim_intensity: f32,
    /// Drifting particle density (0.0..=1.0).
    pub particle_density: f32,
    /// Target live wallpaper FPS (6..=30). Lower = less battery.
    pub live_fps: u32,
    /// Pause animation when desktop is covered or macOS Low Power Mode is active.
    pub battery_saver: bool,

    // --- GIF Export Defaults ---
    pub gif_width: u32,
    pub gif_fps: u32,
    pub gif_duration_secs: f32,
}

impl WallpaperSettings {
    /// Duration in seconds of one full seamless animation cycle (`phase: 0.0 -> 1.0`).
    /// Shared across Studio preview, macOS live wallpaper daemon, and GIF export so speeds match 1:1!
    pub fn animation_cycle_secs(&self) -> f32 {
        7.5 / self.anim_speed.clamp(0.2, 2.5)
    }
}

impl Default for WallpaperSettings {
    fn default() -> Self {
        Self {
            box_scale: 0.62,
            offset_x: 0.0,
            offset_y: 0.0,
            show_box_border: false,
            box_border_color: [42, 46, 58],

            remove_background: false,
            bg_mask_threshold: 0.40,

            columns: 108,
            ramp: CharRamp::GinkgoFine,
            contrast: 1.15,
            exposure: 1.25,
            brightness: 0.02,
            dark_threshold: 0.05,
            glow: 0.50,
            crisp_bitmap_font: false,

            bg_color: [0, 0, 0], // Pure black default
            color_mode: ColorMode::Original,
            hue_shift: 0.0,
            saturation: 1.18,
            primary_color: [250, 212, 126],
            secondary_color: [128, 86, 42],
            tint_strength: 0.45,

            animation: AnimationMode::GlimmerBreeze,
            anim_speed: 0.85,
            anim_intensity: 0.55,
            particle_density: 0.45,
            live_fps: 14,
            battery_saver: true,

            gif_width: 960,
            gif_fps: 15,
            gif_duration_secs: 4.0,
        }
    }
}

impl WallpaperSettings {
    /// Curated default settings for the bundled starter "Autumn Ginkgo" sample wallpaper:
    /// crisp 120-column Terminal Matrix glyphs in warm silver/bronze Duotone on pure black.
    pub fn default_ginkgo_preset() -> Self {
        Self {
            box_scale: 0.45,
            offset_x: 0.0,
            offset_y: 0.0,
            show_box_border: false,
            box_border_color: [42, 46, 58],

            remove_background: false,
            bg_mask_threshold: 0.40,

            columns: 120,
            ramp: CharRamp::Matrix,
            contrast: 0.96,
            exposure: 1.00,
            brightness: -0.08,
            dark_threshold: 0.04,
            glow: 0.70,
            crisp_bitmap_font: false,

            bg_color: [0, 0, 0],
            color_mode: ColorMode::Duotone,
            hue_shift: 0.0,
            saturation: 0.65,
            primary_color: [255, 255, 255],
            secondary_color: [52, 31, 0],
            tint_strength: 0.45,

            animation: AnimationMode::GlimmerBreeze,
            anim_speed: 0.70,
            anim_intensity: 0.31,
            particle_density: 0.27,
            live_fps: 18,
            battery_saver: true,

            gif_width: 960,
            gif_fps: 15,
            gif_duration_secs: 4.0,
        }
    }
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct WallpaperRecord {
    pub id: i64,
    pub name: String,
    pub favorite: bool,
    pub created_at: i64,
    pub updated_at: i64,
    pub settings: WallpaperSettings,
    pub thumbnail_png: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActiveDaemonConfig {
    pub wallpaper_id: Option<i64>,
    pub name: String,
    pub settings: WallpaperSettings,
    /// Path to the cached source PNG on disk for the daemon to reload cleanly.
    pub source_image_path: String,
    /// Monotonic revision bumped whenever settings/image change so daemon hot-reloads.
    pub revision: u64,
}
