use std::path::Path;
use std::sync::OnceLock;

use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
use font8x8::UnicodeFonts;
use image::{DynamicImage, GenericImageView, ImageBuffer, Rgb, RgbaImage};

use crate::model::{AnimationMode, CharRamp, ColorMode, WallpaperSettings};

static SYSTEM_MONO_FONT: OnceLock<Option<FontVec>> = OnceLock::new();

fn load_system_mono_font() -> Option<&'static FontVec> {
    SYSTEM_MONO_FONT
        .get_or_init(|| {
            let candidates = [
                // Prefer bold monospace fonts so ASCII glyphs stay luminous and dense at desktop resolution
                "/System/Library/Fonts/Supplemental/Courier New Bold.ttf",
                "/System/Library/Fonts/Supplemental/Andale Mono.ttf",
                "/System/Library/Fonts/SFNSMono.ttf",
                "/System/Library/Fonts/Monaco.ttf",
                "/System/Library/Fonts/Menlo.ttc",
                "/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf",
                "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
                "/usr/share/fonts/TTF/DejaVuSansMono-Bold.ttf",
                "C:\\Windows\\Fonts\\consolab.ttf",
                "C:\\Windows\\Fonts\\consola.ttf",
            ];
            for path in candidates {
                if let Ok(bytes) = std::fs::read(path) {
                    if let Ok(font) = FontVec::try_from_vec(bytes) {
                        return Some(font);
                    }
                }
            }
            None
        })
        .as_ref()
}

/// Pre-sampled source cell grid. Recomputed only when the source image or column count changes.
#[derive(Debug, Clone)]
pub struct AsciiCell {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub luma: f32,
}

#[derive(Debug, Clone)]
pub struct AsciiGrid {
    pub cols: u32,
    pub rows: u32,
    pub image_aspect: f32,
    pub cells: Vec<AsciiCell>,
    /// Deterministic bright spawn points (x_col, y_row, r, g, b, seed) for drifting particles.
    pub emitters: Vec<(f32, f32, f32, f32, f32, f32)>,
}

impl AsciiGrid {
    pub fn from_image(
        img: &DynamicImage,
        columns: u32,
        cell_aspect: f32,
        subject_mask: Option<&[u8]>,
        mask_threshold: f32,
    ) -> Self {
        let rgba = img.to_rgba8();
        let (img_w, img_h) = rgba.dimensions();
        let image_aspect = (img_w.max(1) as f32) / (img_h.max(1) as f32);
        let cols = columns.clamp(24, 280);
        let rows = ((cols as f32 / image_aspect) / cell_aspect)
            .round()
            .clamp(10.0, 200.0) as u32;

        let use_mask = subject_mask.filter(|m| m.len() == (img_w * img_h) as usize);

        // Detect whether the source image itself has meaningful transparency (e.g. PNG logo)
        let mut has_transparency = use_mask.is_some();
        if !has_transparency {
            let step_x = (img_w / 32).max(1);
            let step_y = (img_h / 32).max(1);
            'probe: for py in (0..img_h).step_by(step_y as usize) {
                for px in (0..img_w).step_by(step_x as usize) {
                    if rgba.get_pixel(px, py)[3] < 240 {
                        has_transparency = true;
                        break 'probe;
                    }
                }
            }
        }

        let mut cells = Vec::with_capacity((cols * rows) as usize);
        let mut bright_candidates = Vec::new();
        let thresh = mask_threshold.clamp(0.05, 0.95);

        for row in 0..rows {
            let sy0 = ((row as f32 * img_h as f32) / rows as f32).floor() as u32;
            let sy1 = (((row + 1) as f32 * img_h as f32) / rows as f32)
                .ceil()
                .clamp(sy0 as f32 + 1.0, img_h as f32) as u32;

            for col in 0..cols {
                let sx0 = ((col as f32 * img_w as f32) / cols as f32).floor() as u32;
                let sx1 = (((col + 1) as f32 * img_w as f32) / cols as f32)
                    .ceil()
                    .clamp(sx0 as f32 + 1.0, img_w as f32) as u32;

                let mut sum_r = 0.0f32;
                let mut sum_g = 0.0f32;
                let mut sum_b = 0.0f32;
                let mut sum_a = 0.0f32;
                let mut count = 0u32;

                for py in sy0..sy1 {
                    let row_off = (py * img_w) as usize;
                    for px in sx0..sx1 {
                        let p = rgba.get_pixel(px, py);
                        let mut a = p[3] as f32 / 255.0;
                        if let Some(mask) = use_mask {
                            let m = mask[row_off + px as usize] as f32 / 255.0;
                            // Smooth soft edge around mask_threshold
                            let edge_w = 0.14;
                            let soft_m = ((m - (thresh - edge_w)) / (2.0 * edge_w)).clamp(0.0, 1.0);
                            a *= soft_m;
                        }
                        if a > 0.01 {
                            sum_r += (p[0] as f32 / 255.0) * a;
                            sum_g += (p[1] as f32 / 255.0) * a;
                            sum_b += (p[2] as f32 / 255.0) * a;
                            sum_a += a;
                        }
                        count += 1;
                    }
                }

                let avg_a = if count > 0 { sum_a / count as f32 } else { 0.0 };
                if avg_a < 0.04 {
                    cells.push(AsciiCell {
                        r: 0.0,
                        g: 0.0,
                        b: 0.0,
                        luma: 0.0,
                    });
                    continue;
                }

                // Un-premultiply color so transparent neighbors never muddy/darken logo edges!
                let r = (sum_r / sum_a).clamp(0.0, 1.0);
                let g = (sum_g / sum_a).clamp(0.0, 1.0);
                let b = (sum_b / sum_a).clamp(0.0, 1.0);

                // Perceptual visual intensity: blends Rec.709 luma + HSV value (max channel)
                // so rich deep purple/blue/red colors (like logos!) stay vividly visible instead of vanishing!
                let rec709 = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                let max_ch = r.max(g).max(b);
                let mut luma = 0.45 * rec709 + 0.55 * max_ch;

                if has_transparency {
                    let coverage = (avg_a * 1.45).clamp(0.0, 1.0);
                    // Ensure even dark-ink transparent logos remain crisply readable on black
                    luma = (luma.max(0.38) * coverage).clamp(0.0, 1.0);
                }

                if luma > 0.22 && row < (rows * 88 / 100).max(1) {
                    let h = hash2d(col, row);
                    if h > 0.84 {
                        bright_candidates.push((
                            col as f32,
                            row as f32,
                            r,
                            g,
                            b,
                            hash2d(col + 17, row + 31),
                        ));
                    }
                }

                cells.push(AsciiCell { r, g, b, luma });
            }
        }

        // Cap emitters for deterministic, ultra-fast particle pass
        let max_emitters = 72usize;
        if bright_candidates.len() > max_emitters {
            let step = bright_candidates.len() / max_emitters;
            bright_candidates = bright_candidates
                .into_iter()
                .step_by(step.max(1))
                .take(max_emitters)
                .collect();
        }

