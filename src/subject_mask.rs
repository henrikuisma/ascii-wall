use image::DynamicImage;

/// Human-readable label of the active local background-removal backend on this OS.
pub fn active_backend_label() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "Apple Vision Neural Engine (0 MB)"
    }
    #[cfg(all(not(target_os = "macos"), feature = "embed-u2netp"))]
    {
        "Local U2-NetP ONNX (tract-onnx)"
    }
    #[cfg(all(not(target_os = "macos"), not(feature = "embed-u2netp")))]
    {
        "Local ONNX / Border Flood-Fill"
    }
}

/// Compute a grayscale foreground subject mask (`width * height`, values `0..=255` where `255` = subject,
/// `0` = background).
///
/// - **macOS**: Native Apple Vision (`VNGenerateForegroundInstanceMaskRequest`) on Neural Engine (0 MB).
/// - **Windows / Linux**: Pure-Rust `tract-onnx` running lightweight `u2netp.onnx` (4.7 MB, embedded in
///   release builds via `--features embed-u2netp` or loaded from `<data_dir>/models/u2netp.onnx`),
///   with an automatic 0 MB pure-Rust border flood-fill fallback if no model is present.
pub fn compute_subject_mask(img: &DynamicImage) -> Result<Vec<u8>, String> {
    #[cfg(target_os = "macos")]
    {
        match macos_vision::compute_subject_mask_vision(img) {
            Ok(mask) => Ok(mask),
            Err(_) => Ok(fallback_border_mask(img)),
        }
    }

    #[cfg(not(target_os = "macos"))]
    {
        match onnx_u2netp::compute_subject_mask_onnx(img) {
            Ok(mask) => Ok(mask),
            Err(_) => Ok(fallback_border_mask(img)),
        }
    }
}

/// Zero-dependency pure-Rust border-sampled soft flood-fill fallback.
/// Samples perimeter pixels to estimate background color(s) and floods inward from image edges,
/// leaving the centered foreground subject intact (`255`) and background dark (`0`).
pub fn fallback_border_mask(img: &DynamicImage) -> Vec<u8> {
    let rgb = img.to_rgb8();
    let (w, h) = rgb.dimensions();
    if w == 0 || h == 0 {
        return Vec::new();
    }

    // Estimate dominant background color from the 4 border edges
    let mut sum_r = 0u64;
    let mut sum_g = 0u64;
    let mut sum_b = 0u64;
    let mut border_n = 0u64;

    for x in 0..w {
        for &y in &[0, h - 1] {
            let p = rgb.get_pixel(x, y);
            sum_r += p[0] as u64;
            sum_g += p[1] as u64;
            sum_b += p[2] as u64;
            border_n += 1;
        }
    }
    for y in 1..h.saturating_sub(1) {
        for &x in &[0, w - 1] {
            let p = rgb.get_pixel(x, y);
            sum_r += p[0] as u64;
            sum_g += p[1] as u64;
            sum_b += p[2] as u64;
            border_n += 1;
        }
    }

    let bg_r = (sum_r / border_n.max(1)) as f32;
    let bg_g = (sum_g / border_n.max(1)) as f32;
    let bg_b = (sum_b / border_n.max(1)) as f32;

    let color_dist = |p: &image::Rgb<u8>| -> f32 {
        let dr = p[0] as f32 - bg_r;
        let dg = p[1] as f32 - bg_g;
        let db = p[2] as f32 - bg_b;
        (dr * dr + dg * dg + db * db).sqrt()
    };

    // BFS flood-fill from perimeter pixels close to estimated background color
    let total = (w * h) as usize;
    let mut visited = vec![false; total];
    let mut is_bg = vec![false; total];
    let mut queue = std::collections::VecDeque::new();
    let threshold = 58.0f32;

    let try_seed = |x: u32,
                    y: u32,
                    visited: &mut [bool],
                    is_bg: &mut [bool],
                    queue: &mut std::collections::VecDeque<(u32, u32)>| {
        let idx = (y * w + x) as usize;
        if !visited[idx] && color_dist(rgb.get_pixel(x, y)) <= threshold {
            visited[idx] = true;
            is_bg[idx] = true;
            queue.push_back((x, y));
        }
    };

    for x in 0..w {
        try_seed(x, 0, &mut visited, &mut is_bg, &mut queue);
        try_seed(x, h - 1, &mut visited, &mut is_bg, &mut queue);
    }
    for y in 0..h {
        try_seed(0, y, &mut visited, &mut is_bg, &mut queue);
        try_seed(w - 1, y, &mut visited, &mut is_bg, &mut queue);
    }

    while let Some((cx, cy)) = queue.pop_front() {
        let cp = rgb.get_pixel(cx, cy);
        for (dx, dy) in [(-1i32, 0), (1, 0), (0, -1), (0, 1)] {
            let nx = cx as i32 + dx;
            let ny = cy as i32 + dy;
            if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                continue;
            }
            let ux = nx as u32;
            let uy = ny as u32;
            let idx = (uy * w + ux) as usize;
            if visited[idx] {
                continue;
            }
            let np = rgb.get_pixel(ux, uy);
            let local_diff = {
                let dr = np[0] as f32 - cp[0] as f32;
                let dg = np[1] as f32 - cp[1] as f32;
                let db = np[2] as f32 - cp[2] as f32;
                (dr * dr + dg * dg + db * db).sqrt()
            };
            if color_dist(np) <= threshold * 1.15 || local_diff <= 22.0 {
                visited[idx] = true;
                is_bg[idx] = true;
                queue.push_back((ux, uy));
            }
        }
    }

    // Convert to soft grayscale mask (255 = foreground, 0 = background)
    let mut mask = vec![255u8; total];
    for (i, &bg) in is_bg.iter().enumerate() {
        if bg {
            mask[i] = 0;
        }
    }
    mask
}

