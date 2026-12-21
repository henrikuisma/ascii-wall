use std::io::{Read, Write};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use image::codecs::jpeg::JpegEncoder;
use image::DynamicImage;
use serde::{Deserialize, Serialize};

use crate::model::WallpaperSettings;

const FULL_PREFIX: &str = "AW1:";
const PRESET_PREFIX: &str = "AWP1:";
const MAX_DECOMPRESSED_BYTES: usize = 512 * 1024; // 512 KB safety limit

#[derive(Debug, Serialize, Deserialize)]
struct FullSharePayload {
    name: String,
    settings: WallpaperSettings,
    /// Compact JPEG-encoded source image (max 192px) so the wallpaper can be shared without files.
    image_jpeg_b64: String,
}

#[derive(Debug)]
pub enum DecodedShareCode {
    /// Complete wallpaper (name + settings + embedded source image).
    FullWallpaper {
        name: String,
        settings: WallpaperSettings,
        image: DynamicImage,
        source_png: Vec<u8>,
    },
    /// Style preset only (applies colors, framing, and animation settings to the current image).
    StylePreset { settings: WallpaperSettings },
}

/// Export a self-contained wallpaper code (`AW1:...`) that includes a compact source image
/// + all settings so another user can import it directly without needing the original file.
/// Preserves alpha transparency (compact PNG) for transparent PNG logos, and uses compact JPEG for photos!
pub fn encode_full_share_code(
    name: &str,
    settings: &WallpaperSettings,
    source_img: &DynamicImage,
) -> Result<String, String> {
    // Downscale only if larger than 192px (never upscale small icons/logos!)
    let compact = if source_img.width() > 192 || source_img.height() > 192 {
        source_img.resize(192, 192, image::imageops::FilterType::Lanczos3)
    } else {
        source_img.clone()
    };
    let rgba = compact.to_rgba8();
    let has_alpha = rgba.pixels().any(|p| p[3] < 250);

    let img_bytes = if has_alpha {
        let mut cursor = std::io::Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(rgba)
            .write_to(&mut cursor, image::ImageFormat::Png)
            .map_err(|e| format!("Failed to encode transparent share image: {e}"))?;
        cursor.into_inner()
    } else {
        let rgb = compact.to_rgb8();
        let mut jpeg_bytes = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut jpeg_bytes, 74);
        encoder
            .encode_image(&rgb)
            .map_err(|e| format!("Failed to encode compact share image: {e}"))?;
        jpeg_bytes
    };

    let payload = FullSharePayload {
        name: name.trim().to_string(),
        settings: settings.clone(),
        image_jpeg_b64: URL_SAFE_NO_PAD.encode(&img_bytes),
    };

    let json = serde_json::to_vec(&payload).map_err(|e| format!("Serialize error: {e}"))?;
    let compressed = zlib_compress(&json)?;
    Ok(format!("{FULL_PREFIX}{}", URL_SAFE_NO_PAD.encode(compressed)))
}

/// Export a tiny style preset code (`AWP1:...`) containing only colors, box scale, and animation settings.
pub fn encode_preset_code(settings: &WallpaperSettings) -> Result<String, String> {
    let json = serde_json::to_vec(settings).map_err(|e| format!("Serialize error: {e}"))?;
    let compressed = zlib_compress(&json)?;
    Ok(format!("{PRESET_PREFIX}{}", URL_SAFE_NO_PAD.encode(compressed)))
}