        Self {
            cols,
            rows,
            image_aspect,
            cells,
            emitters: bright_candidates,
        }
    }

    #[inline]
    pub fn get(&self, x: i32, y: i32) -> Option<&AsciiCell> {
        if x < 0 || y < 0 || x >= self.cols as i32 || y >= self.rows as i32 {
            return None;
        }
        Some(&self.cells[(y as u32 * self.cols + x as u32) as usize])
    }
}

/// Cached glyph alpha masks for blazing-fast per-frame ASCII blitting.
pub struct GlyphAtlas {
    pub cell_w: u32,
    pub cell_h: u32,
    pub ramp: CharRamp,
    pub crisp_bitmap: bool,
    /// One mask per char in ramp + extra particle glyphs at the end.
    masks: Vec<Vec<u8>>,
    particle_offset: usize,
}

const PARTICLE_CHARS: &[char] = &['.', ',', '`', '*', '+'];

impl GlyphAtlas {
    pub fn build(cell_w: u32, cell_h: u32, ramp: CharRamp, crisp_bitmap: bool) -> Self {
        let cell_w = cell_w.max(3);
        let cell_h = cell_h.max(4);
        let chars = ramp.chars();
        let font = if crisp_bitmap {
            None
        } else {
            load_system_mono_font()
        };

        let mut masks = Vec::with_capacity(chars.len() + PARTICLE_CHARS.len());
        for &ch in chars {
            masks.push(rasterize_glyph(ch, cell_w, cell_h, font));
        }
        let particle_offset = masks.len();
        for &ch in PARTICLE_CHARS {
            masks.push(rasterize_glyph(ch, cell_w, cell_h, font));
        }

        Self {
            cell_w,
            cell_h,
            ramp,
            crisp_bitmap,
            masks,
            particle_offset,
        }
    }

    pub fn matches(&self, cell_w: u32, cell_h: u32, ramp: CharRamp, crisp_bitmap: bool) -> bool {
        self.cell_w == cell_w.max(3)
            && self.cell_h == cell_h.max(4)
            && self.ramp == ramp
            && self.crisp_bitmap == crisp_bitmap
    }

    #[inline]
    pub fn ramp_len(&self) -> usize {
        self.particle_offset
    }

    #[inline]
    pub fn mask(&self, idx: usize) -> &[u8] {
        &self.masks[idx.min(self.particle_offset - 1)]
    }

    #[inline]
    pub fn particle_mask(&self, p_idx: usize) -> &[u8] {
        &self.masks[self.particle_offset + (p_idx % PARTICLE_CHARS.len())]
    }
}

fn rasterize_glyph(ch: char, cell_w: u32, cell_h: u32, font: Option<&FontVec>) -> Vec<u8> {
    let mut buf = vec![0u8; (cell_w * cell_h) as usize];
    if ch == ' ' {
        return buf;
    }

    if let Some(font) = font {
        // Crisp high-DPI vector monospace glyph rasterization:
        // - At high-DPI desktop cell sizes (>= 8px wide), use pure razor-sharp Courier New Bold outlines
        //   with ZERO blob-dilation so every character stays needle-sharp on 4K/Retina displays!
        // - Only apply light horizontal thickening on tiny preview cells (<= 7px wide).
        let scale_mul = if cell_w >= 8 { 1.28 } else { 1.22 };
        let scale = PxScale::from(cell_h as f32 * scale_mul);
        let scaled = font.as_scaled(scale);
        let glyph_id = font.glyph_id(ch);
        let h_adv = scaled.h_advance(glyph_id);
        let x_offset = (cell_w as f32 - h_adv) * 0.5;
        let glyph_h = scaled.ascent() - scaled.descent();
        let y_baseline = scaled.ascent() + ((cell_h as f32 - glyph_h) * 0.5);

        let glyph = glyph_id.with_scale_and_position(scale, ab_glyph::point(x_offset, y_baseline));
        if let Some(outlined) = font.outline_glyph(glyph) {
            let bounds = outlined.px_bounds();
            let gamma = if cell_w >= 8 { 0.58 } else { 0.52 };
            let gain = if cell_w >= 8 { 1.50 } else { 1.65 };
            outlined.draw(|gx, gy, cov| {
                let px = bounds.min.x.floor() as i32 + gx as i32;
                let py = bounds.min.y.floor() as i32 + gy as i32;
                if px >= 0 && py >= 0 && px < cell_w as i32 && py < cell_h as i32 {
                    let boosted = (cov * gain).clamp(0.0, 1.0).powf(gamma);
                    let a = (boosted * 255.0).round() as u8;
                    let idx = (py as u32 * cell_w + px as u32) as usize;
                    if a > buf[idx] {
                        buf[idx] = a;
                    }
                }
            });

            // Light 1px boost only for tiny cells so preview matches HiDPI desktop brightness cleanly
            if cell_w <= 6 {
                let orig = buf.clone();
                for y in 0..cell_h {
                    for x in 0..cell_w {
                        let idx = (y * cell_w + x) as usize;
                        let right = if x + 1 < cell_w {
                            orig[(y * cell_w + x + 1) as usize]
                        } else {
                            0
                        };
                        buf[idx] = orig[idx].max(((right as u16) * 35 / 100) as u8);
                    }
                }
            }
            return buf;
        }
    }

    // Crisp 8x8 bitmap fallback
    let glyph_rows = font8x8::BASIC_FONTS.get(ch).unwrap_or([0u8; 8]);
    for py in 0..cell_h {
        let src_y = ((py * 8) / cell_h).min(7) as usize;
        let row_bits = glyph_rows[src_y];
        for px in 0..cell_w {
            let src_x = ((px * 8) / cell_w).min(7);
            if (row_bits >> src_x) & 1 != 0 {
                buf[(py * cell_w + px) as usize] = 255;
            }
        }
    }
    buf
}

/// Reusable renderer with internal caches for zero-allocation-per-frame performance.
pub struct AsciiRenderer {
    grid: Option<AsciiGrid>,
    cached_cols: u32,
    cached_crisp: bool,
    cached_remove_bg: bool,
    cached_mask_thresh: f32,
    /// Cached macOS Vision AI foreground mask (computed once per image when remove_background is enabled).
    cached_subject_mask: Option<Option<Vec<u8>>>,
    atlas: Option<GlyphAtlas>,
    cell_color_buf: Vec<[f32; 4]>, // (r, g, b, luma)
    glow_buf: Vec<[f32; 4]>,
}

impl Default for AsciiRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl AsciiRenderer {
    pub fn new() -> Self {
        Self {
            grid: None,
            cached_cols: 0,
            cached_crisp: false,
            cached_remove_bg: false,
            cached_mask_thresh: 0.4,
            cached_subject_mask: None,
            atlas: None,
            cell_color_buf: Vec::new(),
            glow_buf: Vec::new(),
        }
    }

    pub fn invalidate_image(&mut self) {
        self.grid = None;
        self.cached_subject_mask = None;
    }