#[cfg(not(target_os = "macos"))]
mod onnx_u2netp {
    use std::io::Cursor;
    use std::sync::OnceLock;

    use image::DynamicImage;
    use tract_onnx::prelude::*;

    type CompiledModel = SimplePlan<TypedFact, Box<dyn TypedOp>, Graph<TypedFact, Box<dyn TypedOp>>>;

    static MODEL: OnceLock<Result<CompiledModel, String>> = OnceLock::new();

    #[cfg(feature = "embed-u2netp")]
    const EMBEDDED_U2NETP: &[u8] = include_bytes!("../assets/models/u2netp.onnx");

    fn load_model() -> Result<&'static CompiledModel, String> {
        MODEL
            .get_or_init(|| {
                let model_bytes: Vec<u8> = {
                    #[cfg(feature = "embed-u2netp")]
                    {
                        EMBEDDED_U2NETP.to_vec()
                    }
                    #[cfg(not(feature = "embed-u2netp"))]
                    {
                        let mut candidates = Vec::new();
                        if let Ok(paths) = crate::storage::AppPaths::resolve() {
                            candidates.push(paths.data_dir.join("models").join("u2netp.onnx"));
                        }
                        candidates.push(std::path::PathBuf::from("assets/models/u2netp.onnx"));
                        let mut found = None;
                        for p in candidates {
                            if let Ok(bytes) = std::fs::read(&p) {
                                found = Some(bytes);
                                break;
                            }
                        }
                        found.ok_or_else(|| "u2netp.onnx model not found locally".to_string())?
                    }
                };

                let mut reader = Cursor::new(model_bytes);
                tract_onnx::onnx()
                    .model_for_read(&mut reader)
                    .map_err(|e| format!("Failed to parse u2netp.onnx: {e}"))?
                    .with_input_fact(0, f32::fact([1, 3, 320, 320]).into())
                    .map_err(|e| format!("Failed to set u2netp input shape: {e}"))?
                    .into_optimized()
                    .map_err(|e| format!("Failed to optimize u2netp graph: {e}"))?
                    .into_runnable()
                    .map_err(|e| format!("Failed to build runnable u2netp plan: {e}"))
            })
            .as_ref()
            .map_err(|e| e.clone())
    }

    pub fn compute_subject_mask_onnx(img: &DynamicImage) -> Result<Vec<u8>, String> {
        let plan = load_model()?;
        let orig_w = img.width();
        let orig_h = img.height();
        if orig_w == 0 || orig_h == 0 {
            return Err("Empty image".to_string());
        }

        // Resize to 320x320 RGB and normalize with ImageNet mean/std in NCHW layout
        let resized = img
            .resize_exact(320, 320, image::imageops::FilterType::Triangle)
            .to_rgb8();

        let mean = [0.485f32, 0.456, 0.406];
        let std = [0.229f32, 0.224, 0.225];
        let mut input = vec![0.0f32; 3 * 320 * 320];
        let plane = 320 * 320;
        for y in 0..320usize {
            for x in 0..320usize {
                let p = resized.get_pixel(x as u32, y as u32);
                let idx = y * 320 + x;
                input[idx] = (p[0] as f32 / 255.0 - mean[0]) / std[0];
                input[plane + idx] = (p[1] as f32 / 255.0 - mean[1]) / std[1];
                input[2 * plane + idx] = (p[2] as f32 / 255.0 - mean[2]) / std[2];
            }
        }

        let tensor = Tensor::from_shape(&[1, 3, 320, 320], &input)
            .map_err(|e| format!("Failed to build input tensor: {e}"))?;
        let outputs = plan
            .run(tvec!(tensor.into()))
            .map_err(|e| format!("U2-NetP inference failed: {e}"))?;

        let raw = outputs[0]
            .to_array_view::<f32>()
            .map_err(|e| format!("Failed to read U2-NetP output tensor: {e}"))?;
        let slice = raw
            .as_slice()
            .ok_or_else(|| "Non-contiguous U2-NetP output".to_string())?;
        if slice.len() < plane {
            return Err("Unexpected U2-NetP output size".to_string());
        }

        let mut min_v = f32::INFINITY;
        let mut max_v = f32::NEG_INFINITY;
        for &v in &slice[..plane] {
            if v < min_v {
                min_v = v;
            }
            if v > max_v {
                max_v = v;
            }
        }
        let span = (max_v - min_v).max(1e-5);
        let mut mask_320 = vec![0u8; plane];
        for (dst, &v) in mask_320.iter_mut().zip(&slice[..plane]) {
            *dst = (((v - min_v) / span).clamp(0.0, 1.0) * 255.0).round() as u8;
        }

        // Upscale 320x320 grayscale mask back to original image dimensions
        let gray = image::GrayImage::from_raw(320, 320, mask_320)
            .ok_or_else(|| "Failed to create grayscale mask image".to_string())?;
        let upscaled = image::imageops::resize(
            &gray,
            orig_w,
            orig_h,
            image::imageops::FilterType::Triangle,
        );
        Ok(upscaled.into_raw())
    }
}

