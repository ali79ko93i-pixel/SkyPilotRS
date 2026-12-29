use crate::actions::MonitorRect;
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use fast_image_resize as fir;
use jpeg_encoder::{ColorType, Encoder};

#[derive(Debug, Clone)]
pub struct CapturedFrame {
    pub monitor: MonitorRect,
    pub sent_width: u32,
    pub sent_height: u32,
    pub hash: u64,
    pub jpeg_b64: String,
    pub raw_jpeg_bytes: usize,
}

/// Lightweight stride-sampled FNV-1a hash for fast frame-diff detection.
pub fn fast_frame_hash(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    let step = (bytes.len() / 2048).max(16);
    let mut i = 0;
    while i < bytes.len() {
        h ^= bytes[i] as u64;
        h = h.wrapping_mul(0x100000001b3);
        i += step;
    }
    h
}

/// Resize BGRA screenshot down to fit `max_edge` and encode to base64 JPEG (pure-Rust SIMD).
pub fn encode_bgra_to_jpeg_b64(
    bgra: &[u8],
    src_w: u32,
    src_h: u32,
    max_edge: u32,
    quality: u8,
) -> Result<(u32, u32, String, usize, u64), String> {
    let hash = fast_frame_hash(bgra);

    // Convert BGRA -> RGB tightly packed
    let mut rgb = Vec::with_capacity((src_w * src_h * 3) as usize);
    for px in bgra.chunks_exact(4) {
        rgb.push(px[2]); // R
        rgb.push(px[1]); // G
        rgb.push(px[0]); // B
    }

    let max_e = max_edge.max(320);
    let scale = if src_w.max(src_h) > max_e {
        max_e as f32 / src_w.max(src_h) as f32
    } else {
        1.0
    };
    let dst_w = ((src_w as f32 * scale).round() as u32).max(1);
    let dst_h = ((src_h as f32 * scale).round() as u32).max(1);

    let out_rgb = if dst_w == src_w && dst_h == src_h {
        rgb
    } else {
        let src_img = fir::images::Image::from_vec_u8(src_w, src_h, rgb, fir::PixelType::U8x3)
            .map_err(|e| format!("fir src image: {e}"))?;
        let mut dst_img = fir::images::Image::new(dst_w, dst_h, fir::PixelType::U8x3);
        let mut resizer = fir::Resizer::new();
        resizer
            .resize(&src_img, &mut dst_img, None)
            .map_err(|e| format!("fir resize: {e}"))?;
        dst_img.into_vec()
    };

    let mut jpeg = Vec::with_capacity((dst_w * dst_h / 4) as usize);
    let enc = Encoder::new(&mut jpeg, quality.clamp(35, 95));
    enc.encode(&out_rgb, dst_w as u16, dst_h as u16, ColorType::Rgb)
        .map_err(|e| format!("jpeg encode: {e}"))?;

    let raw_len = jpeg.len();
    let b64 = B64.encode(&jpeg);
    Ok((dst_w, dst_h, b64, raw_len, hash))
}

#[cfg(windows)]
pub fn capture_primary_monitor(max_edge: u32, quality: u8) -> Result<CapturedFrame, String> {
    use windows::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
        GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
        HGDIOBJ, SRCCOPY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

    unsafe {
        let width = GetSystemMetrics(SM_CXSCREEN);
        let height = GetSystemMetrics(SM_CYSCREEN);
        if width <= 0 || height <= 0 {
            return Err("Invalid screen dimensions".to_string());
        }

        let hdc_screen = GetDC(None);
        let hdc_mem = CreateCompatibleDC(Some(hdc_screen));
        let hbm = CreateCompatibleBitmap(hdc_screen, width, height);
        let old = SelectObject(hdc_mem, HGDIOBJ(hbm.0));

        let blt = BitBlt(hdc_mem, 0, 0, width, height, Some(hdc_screen), 0, 0, SRCCOPY);

        let mut bgra = vec![0u8; (width as usize) * (height as usize) * 4];
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let copied = if blt.is_ok() {
            GetDIBits(
                hdc_mem,
                hbm,
                0,
                height as u32,
                Some(bgra.as_mut_ptr() as *mut _),
                &mut bi,
                DIB_RGB_COLORS,
            )
        } else {
            0
        };

        SelectObject(hdc_mem, old);
        let _ = DeleteObject(HGDIOBJ(hbm.0));
        let _ = DeleteDC(hdc_mem);
        ReleaseDC(None, hdc_screen);

        if copied == 0 {
            return Err("BitBlt/GetDIBits failed to capture screen".to_string());
        }

        let (sent_width, sent_height, jpeg_b64, raw_jpeg_bytes, hash) =
            encode_bgra_to_jpeg_b64(&bgra, width as u32, height as u32, max_edge, quality)?;

        Ok(CapturedFrame {
            monitor: MonitorRect {
                origin_x: 0,
                origin_y: 0,
                width,
                height,
            },
            sent_width,
            sent_height,
            hash,
            jpeg_b64,
            raw_jpeg_bytes,
        })
    }
}

#[cfg(not(windows))]
pub fn capture_primary_monitor(_max_edge: u32, _quality: u8) -> Result<CapturedFrame, String> {
    Err("Screen capture is only supported on Windows builds".to_string())
}