    pub fn ensure_grid(&mut self, img: &DynamicImage, settings: &WallpaperSettings) -> &AsciiGrid {
        let cell_aspect = if settings.crisp_bitmap_font { 1.15 } else { 1.55 };
        let needs_rebuild = self.grid.is_none()
            || self.cached_cols != settings.columns
            || self.cached_crisp != settings.crisp_bitmap_font
            || self.cached_remove_bg != settings.remove_background
            || (settings.remove_background
                && (self.cached_mask_thresh - settings.bg_mask_threshold).abs() > 0.002);

        if needs_rebuild {
            if settings.remove_background && self.cached_subject_mask.is_none() {
                let computed = crate::subject_mask::compute_subject_mask(img).ok();
                self.cached_subject_mask = Some(computed);
            }
            let mask_slice = if settings.remove_background {
                self.cached_subject_mask
                    .as_ref()
                    .and_then(|opt| opt.as_deref())
            } else {
                None
            };
            self.grid = Some(AsciiGrid::from_image(
                img,
                settings.columns,
                cell_aspect,
                mask_slice,
                settings.bg_mask_threshold,
            ));
            self.cached_cols = settings.columns;
            self.cached_crisp = settings.crisp_bitmap_font;
            self.cached_remove_bg = settings.remove_background;
            self.cached_mask_thresh = settings.bg_mask_threshold;
        }
        self.grid.as_ref().unwrap()
    }

    /// Compute the pixel rectangle (x, y, w, h) of the centered ASCII box inside a target canvas.
    pub fn compute_box_rect(
        canvas_w: u32,
        canvas_h: u32,
        image_aspect: f32,
        settings: &WallpaperSettings,
    ) -> (i32, i32, u32, u32) {
        let scale = settings.box_scale.clamp(0.18, 1.0);
        let max_w = (canvas_w as f32 * scale).max(64.0);
        let max_h = (canvas_h as f32 * scale).max(64.0);

        let (box_w, box_h) = if max_w / max_h > image_aspect {
            let h = max_h;
            let w = h * image_aspect;
            (w, h)
        } else {
            let w = max_w;
            let h = w / image_aspect;
            (w, h)
        };

        let box_w = (box_w.round() as u32).clamp(32, canvas_w);
        let box_h = (box_h.round() as u32).clamp(32, canvas_h);

        let cx = (canvas_w as f32 - box_w as f32) * 0.5 + settings.offset_x * canvas_w as f32;
        let cy = (canvas_h as f32 - box_h as f32) * 0.5 + settings.offset_y * canvas_h as f32;

        let x = cx.round() as i32;
        let y = cy.round() as i32;
        (x, y, box_w, box_h)
    }

    /// Compute the exact rendered pixel dimensions `(actual_w, actual_h)` for a given target box size.
    pub fn compute_box_dimensions(
        &mut self,
        img: &DynamicImage,
        settings: &WallpaperSettings,
        target_box_w: u32,
        target_box_h: u32,
    ) -> (u32, u32) {
        self.ensure_grid(img, settings);
        let (cols, rows) = {
            let g = self.grid.as_ref().unwrap();
            (g.cols, g.rows)
        };
        let cell_w = (target_box_w / cols).max(3);
        let cell_h = (target_box_h / rows).max(4);
        (cell_w * cols, cell_h * rows)
    }

    /// Render ONLY the ASCII box region into a tightly packed RGBA byte buffer (`actual_w * actual_h * 4`).
    pub fn render_box_rgba(
        &mut self,
        img: &DynamicImage,
        settings: &WallpaperSettings,
        target_box_w: u32,
        target_box_h: u32,
        phase: f32,
        out_rgba: &mut Vec<u8>,
    ) -> (u32, u32) {
        let (actual_w, actual_h) =
            self.compute_box_dimensions(img, settings, target_box_w, target_box_h);
        let stride = actual_w as usize * 4;
        let total_bytes = stride * actual_h as usize;
        out_rgba.resize(total_bytes, 0);
        self.render_box_into::<false>(
            img,
            settings,
            target_box_w,
            target_box_h,
            phase,
            out_rgba,
            stride,
        )
    }