#[cfg(target_os = "macos")]
mod macos_vision {
    use std::ptr::NonNull;

    use image::DynamicImage;
    use objc2::rc::Retained;
    use objc2::runtime::ProtocolObject;
    use objc2::AnyThread;
    use objc2_core_foundation::CFData;
    use objc2_core_graphics::{
        CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage,
        CGImageAlphaInfo,
    };
    use objc2_core_video::{
        kCVPixelFormatType_OneComponent32Float, kCVPixelFormatType_OneComponent8,
        CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight,
        CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress,
        CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
    };
    use objc2_foundation::{NSArray, NSData, NSDictionary};
    use objc2_vision::{
        VNGenerateForegroundInstanceMaskRequest, VNImageRequestHandler, VNRequest,
    };

    pub fn compute_subject_mask_vision(img: &DynamicImage) -> Result<Vec<u8>, String> {
        let rgba = img.to_rgba8();
        let (width, height) = rgba.dimensions();
        if width == 0 || height == 0 {
            return Err("Empty image".to_string());
        }

        let ns_data = NSData::with_bytes(rgba.as_raw());
        let cf_data: &CFData = unsafe { &*(Retained::as_ptr(&ns_data) as *const CFData) };
        let provider = CGDataProvider::with_cf_data(Some(cf_data))
            .ok_or_else(|| "Failed to create CGDataProvider".to_string())?;
        let color_space = CGColorSpace::new_device_rgb()
            .ok_or_else(|| "Failed to create CGColorSpace".to_string())?;
        let bitmap_info = CGBitmapInfo(CGImageAlphaInfo::Last.0);
        let cg_img = unsafe {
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
        .ok_or_else(|| "Failed to create CGImage for Vision".to_string())?;

        let options = NSDictionary::new();
        let handler = unsafe {
            VNImageRequestHandler::initWithCGImage_options(
                VNImageRequestHandler::alloc(),
                &cg_img,
                &options,
            )
        };

        let request = unsafe { VNGenerateForegroundInstanceMaskRequest::new() };
        let req_base: Retained<VNRequest> =
            Retained::into_super(Retained::into_super(request.clone()));
        let requests = NSArray::from_retained_slice(&[req_base]);

        handler
            .performRequests_error(&requests)
            .map_err(|e| format!("Vision subject detection failed: {e}"))?;

        let results = unsafe { request.results() }
            .ok_or_else(|| "No subject detected in image".to_string())?;
        if results.is_empty() {
            return Err("No foreground subject detected in image".to_string());
        }

        let observation = results.objectAtIndex(0);
        let all_instances = unsafe { observation.allInstances() };
        if all_instances.count() == 0 {
            return Err("No foreground subject instances found".to_string());
        }

        let mask_buf = unsafe {
            observation.generateScaledMaskForImageForInstances_fromRequestHandler_error(
                &all_instances,
                &handler,
            )
        }
        .map_err(|e| format!("Failed to generate subject mask: {e}"))?;

        let lock_res =
            unsafe { CVPixelBufferLockBaseAddress(&mask_buf, CVPixelBufferLockFlags::ReadOnly) };
        if lock_res != 0 {
            return Err(format!("Failed to lock Vision mask buffer (code {lock_res})"));
        }

        let buf_w = CVPixelBufferGetWidth(&mask_buf);
        let buf_h = CVPixelBufferGetHeight(&mask_buf);
        let bytes_per_row = CVPixelBufferGetBytesPerRow(&mask_buf);
        let pixel_format = CVPixelBufferGetPixelFormatType(&mask_buf);
        let base_ptr = CVPixelBufferGetBaseAddress(&mask_buf);

        let mut out_mask = vec![0u8; (width * height) as usize];

        if let Some(nn_ptr) = NonNull::new(base_ptr) {
            let ptr = nn_ptr.as_ptr() as *const u8;
            for y in 0..height as usize {
                let sy = ((y * buf_h) / height as usize).min(buf_h.saturating_sub(1));
                for x in 0..width as usize {
                    let sx = ((x * buf_w) / width as usize).min(buf_w.saturating_sub(1));
                    let val_u8 = if pixel_format == kCVPixelFormatType_OneComponent32Float {
                        let f_ptr = unsafe {
                            ptr.add(sy * bytes_per_row + sx * std::mem::size_of::<f32>())
                                as *const f32
                        };
                        let f = unsafe { *f_ptr };
                        (f.clamp(0.0, 1.0) * 255.0).round() as u8
                    } else if pixel_format == kCVPixelFormatType_OneComponent8 {
                        unsafe { *ptr.add(sy * bytes_per_row + sx) }
                    } else {
                        let f_ptr = unsafe {
                            ptr.add(sy * bytes_per_row + sx * std::mem::size_of::<f32>())
                                as *const f32
                        };
                        let f = unsafe { *f_ptr };
                        (f.clamp(0.0, 1.0) * 255.0).round() as u8
                    };
                    out_mask[y * width as usize + x] = val_u8;
                }
            }
        }

        unsafe {
            let _ = CVPixelBufferUnlockBaseAddress(&mask_buf, CVPixelBufferLockFlags::ReadOnly);
        }

        let _ = std::marker::PhantomData::<ProtocolObject<dyn objc2_foundation::NSObjectProtocol>>;

        Ok(out_mask)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ascii_engine::generate_ginkgo_sample;
    use image::{ImageBuffer, Rgb};

    #[test]
    fn vision_subject_mask_runs_on_macos() {
        let img = generate_ginkgo_sample();
        let mask = compute_subject_mask(&img).expect("Subject detection should succeed");
        assert_eq!(mask.len(), (img.width() * img.height()) as usize);
        let fg_pixels = mask.iter().filter(|&&v| v > 128).count();
        let bg_pixels = mask.iter().filter(|&&v| v < 64).count();
        assert!(fg_pixels > 10_000, "Expected foreground subject pixels, got {fg_pixels}");
        assert!(bg_pixels > 10_000, "Expected background pixels masked out, got {bg_pixels}");
    }

    #[test]
    fn fallback_border_mask_isolates_center_subject() {
        // White background with a solid purple square in the center
        let mut img = ImageBuffer::<Rgb<u8>, Vec<u8>>::from_pixel(120, 120, Rgb([240, 240, 240]));
        for y in 35..85 {
            for x in 35..85 {
                img.put_pixel(x, y, Rgb([90, 20, 150]));
            }
        }
        let mask = fallback_border_mask(&DynamicImage::ImageRgb8(img));
        assert_eq!(mask[0], 0, "Corner background should be masked out");
        assert_eq!(mask[60 * 120 + 60], 255, "Center subject should remain foreground");
    }
}