/// Decode either a full wallpaper code (`AW1:...`) or a style preset code (`AWP1:...`).
pub fn decode_share_code(raw: &str) -> Result<DecodedShareCode, String> {
    let trimmed: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    if let Some(body) = trimmed.strip_prefix(FULL_PREFIX) {
        let compressed = URL_SAFE_NO_PAD
            .decode(body)
            .map_err(|_| "Invalid base64 data in wallpaper code.".to_string())?;
        let json = zlib_decompress(&compressed)?;
        let payload: FullSharePayload = serde_json::from_slice(&json)
            .map_err(|_| "Invalid wallpaper code structure.".to_string())?;
        let jpeg = URL_SAFE_NO_PAD
            .decode(&payload.image_jpeg_b64)
            .map_err(|_| "Invalid embedded image in wallpaper code.".to_string())?;
        let img = image::load_from_memory(&jpeg)
            .map_err(|_| "Failed to decode embedded image in wallpaper code.".to_string())?;
        let mut png_cursor = std::io::Cursor::new(Vec::new());
        img.write_to(&mut png_cursor, image::ImageFormat::Png)
            .map_err(|e| format!("Failed to convert imported image: {e}"))?;

        let name = if payload.name.trim().is_empty() {
            "Imported Wallpaper".to_string()
        } else {
            payload.name
        };

        Ok(DecodedShareCode::FullWallpaper {
            name,
            settings: payload.settings,
            image: img,
            source_png: png_cursor.into_inner(),
        })
    } else if let Some(body) = trimmed.strip_prefix(PRESET_PREFIX) {
        let compressed = URL_SAFE_NO_PAD
            .decode(body)
            .map_err(|_| "Invalid base64 data in preset code.".to_string())?;
        let json = zlib_decompress(&compressed)?;
        let settings: WallpaperSettings = serde_json::from_slice(&json)
            .map_err(|_| "Invalid preset code structure.".to_string())?;
        Ok(DecodedShareCode::StylePreset { settings })
    } else {
        Err("Unrecognized code. Expected a code starting with AW1: or AWP1:.".to_string())
    }
}

fn zlib_compress(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
    encoder
        .write_all(data)
        .map_err(|e| format!("Compression failed: {e}"))?;
    encoder
        .finish()
        .map_err(|e| format!("Compression finish failed: {e}"))
}

fn zlib_decompress(data: &[u8]) -> Result<Vec<u8>, String> {
    let decoder = ZlibDecoder::new(data);
    let mut limited = decoder.take((MAX_DECOMPRESSED_BYTES + 1) as u64);
    let mut out = Vec::new();
    limited
        .read_to_end(&mut out)
        .map_err(|_| "Failed to decompress share code.".to_string())?;
    if out.len() > MAX_DECOMPRESSED_BYTES {
        return Err("Share code exceeds maximum safe size.".to_string());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ascii_engine::generate_ginkgo_sample;

    #[test]
    fn roundtrip_full_wallpaper_code() {
        let img = generate_ginkgo_sample();
        let mut settings = WallpaperSettings::default();
        settings.box_scale = 0.55;
        settings.columns = 96;
        settings.bg_color = [10, 12, 16];

        let code = encode_full_share_code("My Ginkgo", &settings, &img).unwrap();
        assert!(code.starts_with("AW1:"));

        match decode_share_code(&code).unwrap() {
            DecodedShareCode::FullWallpaper {
                name,
                settings: decoded,
                image,
                source_png,
            } => {
                assert_eq!(name, "My Ginkgo");
                assert!((decoded.box_scale - 0.55).abs() < 1e-4);
                assert_eq!(decoded.columns, 96);
                assert_eq!(decoded.bg_color, [10, 12, 16]);
                assert!(image.width() > 0 && image.height() > 0);
                assert!(!source_png.is_empty());
            }
            _ => panic!("Expected FullWallpaper variant"),
        }
    }

    #[test]
    fn roundtrip_preset_code() {
        let mut settings = WallpaperSettings::default();
        settings.hue_shift = 42.0;
        settings.glow = 0.75;

        let code = encode_preset_code(&settings).unwrap();
        assert!(code.starts_with("AWP1:"));

        match decode_share_code(&code).unwrap() {
            DecodedShareCode::StylePreset { settings: decoded } => {
                assert!((decoded.hue_shift - 42.0).abs() < 1e-4);
                assert!((decoded.glow - 0.75).abs() < 1e-4);
            }
            _ => panic!("Expected StylePreset variant"),
        }
    }

    #[test]
    fn full_share_code_preserves_png_transparency() {
        let mut rgba = image::RgbaImage::from_pixel(64, 64, image::Rgba([0, 0, 0, 0]));
        for y in 20..44 {
            for x in 20..44 {
                rgba.put_pixel(x, y, image::Rgba([78, 0, 142, 255]));
            }
        }
        let img = DynamicImage::ImageRgba8(rgba);
        let code = encode_full_share_code("Alpha Logo", &WallpaperSettings::default(), &img).unwrap();
        match decode_share_code(&code).unwrap() {
            DecodedShareCode::FullWallpaper { image, .. } => {
                let decoded_rgba = image.to_rgba8();
                assert_eq!(decoded_rgba.get_pixel(0, 0)[3], 0, "Corner must remain transparent");
                assert_eq!(decoded_rgba.get_pixel(32, 32)[3], 255, "Center logo must remain opaque");
            }
            _ => panic!("Expected FullWallpaper"),
        }
    }
}