    /// Render ONLY the ASCII box region directly in native macOS BGRA32 byte order into a strided
    /// buffer (e.g. a locked GPU-shared `IOSurface`), avoiding both intermediate buffers and RGBA->BGRA copies!
    #[cfg(target_os = "macos")]
    #[allow(clippy::too_many_arguments)]
    pub fn render_box_bgra_strided(
        &mut self,
        img: &DynamicImage,
        settings: &WallpaperSettings,
        target_box_w: u32,
        target_box_h: u32,
        phase: f32,
        dst_bgra: &mut [u8],
        dst_stride: usize,
    ) -> (u32, u32) {
        self.render_box_into::<true>(
            img,
            settings,
            target_box_w,
            target_box_h,
            phase,
            dst_bgra,
            dst_stride,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_box_into<const SWAP_RB: bool>(
        &mut self,
        img: &DynamicImage,
        settings: &WallpaperSettings,
        target_box_w: u32,
        target_box_h: u32,
        phase: f32,
        out_buf: &mut [u8],
        dst_stride: usize,
    ) -> (u32, u32) {
        self.ensure_grid(img, settings);
        let (cols, rows) = {
            let g = self.grid.as_ref().unwrap();
            (g.cols, g.rows)
        };

        let cell_w = (target_box_w / cols).max(3);
        let cell_h = (target_box_h / rows).max(4);
        let actual_w = cell_w * cols;
        let actual_h = cell_h * rows;

        if dst_stride < actual_w as usize * 4 || out_buf.len() < dst_stride * actual_h as usize {
            return (actual_w, actual_h);
        }

        self.ensure_atlas(cell_w, cell_h, settings.ramp, settings.crisp_bitmap_font);
        self.compute_animated_cells(settings, phase);

        let bg = settings.bg_color;

        let atlas = self.atlas.as_ref().unwrap();
        let grid = self.grid.as_ref().unwrap();
        let ramp_len = atlas.ramp_len();
        let cells_src = if settings.glow > 0.01 {
            &self.glow_buf
        } else {
            &self.cell_color_buf
        };

        // Single-pass zero-overdraw cell rasterizer: every pixel in `(actual_w, actual_h)` belongs
        // to exactly one `(row, col)` cell, so we write each pixel ONCE using aligned 32-bit stores!
        let glow_strength = settings.glow.clamp(0.0, 1.0);
        for row in 0..rows {
            let dst_y0 = (row * cell_h) as i32;
            let row_offset = (row * cols) as usize;
            for col in 0..cols {
                let c = cells_src[row_offset + col as usize];
                let luma = c[3];
                if luma <= 0.005 {
                    fill_cell_solid_strided::<SWAP_RB>(
                        out_buf,
                        dst_stride,
                        col * cell_w,
                        row * cell_h,
                        cell_w,
                        cell_h,
                        bg,
                    );
                    continue;
                }
                let char_idx = ((luma.powf(0.82) * (ramp_len - 1) as f32).round() as usize)
                    .clamp(1, ramp_len - 1);
                let mask = atlas.mask(char_idx);
                let r = (c[0].clamp(0.0, 1.0) * 255.0) as u8;
                let g = (c[1].clamp(0.0, 1.0) * 255.0) as u8;
                let b = (c[2].clamp(0.0, 1.0) * 255.0) as u8;

                let cell_bg = if glow_strength > 0.02 && luma > 0.14 {
                    let halo = (luma.powf(0.95) * glow_strength * 0.26).clamp(0.0, 0.28);
                    [
                        (bg[0] as u16 + (r as f32 * halo).round() as u16).min(255) as u8,
                        (bg[1] as u16 + (g as f32 * halo).round() as u16).min(255) as u8,
                        (bg[2] as u16 + (b as f32 * halo).round() as u16).min(255) as u8,
                    ]
                } else {
                    bg
                };

                blit_cell_with_bg_strided::<SWAP_RB>(
                    out_buf,
                    actual_w,
                    actual_h,
                    dst_stride,
                    (col * cell_w) as i32,
                    dst_y0,
                    cell_w,
                    cell_h,
                    mask,
                    [r, g, b],
                    cell_bg,
                );
            }
        }

        // Overlay drifting particles if enabled
        if matches!(
            settings.animation,
            AnimationMode::GlimmerBreeze | AnimationMode::DriftParticles
        ) && settings.particle_density > 0.02
            && settings.anim_intensity > 0.02
        {
            self.render_particles::<SWAP_RB>(
                grid,
                atlas,
                settings,
                phase,
                actual_w,
                actual_h,
                dst_stride,
                bg,
                out_buf,
            );
        }

        // Optional subtle frame border around the box
        if settings.show_box_border && actual_w > 2 && actual_h > 2 {
            draw_rect_border_strided::<SWAP_RB>(
                out_buf,
                actual_w,
                actual_h,
                dst_stride,
                0,
                0,
                actual_w,
                actual_h,
                settings.box_border_color,
            );
        }

        (actual_w, actual_h)
    }

    /// Render the full desktop-proportioned canvas (solid background + centered scaled ASCII box).
    /// Used by the Studio preview, Library thumbnails, GIF exporter, and static PNG export.
    pub fn render_canvas_rgba(
        &mut self,
        img: &DynamicImage,
        settings: &WallpaperSettings,
        canvas_w: u32,
        canvas_h: u32,
        phase: f32,
        box_scratch: &mut Vec<u8>,
        out_canvas: &mut Vec<u8>,
    ) {
        self.ensure_grid(img, settings);
        let image_aspect = self.grid.as_ref().unwrap().image_aspect;
        let (box_x, box_y, target_box_w, target_box_h) =
            Self::compute_box_rect(canvas_w, canvas_h, image_aspect, settings);

        let (actual_w, actual_h) = self.render_box_rgba(
            img,
            settings,
            target_box_w,
            target_box_h,
            phase,
            box_scratch,
        );

        let total_bytes = (canvas_w * canvas_h * 4) as usize;
        out_canvas.resize(total_bytes, 0);
        fill_rgba_solid(out_canvas, settings.bg_color);

        // Re-center actual rendered box inside the target rect
        let dst_x0 = box_x + ((target_box_w as i32 - actual_w as i32) / 2);
        let dst_y0 = box_y + ((target_box_h as i32 - actual_h as i32) / 2);

        for sy in 0..actual_h {
            let dy = dst_y0 + sy as i32;
            if dy < 0 || dy >= canvas_h as i32 {
                continue;
            }
            let x_start = (-dst_x0).max(0) as u32;
            let x_end = (canvas_w as i32 - dst_x0).min(actual_w as i32).max(0) as u32;
            if x_start >= x_end {
                continue;
            }
            let copy_len = ((x_end - x_start) * 4) as usize;
            let src_off = ((sy * actual_w + x_start) * 4) as usize;
            let dst_off = ((dy as u32 * canvas_w + (dst_x0 + x_start as i32) as u32) * 4) as usize;
            out_canvas[dst_off..dst_off + copy_len]
                .copy_from_slice(&box_scratch[src_off..src_off + copy_len]);
        }
    }

    fn ensure_atlas(&mut self, cell_w: u32, cell_h: u32, ramp: CharRamp, crisp_bitmap: bool) {
        let rebuild = match &self.atlas {
            Some(a) => !a.matches(cell_w, cell_h, ramp, crisp_bitmap),
            None => true,
        };
        if rebuild {
            self.atlas = Some(GlyphAtlas::build(cell_w, cell_h, ramp, crisp_bitmap));
        }
    }

    fn compute_animated_cells(&mut self, settings: &WallpaperSettings, phase: f32) {
        let grid = self.grid.as_ref().unwrap();
        let cols = grid.cols;
        let rows = grid.rows;
        let count = (cols * rows) as usize;
        self.cell_color_buf.resize(count, [0.0; 4]);

        let tau = std::f32::consts::TAU;
        let angle = phase.rem_euclid(1.0) * tau;
        let intensity = settings.anim_intensity.clamp(0.0, 1.0);
        let is_breeze = matches!(
            settings.animation,
            AnimationMode::GlimmerBreeze | AnimationMode::BreezeWave
        );
        let is_glimmer = matches!(
            settings.animation,
            AnimationMode::GlimmerBreeze | AnimationMode::Glimmer
        );
        let is_scanline = settings.animation == AnimationMode::ScanlinePulse;

        let primary = [
            settings.primary_color[0] as f32 / 255.0,
            settings.primary_color[1] as f32 / 255.0,
            settings.primary_color[2] as f32 / 255.0,
        ];
        let secondary = [
            settings.secondary_color[0] as f32 / 255.0,
            settings.secondary_color[1] as f32 / 255.0,
            settings.secondary_color[2] as f32 / 255.0,
        ];

        for y in 0..rows {
            let yn = y as f32 / rows.max(1) as f32;
            // Sway stronger in upper/middle canopy, grounded at the base (like the Ginkgo tree!)
            let height_flex = (1.0 - yn).powf(0.75);
            let scan_wave = if is_scanline {
                let d = ((yn - phase).rem_euclid(1.0) - 0.5).abs();
                let band = (1.0 - (d * 10.0).min(1.0)).powi(2);
                band * 0.35 * intensity
            } else {
                0.0
            };

            for x in 0..cols {
                let xn = x as f32 / cols.max(1) as f32;

                // Breeze displacement
                let (sx, sy) = if is_breeze && intensity > 0.01 {
                    let wave = (angle + yn * 5.2 + xn * 2.4).sin() * 0.65
                        + (angle * 2.0 + xn * 7.0 - yn * 3.1).cos() * 0.35;
                    let dx = (wave * intensity * 1.45 * height_flex).round() as i32;
                    let dy = ((angle + xn * 4.5).cos() * intensity * 0.45 * height_flex).round() as i32;
                    (x as i32 - dx, y as i32 - dy)
                } else {
                    (x as i32, y as i32)
                };

                let Some(cell) = grid.get(sx, sy) else {
                    self.cell_color_buf[(y * cols + x) as usize] = [0.0; 4];
                    continue;
                };

                // Tone curve: exposure + contrast + brightness (lifted so ASCII pops vividly on black!)
                let exp = settings.exposure.clamp(0.35, 3.0);
                let exposed_luma = (cell.luma * exp).clamp(0.0, 1.0);
                let mut luma = ((exposed_luma - 0.5) * settings.contrast + 0.5 + settings.brightness)
                    .clamp(0.0, 1.0);

                if luma < settings.dark_threshold {
                    self.cell_color_buf[(y * cols + x) as usize] = [0.0; 4];
                    continue;
                }

                // Remap above dark_threshold to [0, 1] with slight midtone lift
                luma = ((luma - settings.dark_threshold) / (1.0 - settings.dark_threshold).max(0.01))
                    .clamp(0.0, 1.0)
                    .powf(0.82);

                // Organic twinkling glimmer (loopable harmonics)
                let shimmer = if is_glimmer && intensity > 0.01 {
                    let h1 = hash2d(x, y);
                    let h2 = hash2d(x.wrapping_mul(3) + 7, y.wrapping_mul(5) + 13);
                    let s1 = (angle + h1 * tau).sin();
                    let s2 = (angle * 2.0 + h2 * tau).cos();
                    let combined = 0.6 * s1 + 0.4 * s2;
                    // Sparkle peaks on brighter cells
                    let sparkle = if combined > 0.68 && h2 > 0.50 {
                        (combined - 0.68) * 1.45 * intensity
                    } else {
                        0.0
                    };
                    combined * 0.16 * intensity + sparkle
                } else {
                    0.0
                };

                let final_luma = (luma + shimmer + scan_wave).clamp(0.0, 1.0);

                // Normalize chroma so glyph shape carries darkness, NOT double-darkened RGB!
                let max_ch = cell.r.max(cell.g).max(cell.b).max(0.001);
                let norm_r = cell.r / max_ch;
                let norm_g = cell.g / max_ch;
                let norm_b = cell.b / max_ch;
                // Vivid luminous brightness curve (keeps full tonal detail in glyphs while staying bright & glowing!)
                let lum_rgb = (0.46 + 0.68 * final_luma.powf(0.62) + shimmer * 0.45 + scan_wave).clamp(0.0, 1.22);

                // Compute RGB based on ColorMode
                let (mut r, mut g, mut b) = match settings.color_mode {
                    ColorMode::Original => {
                        let (hr, hg, hb) =
                            adjust_hsv(norm_r, norm_g, norm_b, settings.hue_shift, settings.saturation);
                        (hr * lum_rgb, hg * lum_rgb, hb * lum_rgb)
                    }
                    ColorMode::Tinted => {
                        let (ar, ag, ab) =
                            adjust_hsv(norm_r, norm_g, norm_b, settings.hue_shift, settings.saturation);
                        let t = settings.tint_strength.clamp(0.0, 1.0);
                        (
                            (ar * (1.0 - t) + primary[0] * t) * lum_rgb,
                            (ag * (1.0 - t) + primary[1] * t) * lum_rgb,
                            (ab * (1.0 - t) + primary[2] * t) * lum_rgb,
                        )
                    }
                    ColorMode::Duotone => {
                        let t = final_luma.powf(0.75);
                        let duotone_lift = (0.85 + 0.35 * final_luma + shimmer * 0.45).max(0.0);
                        (
                            (secondary[0] + (primary[0] - secondary[0]) * t) * duotone_lift,
                            (secondary[1] + (primary[1] - secondary[1]) * t) * duotone_lift,
                            (secondary[2] + (primary[2] - secondary[2]) * t) * duotone_lift,
                        )
                    }
                };

                // Specular highlight sparkle on very bright twinkling cells
                if final_luma > 0.88 {
                    let spec = ((final_luma - 0.88) / 0.12).clamp(0.0, 1.0) * 0.35;
                    r += spec;
                    g += spec;
                    b += spec;
                }

                r = r.clamp(0.0, 1.0);
                g = g.clamp(0.0, 1.0);
                b = b.clamp(0.0, 1.0);

                self.cell_color_buf[(y * cols + x) as usize] = [r, g, b, final_luma];
            }
        }

        // Fast cell-space luminous glow halo (gives that warm CRT/neon bloom from the video!)
        if settings.glow > 0.01 {
            self.glow_buf.resize(count, [0.0; 4]);
            let glow_k = settings.glow.clamp(0.0, 1.0) * 0.42;
            for y in 0..rows as i32 {
                for x in 0..cols as i32 {
                    let idx = (y as u32 * cols + x as u32) as usize;
                    let base = self.cell_color_buf[idx];
                    let mut acc_r = 0.0f32;
                    let mut acc_g = 0.0f32;
                    let mut acc_b = 0.0f32;
                    let mut acc_l = 0.0f32;

                    for &(dx, dy, w) in &[
                        (-1, 0, 0.22f32),
                        (1, 0, 0.22),
                        (0, -1, 0.22),
                        (0, 1, 0.22),
                        (-1, -1, 0.03),
                        (1, -1, 0.03),
                        (-1, 1, 0.03),
                        (1, 1, 0.03),
                    ] {
                        let nx = x + dx;
                        let ny = y + dy;
                        if nx >= 0 && ny >= 0 && nx < cols as i32 && ny < rows as i32 {
                            let n = self.cell_color_buf[(ny as u32 * cols + nx as u32) as usize];
                            if n[3] > 0.35 {
                                let excess = (n[3] - 0.35) * w;
                                acc_r += n[0] * excess;
                                acc_g += n[1] * excess;
                                acc_b += n[2] * excess;
                                acc_l += excess;
                            }
                        }
                    }

                    let out_l = (base[3] + acc_l * glow_k * 1.15).clamp(0.0, 1.0);
                    let out_r = (base[0] + acc_r * glow_k).clamp(0.0, 1.0);
                    let out_g = (base[1] + acc_g * glow_k).clamp(0.0, 1.0);
                    let out_b = (base[2] + acc_b * glow_k).clamp(0.0, 1.0);
                    self.glow_buf[idx] = [out_r, out_g, out_b, out_l];
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_particles<const SWAP_RB: bool>(
        &self,
        grid: &AsciiGrid,
        atlas: &GlyphAtlas,
        settings: &WallpaperSettings,
        phase: f32,
        actual_w: u32,
        actual_h: u32,
        dst_stride: usize,
        bg: [u8; 3],
        out_buf: &mut [u8],
    ) {
        if grid.emitters.is_empty() {
            return;
        }
        let active_count = ((grid.emitters.len() as f32) * settings.particle_density.clamp(0.0, 1.0))
            .ceil() as usize;
        let tau = std::f32::consts::TAU;
        let primary = [
            settings.primary_color[0] as f32 / 255.0,
            settings.primary_color[1] as f32 / 255.0,
            settings.primary_color[2] as f32 / 255.0,
        ];

        for (i, &(ex, ey, er, eg, eb, seed)) in grid.emitters.iter().take(active_count).enumerate() {
            // Seamlessly looping life t in [0, 1)
            let t = (phase + seed).rem_euclid(1.0);
            let fall_dist = (grid.rows as f32 - ey).max(4.0) * 0.92;
            let py_cell = ey + t * fall_dist;
            let drift_x = (t * tau + seed * tau).sin() * (2.2 * settings.anim_intensity)
                + t * 1.6 * settings.anim_intensity * (if i % 2 == 0 { 1.0 } else { -0.5 });
            let px_cell = ex + drift_x;

            let col = px_cell.round() as i32;
            let row = py_cell.round() as i32;
            if col < 0 || row < 0 || col >= grid.cols as i32 || row >= grid.rows as i32 {
                continue;
            }

            // Fade in & fade out smoothly
            let alpha_curve = (t * std::f32::consts::PI).sin().powf(0.75);
            let twinkle = 0.7 + 0.3 * (t * tau * 3.0 + seed * 9.0).sin();
            let brightness = (alpha_curve * twinkle * 0.95).clamp(0.0, 1.0);
            if brightness < 0.12 {
                continue;
            }

            // Normalize chroma just like main ASCII cells so particles on rich purple/blue logos glow vividly!
            let max_ch = er.max(eg).max(eb).max(0.001);
            let nr = er / max_ch;
            let ng = eg / max_ch;
            let nb = eb / max_ch;
            let (cr, cg, cb) = match settings.color_mode {
                ColorMode::Original => adjust_hsv(nr, ng, nb, settings.hue_shift, settings.saturation),
                ColorMode::Tinted => {
                    let (ar, ag, ab) = adjust_hsv(nr, ng, nb, settings.hue_shift, settings.saturation);
                    let k = settings.tint_strength;
                    (
                        ar * (1.0 - k) + primary[0] * k,
                        ag * (1.0 - k) + primary[1] * k,
                        ab * (1.0 - k) + primary[2] * k,
                    )
                }
                ColorMode::Duotone => (primary[0], primary[1], primary[2]),
            };

            let rgb = [
                (cr * brightness * 255.0).clamp(0.0, 255.0) as u8,
                (cg * brightness * 255.0).clamp(0.0, 255.0) as u8,
                (cb * brightness * 255.0).clamp(0.0, 255.0) as u8,
            ];
            let mask = atlas.particle_mask(i + (t * 4.0) as usize);
            blit_mask_strided::<SWAP_RB>(
                out_buf,
                actual_w,
                actual_h,
                dst_stride,
                col * atlas.cell_w as i32,
                row * atlas.cell_h as i32,
                atlas.cell_w,
                atlas.cell_h,
                mask,
                rgb,
                bg,
            );
        }
    }
}

#[inline(always)]
fn div255(v: u32) -> u8 {
    ((v + 1 + (v >> 8)) >> 8) as u8
}

#[inline(always)]
fn pack_pixel<const SWAP_RB: bool>(c0: u8, c1: u8, c2: u8) -> u32 {
    if SWAP_RB {
        u32::from_ne_bytes([c2, c1, c0, 255])
    } else {
        u32::from_ne_bytes([c0, c1, c2, 255])
    }
}

#[inline]
fn fill_rgba_solid(buf: &mut [u8], rgb: [u8; 3]) {
    let word = u32::from_ne_bytes([rgb[0], rgb[1], rgb[2], 255]);
    // SAFETY: u32 has no invalid bit patterns; align_to_mut handles any unaligned edges safely
    let (pre, mid, post) = unsafe { buf.align_to_mut::<u32>() };
    if pre.is_empty() && post.is_empty() {
        mid.fill(word);
    } else {
        let pixel = [rgb[0], rgb[1], rgb[2], 255u8];
        for chunk in buf.chunks_exact_mut(4) {
            chunk.copy_from_slice(&pixel);
        }
    }
}

#[inline]
fn fill_cell_solid_strided<const SWAP_RB: bool>(
    buf: &mut [u8],
    dst_stride: usize,
    x0: u32,
    y0: u32,
    cell_w: u32,
    cell_h: u32,
    rgb: [u8; 3],
) {
    let word = pack_pixel::<SWAP_RB>(rgb[0], rgb[1], rgb[2]);
    let x_off = x0 as usize * 4;
    let row_bytes = cell_w as usize * 4;
    for my in 0..cell_h as usize {
        let start = (y0 as usize + my) * dst_stride + x_off;
        let row = &mut buf[start..start + row_bytes];
        let (pre, mid, post) = unsafe { row.align_to_mut::<u32>() };
        if pre.is_empty() && post.is_empty() {
            mid.fill(word);
        } else {
            let px = word.to_ne_bytes();
            for chunk in row.chunks_exact_mut(4) {
                chunk.copy_from_slice(&px);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn blit_cell_with_bg_strided<const SWAP_RB: bool>(
    dst: &mut [u8],
    dst_w: u32,
    dst_h: u32,
    dst_stride: usize,
    x0: i32,
    y0: i32,
    cell_w: u32,
    cell_h: u32,
    mask: &[u8],
    fg: [u8; 3],
    cell_bg: [u8; 3],
) {
    let x_end = (x0 + cell_w as i32).min(dst_w as i32);
    let y_end = (y0 + cell_h as i32).min(dst_h as i32);
    if x0 < 0 || y0 < 0 || x_end <= x0 || y_end <= y0 {
        blit_mask_strided::<SWAP_RB>(
            dst,
            dst_w,
            dst_h,
            dst_stride,
            x0,
            y0,
            cell_w,
            cell_h,
            mask,
            fg,
            cell_bg,
        );
        return;
    }
    let ux0 = x0 as usize;
    let uy0 = y0 as usize;
    let cw = (x_end - x0) as usize;
    let ch = (y_end - y0) as usize;
    let m_stride = cell_w as usize;

    let (fc0, fc1, fc2) = if SWAP_RB {
        (fg[2], fg[1], fg[0])
    } else {
        (fg[0], fg[1], fg[2])
    };
    let (bc0, bc1, bc2) = if SWAP_RB {
        (cell_bg[2], cell_bg[1], cell_bg[0])
    } else {
        (cell_bg[0], cell_bg[1], cell_bg[2])
    };
    let fg_word = u32::from_ne_bytes([fc0, fc1, fc2, 255]);
    let bg_word = u32::from_ne_bytes([bc0, bc1, bc2, 255]);
    let bg_is_black = bc0 == 0 && bc1 == 0 && bc2 == 0;

    for my in 0..ch {
        let mask_row = &mask[my * m_stride..my * m_stride + cw];
        let row_start = (uy0 + my) * dst_stride + ux0 * 4;
        let dst_row = &mut dst[row_start..row_start + cw * 4];
        let (pre, mid, post) = unsafe { dst_row.align_to_mut::<u32>() };
        if pre.is_empty() && post.is_empty() {
            if bg_is_black {
                for (&a, px) in mask_row.iter().zip(mid.iter_mut()) {
                    *px = if a == 0 {
                        bg_word
                    } else if a == 255 {
                        fg_word
                    } else {
                        let a32 = a as u32;
                        u32::from_ne_bytes([
                            div255(fc0 as u32 * a32),
                            div255(fc1 as u32 * a32),
                            div255(fc2 as u32 * a32),
                            255,
                        ])
                    };
                }
            } else {
                for (&a, px) in mask_row.iter().zip(mid.iter_mut()) {
                    *px = if a == 0 {
                        bg_word
                    } else if a == 255 {
                        fg_word
                    } else {
                        let a32 = a as u32;
                        let inv = 255 - a32;
                        u32::from_ne_bytes([
                            div255(fc0 as u32 * a32 + bc0 as u32 * inv),
                            div255(fc1 as u32 * a32 + bc1 as u32 * inv),
                            div255(fc2 as u32 * a32 + bc2 as u32 * inv),
                            255,
                        ])
                    };
                }
            }
        } else {
            for (mx, &a) in mask_row.iter().enumerate() {
                let off = mx * 4;
                let word = if a == 0 {
                    bg_word
                } else if a == 255 {
                    fg_word
                } else {
                    let a32 = a as u32;
                    let inv = 255 - a32;
                    u32::from_ne_bytes([
                        div255(fc0 as u32 * a32 + bc0 as u32 * inv),
                        div255(fc1 as u32 * a32 + bc1 as u32 * inv),
                        div255(fc2 as u32 * a32 + bc2 as u32 * inv),
                        255,
                    ])
                };
                dst_row[off..off + 4].copy_from_slice(&word.to_ne_bytes());
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn blit_mask_strided<const SWAP_RB: bool>(
    dst: &mut [u8],
    dst_w: u32,
    dst_h: u32,
    dst_stride: usize,
    x0: i32,
    y0: i32,
    cell_w: u32,
    cell_h: u32,
    mask: &[u8],
    fg: [u8; 3],
    bg: [u8; 3],
) {
    let (fc0, fc1, fc2) = if SWAP_RB {
        (fg[2], fg[1], fg[0])
    } else {
        (fg[0], fg[1], fg[2])
    };
    let (bc0, bc1, bc2) = if SWAP_RB {
        (bg[2], bg[1], bg[0])
    } else {
        (bg[0], bg[1], bg[2])
    };
    for my in 0..cell_h {
        let dy = y0 + my as i32;
        if dy < 0 || dy >= dst_h as i32 {
            continue;
        }
        let row_mask = (my * cell_w) as usize;
        let row_dst = dy as usize * dst_stride;
        for mx in 0..cell_w {
            let a = mask[row_mask + mx as usize];
            if a == 0 {
                continue;
            }
            let dx = x0 + mx as i32;
            if dx < 0 || dx >= dst_w as i32 {
                continue;
            }
            let off = row_dst + dx as usize * 4;
            if a == 255 {
                dst[off] = fc0;
                dst[off + 1] = fc1;
                dst[off + 2] = fc2;
                dst[off + 3] = 255;
            } else {
                let a32 = a as u32;
                let inv = 255 - a32;
                // Blend over existing pixel (or bg) with additive-ish clarity
                let b0 = dst[off].max(bc0) as u32;
                let b1 = dst[off + 1].max(bc1) as u32;
                let b2 = dst[off + 2].max(bc2) as u32;
                dst[off] = div255(fc0 as u32 * a32 + b0 * inv);
                dst[off + 1] = div255(fc1 as u32 * a32 + b1 * inv);
                dst[off + 2] = div255(fc2 as u32 * a32 + b2 * inv);
                dst[off + 3] = 255;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_rect_border_strided<const SWAP_RB: bool>(
    buf: &mut [u8],
    w: u32,
    h: u32,
    dst_stride: usize,
    x0: u32,
    y0: u32,
    rw: u32,
    rh: u32,
    color: [u8; 3],
) {
    let x1 = (x0 + rw).saturating_sub(1).min(w.saturating_sub(1));
    let y1 = (y0 + rh).saturating_sub(1).min(h.saturating_sub(1));
    for x in x0..=x1 {
        set_px_strided::<SWAP_RB>(buf, dst_stride, x, y0, color);
        set_px_strided::<SWAP_RB>(buf, dst_stride, x, y1, color);
    }
    for y in y0..=y1 {
        set_px_strided::<SWAP_RB>(buf, dst_stride, x0, y, color);
        set_px_strided::<SWAP_RB>(buf, dst_stride, x1, y, color);
    }
}

#[inline]
fn set_px_strided<const SWAP_RB: bool>(buf: &mut [u8], dst_stride: usize, x: u32, y: u32, c: [u8; 3]) {
    let off = y as usize * dst_stride + x as usize * 4;
    if off + 3 < buf.len() {
        if SWAP_RB {
            buf[off] = c[2];
            buf[off + 1] = c[1];
            buf[off + 2] = c[0];
        } else {
            buf[off] = c[0];
            buf[off + 1] = c[1];
            buf[off + 2] = c[2];
        }
        buf[off + 3] = 255;
    }
}

#[inline]
fn hash2d(x: u32, y: u32) -> f32 {
    let mut n = x.wrapping_mul(374_761_393).wrapping_add(y.wrapping_mul(668_265_263));
    n = (n ^ (n >> 13)).wrapping_mul(1_274_126_177);
    let bits = n ^ (n >> 16);
    (bits & 0x00ff_ffff) as f32 / 16_777_216.0
}

fn adjust_hsv(r: f32, g: f32, b: f32, hue_deg: f32, sat_mul: f32) -> (f32, f32, f32) {
    if hue_deg.abs() < 0.01 && (sat_mul - 1.0).abs() < 0.01 {
        return (r, g, b);
    }
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;

    let mut h = if delta < 1e-5 {
        0.0
    } else if (max - r).abs() < 1e-5 {
        60.0 * (((g - b) / delta).rem_euclid(6.0))
    } else if (max - g).abs() < 1e-5 {
        60.0 * (((b - r) / delta) + 2.0)
    } else {
        60.0 * (((r - g) / delta) + 4.0)
    };

    let s = if max < 1e-5 { 0.0 } else { delta / max };
    let v = max;

    h = (h + hue_deg).rem_euclid(360.0);
    let s = (s * sat_mul).clamp(0.0, 1.0);

    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r1, g1, b1) = match h as i32 {
        0..=59 => (c, x, 0.0),
        60..=119 => (x, c, 0.0),
        120..=179 => (0.0, c, x),
        180..=239 => (0.0, x, c),
        240..=299 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    ((r1 + m).clamp(0.0, 1.0), (g1 + m).clamp(0.0, 1.0), (b1 + m).clamp(0.0, 1.0))
}

/// Encode an RGBA buffer to PNG bytes (for thumbnails / static wallpaper export).
pub fn rgba_to_png_bytes(rgba: &[u8], w: u32, h: u32) -> Result<Vec<u8>, String> {
    let img: RgbaImage = ImageBuffer::from_raw(w, h, rgba.to_vec())
        .ok_or_else(|| "Invalid RGBA buffer dimensions".to_string())?;
    let mut cursor = std::io::Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(img)
        .write_to(&mut cursor, image::ImageFormat::Png)
        .map_err(|e| format!("PNG encode failed: {e}"))?;
    Ok(cursor.into_inner())
}

/// Downscale an imported image so storage in SQLite stays fast & compact while preserving crisp detail (max 1600px).
pub fn normalize_source_image(img: DynamicImage) -> (DynamicImage, Vec<u8>) {
    let (w, h) = img.dimensions();
    let max_dim = 1600;
    let normalized = if w > max_dim || h > max_dim {
        img.resize(max_dim, max_dim, image::imageops::FilterType::Lanczos3)
    } else {
        img
    };
    let mut cursor = std::io::Cursor::new(Vec::new());
    let _ = normalized.write_to(&mut cursor, image::ImageFormat::Png);
    (normalized, cursor.into_inner())
}

pub fn load_image_from_path(path: &Path) -> Result<(DynamicImage, Vec<u8>), String> {
    let img = image::open(path).map_err(|e| format!("Failed to open image: {e}"))?;
    Ok(normalize_source_image(img))
}

/// Generates a rich procedural Golden Ginkgo Tree sample image so first launch
/// immediately matches the glowing autumn ASCII aesthetic before importing a photo.
pub fn generate_ginkgo_sample() -> DynamicImage {
    let w = 640u32;
    let h = 480u32;
    let mut img = ImageBuffer::<Rgb<u8>, Vec<u8>>::from_pixel(w, h, Rgb([0, 0, 0]));

    // Subtle glowing ground bed of fallen golden leaves
    for y in 420..h {
        let yn = (y - 420) as f32 / (h - 420) as f32;
        for x in 0..w {
            let xn = (x as f32 / w as f32 - 0.5).abs() * 2.0;
            let falloff = (1.0 - xn * xn).max(0.0) * (1.0 - yn * 0.65);
            let n = hash2d(x / 3, y / 2);
            if falloff * n > 0.24 {
                let b = (falloff * n * 165.0).clamp(0.0, 210.0) as u8;
                img.put_pixel(x, y, Rgb([b, (b as f32 * 0.72) as u8, (b as f32 * 0.34) as u8]));
            }
        }
    }

    // Gnarled trunk & major boughs
    let draw_limb = |img: &mut ImageBuffer<Rgb<u8>, Vec<u8>>,
                     x0: f32,
                     y0: f32,
                     x1: f32,
                     y1: f32,
                     r0: f32,
                     r1: f32,
                     bend: f32| {
        let steps = 160;
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let cx = x0 + (x1 - x0) * t + (t * std::f32::consts::PI).sin() * bend;
            let cy = y0 + (y1 - y0) * t;
            let rad = r0 + (r1 - r0) * t;
            let ir = rad.ceil() as i32;
            for dy in -ir..=ir {
                for dx in -ir..=ir {
                    let dist = ((dx * dx + dy * dy) as f32).sqrt();
                    if dist <= rad {
                        let px = (cx as i32 + dx).clamp(0, w as i32 - 1) as u32;
                        let py = (cy as i32 + dy).clamp(0, h as i32 - 1) as u32;
                        let shade = (1.0 - (dist / rad.max(1.0)) * 0.45) * (0.82 + 0.22 * (dx as f32 / rad.max(1.0)));
                        let r = (185.0 * shade).clamp(60.0, 225.0) as u8;
                        let g = (130.0 * shade).clamp(42.0, 168.0) as u8;
                        let b = (82.0 * shade).clamp(24.0, 112.0) as u8;
                        img.put_pixel(px, py, Rgb([r, g, b]));
                    }
                }
            }
        }
    };

    // Main trunk + roots
    draw_limb(&mut img, 322.0, 442.0, 316.0, 260.0, 28.0, 16.0, -7.0);
    draw_limb(&mut img, 320.0, 438.0, 268.0, 452.0, 14.0, 3.0, -6.0);
    draw_limb(&mut img, 324.0, 438.0, 378.0, 452.0, 14.0, 3.0, 6.0);
    // Primary branches
    draw_limb(&mut img, 314.0, 286.0, 195.0, 205.0, 13.0, 4.5, -16.0);
    draw_limb(&mut img, 318.0, 282.0, 445.0, 200.0, 13.0, 4.5, 18.0);
    draw_limb(&mut img, 316.0, 268.0, 250.0, 140.0, 11.0, 3.5, -12.0);
    draw_limb(&mut img, 318.0, 268.0, 385.0, 138.0, 11.0, 3.5, 12.0);
    draw_limb(&mut img, 317.0, 260.0, 318.0, 118.0, 10.0, 3.0, 4.0);
    draw_limb(&mut img, 235.0, 230.0, 135.0, 248.0, 7.5, 2.5, -10.0);
    draw_limb(&mut img, 405.0, 228.0, 505.0, 246.0, 7.5, 2.5, 10.0);

    // Layered golden Ginkgo foliage clusters
    let clusters: &[(f32, f32, f32, f32, f32)] = &[
        // (cx, cy, rx, ry, warmth)
        (320.0, 112.0, 105.0, 62.0, 1.0),
        (225.0, 145.0, 96.0, 58.0, 0.94),
        (415.0, 148.0, 98.0, 58.0, 0.96),
        (145.0, 212.0, 95.0, 56.0, 0.88),
        (495.0, 212.0, 95.0, 56.0, 0.90),
        (248.0, 205.0, 88.0, 52.0, 0.92),
        (392.0, 208.0, 88.0, 52.0, 0.91),
        (110.0, 275.0, 72.0, 45.0, 0.82),
        (530.0, 276.0, 72.0, 45.0, 0.84),
        (195.0, 278.0, 76.0, 44.0, 0.85),
        (445.0, 280.0, 76.0, 44.0, 0.85),
        (320.0, 178.0, 92.0, 48.0, 1.0),
        (170.0, 178.0, 72.0, 44.0, 0.92),
        (470.0, 180.0, 72.0, 44.0, 0.93),
    ];

    for &(cx, cy, rx, ry, warmth) in clusters {
        let x0 = (cx - rx).max(0.0) as u32;
        let x1 = (cx + rx).min((w - 1) as f32) as u32;
        let y0 = (cy - ry).max(0.0) as u32;
        let y1 = (cy + ry).min((h - 1) as f32) as u32;

        for y in y0..=y1 {
            for x in x0..=x1 {
                let dx = (x as f32 - cx) / rx;
                let dy = (y as f32 - cy) / ry;
                let d2 = dx * dx + dy * dy;
                // Organic lobed edge
                let angle = dy.atan2(dx);
                let lobe = 0.86 + 0.16 * (angle * 5.0 + cx * 0.03).sin() + 0.10 * (angle * 9.0).cos();
                if d2 < lobe * lobe {
                    let edge = (1.0 - (d2.sqrt() / lobe)).clamp(0.0, 1.0);
                    let grain = 0.48 + 0.52 * hash2d(x / 5, y / 5);
                    let top_light = (0.76 - dy * 0.45).clamp(0.28, 1.15);
                    let intensity = (edge.powf(0.45) * grain * top_light * warmth).clamp(0.0, 1.0);
                    if intensity < 0.16 {
                        continue;
                    }
                    // Rich warm golden-yellow to cream-white highlights with leaf-cluster depth
                    let r = (255.0 * intensity.powf(0.62)).clamp(0.0, 255.0) as u8;
                    let g = (224.0 * intensity.powf(0.78)).clamp(0.0, 255.0) as u8;
                    let b = (138.0 * intensity.powf(1.18)).clamp(0.0, 255.0) as u8;
                    let existing = img.get_pixel(x, y);
                    img.put_pixel(
                        x,
                        y,
                        Rgb([
                            existing[0].max(r),
                            existing[1].max(g),
                            existing[2].max(b),
                        ]),
                    );
                }
            }
        }
    }

    DynamicImage::ImageRgb8(img)
}
