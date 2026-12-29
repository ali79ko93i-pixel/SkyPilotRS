use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct OverlayAnnotation {
    pub shape: String, // "circle", "box", "arrow", "label"
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub label: String,
    pub color_rgb: (u8, u8, u8),
    pub expires_at: Instant,
}

impl OverlayAnnotation {
    pub fn from_action(
        shape: &str,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        label: &str,
        hex_color: &str,
        ttl_ms: u32,
    ) -> Self {
        let color_rgb = parse_hex_rgb(hex_color).unwrap_or((34, 211, 238));
        Self {
            shape: shape.to_string(),
            x,
            y,
            w: w.max(24),
            h: h.max(24),
            label: label.to_string(),
            color_rgb,
            expires_at: Instant::now() + Duration::from_millis(ttl_ms.clamp(250, 15_000) as u64),
        }
    }
}

fn parse_hex_rgb(s: &str) -> Option<(u8, u8, u8)> {
    let h = s.trim().strip_prefix('#')?;
    if h.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&h[0..2], 16).ok()?;
    let g = u8::from_str_radix(&h[2..4], 16).ok()?;
    let b = u8::from_str_radix(&h[4..6], 16).ok()?;
    Some((r, g, b))
}

#[derive(Clone)]
pub struct OverlayHandle {
    tx: Option<Sender<OverlayAnnotation>>,
}

impl OverlayHandle {
    pub fn show(&self, ann: OverlayAnnotation) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(ann);
        }
    }
}

/// Spawns a transparent, click-through, topmost overlay excluded from screen capture.
#[cfg(windows)]
pub fn spawn_overlay() -> OverlayHandle {
    let (tx, rx) = mpsc::channel::<OverlayAnnotation>();
    std::thread::spawn(move || {
        use windows::core::w;
        use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
        use windows::Win32::Graphics::Gdi::{
            CreateCompatibleDC, CreateDIBSection, CreatePen, DeleteDC, DeleteObject, Ellipse,
            Rectangle, SelectObject, SetBkMode, SetTextColor, TextOutW, BITMAPINFO,
            BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HGDIOBJ, NULL_BRUSH,
            GetStockObject, PS_SOLID, TRANSPARENT, AC_SRC_ALPHA, AC_SRC_OVER,
        };
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DispatchMessageW, GetSystemMetrics, PeekMessageW,
            RegisterClassW, SetWindowDisplayAffinity, ShowWindow, TranslateMessage,
            UpdateLayeredWindow, MSG, PM_REMOVE, SM_CXSCREEN, SM_CYSCREEN, SW_SHOWNOACTIVATE,
            ULW_ALPHA, WDA_EXCLUDEFROMCAPTURE, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
        };

        unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }

        unsafe {
            let hmod = GetModuleHandleW(None).unwrap_or_default();
            let class_name = w!("SkyPilotRSOverlay");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wnd_proc),
                hInstance: HINSTANCE(hmod.0),
                lpszClassName: class_name,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let sw = GetSystemMetrics(SM_CXSCREEN).max(1);
            let sh = GetSystemMetrics(SM_CYSCREEN).max(1);

            let hwnd = match CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class_name,
                w!("SkyPilotRS Overlay"),
                WS_POPUP,
                0,
                0,
                sw,
                sh,
                None,
                None,
                Some(HINSTANCE(hmod.0)),
                None,
            ) {
                Ok(h) => h,
                Err(_) => return,
            };

            // Hide overlay from AI vision captures to prevent feedback loops
            let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);

            let mem_dc = CreateCompatibleDC(None);
            let bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: sw,
                    biHeight: -sh,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let hbm = match CreateDIBSection(Some(mem_dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(b) => b,
                Err(_) => {
                    let _ = DeleteDC(mem_dc);
                    return;
                }
            };
            let old_bm = SelectObject(mem_dc, HGDIOBJ(hbm.0));
            let pixel_bytes = (sw as usize) * (sh as usize) * 4;

            let mut active: Vec<OverlayAnnotation> = Vec::new();
            let mut dirty = true;
            let mut msg = MSG::default();

            loop {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }

                while let Ok(ann) = rx.try_recv() {
                    active.push(ann);
                    dirty = true;
                }

                let before = active.len();
                let now = Instant::now();
                active.retain(|a| a.expires_at > now);
                if active.len() != before {
                    dirty = true;
                }

                if dirty && !bits.is_null() {
                    dirty = false;
                    // Clear to fully transparent premultiplied BGRA
                    std::ptr::write_bytes(bits as *mut u8, 0, pixel_bytes);

                    let null_brush = GetStockObject(NULL_BRUSH);
                    let old_brush = SelectObject(mem_dc, null_brush);
                    SetBkMode(mem_dc, TRANSPARENT);

                    for a in &active {
                        let px = (a.x.clamp(0, 1000) * sw) / 1000;
                        let py = (a.y.clamp(0, 1000) * sh) / 1000;
                        let pw = ((a.w.clamp(16, 1000) * sw) / 1000).max(20);
                        let ph = ((a.h.clamp(16, 1000) * sh) / 1000).max(20);
                        let col = COLORREF(
                            (a.color_rgb.0 as u32)
                                | ((a.color_rgb.1 as u32) << 8)
                                | ((a.color_rgb.2 as u32) << 16),
                        );
                        let pen = CreatePen(PS_SOLID, 4, col);
                        let old_pen = SelectObject(mem_dc, HGDIOBJ(pen.0));

                        if a.shape == "circle" {
                            let _ = Ellipse(mem_dc, px - pw / 2, py - ph / 2, px + pw / 2, py + ph / 2);
                        } else {
                            let _ = Rectangle(mem_dc, px - pw / 2, py - ph / 2, px + pw / 2, py + ph / 2);
                        }

                        if !a.label.is_empty() {
                            let wide: Vec<u16> = a.label.encode_utf16().collect();
                            let _ = SetTextColor(mem_dc, col);
                            let _ = TextOutW(mem_dc, (px - pw / 2).max(4), (py - ph / 2 - 26).max(4), &wide);
                        }

                        SelectObject(mem_dc, old_pen);
                        let _ = DeleteObject(HGDIOBJ(pen.0));
                    }

                    SelectObject(mem_dc, old_brush);

                    // Force full alpha on non-zero RGB pixels written by GDI
                    let slice = std::slice::from_raw_parts_mut(bits as *mut u8, pixel_bytes);
                    for px in slice.chunks_exact_mut(4) {
                        if px[0] != 0 || px[1] != 0 || px[2] != 0 {
                            px[3] = 255;
                        }
                    }

                    let pt_dst = POINT { x: 0, y: 0 };
                    let pt_src = POINT { x: 0, y: 0 };
                    let sz = SIZE { cx: sw, cy: sh };
                    let blend = BLENDFUNCTION {
                        BlendOp: AC_SRC_OVER as u8,
                        BlendFlags: 0,
                        SourceConstantAlpha: 255,
                        AlphaFormat: AC_SRC_ALPHA as u8,
                    };
                    let _ = UpdateLayeredWindow(
                        hwnd,
                        None,
                        Some(&pt_dst),
                        Some(&sz),
                        Some(mem_dc),
                        Some(&pt_src),
                        COLORREF(0),
                        Some(&blend),
                        ULW_ALPHA,
                    );
                }

                std::thread::sleep(Duration::from_millis(33));
            }

            // Unreachable cleanup kept for clarity
            #[allow(unreachable_code)]
            {
                SelectObject(mem_dc, old_bm);
                let _ = DeleteObject(HGDIOBJ(hbm.0));
                let _ = DeleteDC(mem_dc);
            }
        }
    });
    OverlayHandle { tx: Some(tx) }
}

#[cfg(not(windows))]
pub fn spawn_overlay() -> OverlayHandle {
    OverlayHandle { tx: None }
}
