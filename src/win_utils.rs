use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject,
    EnumDisplayDevicesW, EnumDisplayMonitors, GetDC, GetMonitorInfoW, MonitorFromPoint,
    ReleaseDC, SelectObject, SetBkMode, SetTextColor, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, CLEARTYPE_NATURAL_QUALITY, CLIP_DEFAULT_PRECIS,
    DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DISPLAY_DEVICEW, FF_DONTCARE, FW_BOLD,
    FW_NORMAL, FW_SEMIBOLD, HBITMAP, HDC, HFONT, HMONITOR, MONITORINFO, MONITORINFOEXW,
    MONITOR_DEFAULTTOPRIMARY, OUT_DEFAULT_PRECIS, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, LoadCursorW, RegisterClassExW, UpdateLayeredWindow, CS_HREDRAW, CS_VREDRAW,
    HICON, IDC_ARROW, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    ULW_ALPHA, WNDCLASSEXW, WNDPROC,
};

pub fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

pub fn rgb_colorref(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF((r as u32) | ((g as u32) << 8) | ((b as u32) << 16))
}

pub fn register_window_class(
    class_name: &str,
    wnd_proc: WNDPROC,
    cursor_id: PCWSTR,
) -> Result<(), String> {
    unsafe {
        let wide = to_wide(class_name);
        let hcursor = LoadCursorW(None, cursor_id).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: wnd_proc,
            hCursor: hcursor,
            lpszClassName: PCWSTR(wide.as_ptr()),
            hIcon: HICON::default(),
            ..Default::default()
        };
        let atom = RegisterClassExW(&wc);
        if atom == 0 {
            // Class may already be registered; ignore if so
        }
        Ok(())
    }
}

pub fn create_ui_font(height: i32, bold: bool, semibold: bool) -> HFONT {
    unsafe {
        let face = to_wide("Segoe UI");
        let weight = if bold {
            FW_BOLD.0
        } else if semibold {
            FW_SEMIBOLD.0
        } else {
            FW_NORMAL.0
        };
        CreateFontW(
            height,
            0,
            0,
            0,
            weight as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            CLIP_DEFAULT_PRECIS.0 as u32,
            CLEARTYPE_NATURAL_QUALITY,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            PCWSTR(face.as_ptr()),
        )
    }
}

pub fn copy_text_to_clipboard(text: &str) {
    unsafe {
        let wide = to_wide(text);
        let byte_len = wide.len() * 2;
        if OpenClipboard(HWND::default()).is_ok() {
            let _ = EmptyClipboard();
            if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, byte_len) {
                let ptr = GlobalLock(hmem) as *mut u16;
                if !ptr.is_null() {
                    std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
                    let _ = GlobalUnlock(hmem);
                    // CF_UNICODETEXT = 13
                    let _ = SetClipboardData(13, windows::Win32::Foundation::HANDLE(hmem.0));
                }
            }
            let _ = CloseClipboard();
        }
    }
}

pub fn virtual_screen_rect() -> RECT {
    unsafe {
        let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        RECT {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        }
    }
}

#[derive(Debug, Clone)]
pub struct MonitorRects {
    pub key: String,
    pub friendly_name: String,
    pub is_primary: bool,
    pub bounds: RECT,
    pub work: RECT,
}

pub fn monitor_info_from_hmonitor(hmon: HMONITOR) -> Option<MonitorRects> {
    unsafe {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmon, &mut info as *mut _ as *mut MONITORINFO).as_bool() {
            let end = info
                .szDevice
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(info.szDevice.len());
            let key = String::from_utf16_lossy(&info.szDevice[..end]);

            let mut dd = DISPLAY_DEVICEW {
                cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
                ..Default::default()
            };
            let mut friendly_name = key.clone();
            if EnumDisplayDevicesW(PCWSTR(info.szDevice.as_ptr()), 0, &mut dd, 0).as_bool() {
                let dend = dd
                    .DeviceString
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(dd.DeviceString.len());
                let name = String::from_utf16_lossy(&dd.DeviceString[..dend]).trim().to_string();
                if !name.is_empty() {
                    friendly_name = name;
                }
            }

            return Some(MonitorRects {
                key,
                friendly_name,
                is_primary: (info.monitorInfo.dwFlags & 1) != 0,
                bounds: info.monitorInfo.rcMonitor,
                work: info.monitorInfo.rcWork,
            });
        }
    }
    None
}

pub fn get_all_monitors() -> Vec<MonitorRects> {
    let mut monitors: Vec<MonitorRects> = Vec::new();
    unsafe extern "system" fn enum_proc(
        hmon: HMONITOR,
        _hdc: HDC,
        _lprc: *mut RECT,
        lparam: windows::Win32::Foundation::LPARAM,
    ) -> windows::Win32::Foundation::BOOL {
        let list = &mut *(lparam.0 as *mut Vec<MonitorRects>);
        if let Some(m) = monitor_info_from_hmonitor(hmon) {
            list.push(m);
        }
        true.into()
    }
    unsafe {
        let _ = EnumDisplayMonitors(
            HDC::default(),
            None,
            Some(enum_proc),
            windows::Win32::Foundation::LPARAM(&mut monitors as *mut _ as isize),
        );
    }
    // Primary monitor first
    monitors.sort_by_key(|m| !m.is_primary);
    monitors
}

/// Returns the work area (`rcWork`) of the Windows primary monitor.
pub fn primary_monitor_work_rect() -> RECT {
    unsafe {
        let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut info).as_bool() {
            return info.rcWork;
        }
    }
    virtual_screen_rect()
}

/// Captures a screen rectangle into a top-down BGRA32 pixel buffer.
pub fn capture_screen_bgra(x: i32, y: i32, width: i32, height: i32) -> Vec<u8> {
    if width <= 0 || height <= 0 {
        return Vec::new();
    }
    let mut pixels = vec![0u8; (width * height * 4) as usize];
    unsafe {
        let hdc_screen = GetDC(HWND::default());
        let hdc_mem = CreateCompatibleDC(hdc_screen);
        let bmi = BITMAPINFO {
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
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        if let Ok(hbmp) = CreateDIBSection(hdc_screen, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            let old = SelectObject(hdc_mem, hbmp);
            let _ = BitBlt(hdc_mem, 0, 0, width, height, hdc_screen, x, y, SRCCOPY);
            if !bits.is_null() {
                std::ptr::copy_nonoverlapping(
                    bits as *const u8,
                    pixels.as_mut_ptr(),
                    pixels.len(),
                );
            }
            SelectObject(hdc_mem, old);
            let _ = DeleteObject(hbmp);
        }
        let _ = DeleteDC(hdc_mem);
        ReleaseDC(HWND::default(), hdc_screen);
    }
    pixels
}

/// Top-down 32-bit BGRA surface for per-pixel alpha layered windows.
pub struct AlphaSurface {
    pub width: i32,
    pub height: i32,
    pub hdc: HDC,
    hbmp: HBITMAP,
    old_obj: windows::Win32::Graphics::Gdi::HGDIOBJ,
    pub pixels: *mut u32, // premultiplied BGRA (0xAARRGGBB)
}

impl AlphaSurface {
    pub fn new(width: i32, height: i32) -> Option<Self> {
        if width <= 0 || height <= 0 {
            return None;
        }
        unsafe {
            let hdc_screen = GetDC(HWND::default());
            let hdc = CreateCompatibleDC(hdc_screen);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let hbmp = CreateDIBSection(hdc_screen, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            let old_obj = SelectObject(hdc, hbmp);
            ReleaseDC(HWND::default(), hdc_screen);
            Some(Self {
                width,
                height,
                hdc,
                hbmp,
                old_obj,
                pixels: bits as *mut u32,
            })
        }
    }

    #[inline]
    pub fn slice_mut(&mut self) -> &mut [u32] {
        unsafe { std::slice::from_raw_parts_mut(self.pixels, (self.width * self.height) as usize) }
    }

    pub fn clear(&mut self, argb_premul: u32) {
        self.slice_mut().fill(argb_premul);
    }

    #[inline]
    pub fn premul(a: u8, r: u8, g: u8, b: u8) -> u32 {
        let af = a as u32;
        let pr = ((r as u32 * af) + 127) / 255;
        let pg = ((g as u32 * af) + 127) / 255;
        let pb = ((b as u32 * af) + 127) / 255;
        (af << 24) | (pr << 16) | (pg << 8) | pb
    }

    pub fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, a: u8, r: u8, g: u8, b: u8) {
        let col = Self::premul(a, r, g, b);
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(self.width);
        let y1 = (y + h).min(self.height);
        let stride = self.width;
        let buf = self.slice_mut();
        for py in y0..y1 {
            let row = (py * stride) as usize;
            for px in x0..x1 {
                buf[row + px as usize] = col;
            }
        }
    }

    pub fn blend_rect(&mut self, x: i32, y: i32, w: i32, h: i32, a: u8, r: u8, g: u8, b: u8) {
        if a == 255 {
            self.fill_rect(x, y, w, h, a, r, g, b);
            return;
        }
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(self.width);
        let y1 = (y + h).min(self.height);
        let stride = self.width;
        let sa = a as u32;
        let inv = 255 - sa;
        let sr = ((r as u32 * sa) + 127) / 255;
        let sg = ((g as u32 * sa) + 127) / 255;
        let sb = ((b as u32 * sa) + 127) / 255;
        let buf = self.slice_mut();
        for py in y0..y1 {
            let row = (py * stride) as usize;
            for px in x0..x1 {
                let dst = buf[row + px as usize];
                let da = (dst >> 24) & 0xFF;
                let dr = (dst >> 16) & 0xFF;
                let dg = (dst >> 8) & 0xFF;
                let db = dst & 0xFF;
                let oa = sa + (da * inv + 127) / 255;
                let or = sr + (dr * inv + 127) / 255;
                let og = sg + (dg * inv + 127) / 255;
                let ob = sb + (db * inv + 127) / 255;
                buf[row + px as usize] = (oa.min(255) << 24)
                    | (or.min(255) << 16)
                    | (og.min(255) << 8)
                    | ob.min(255);
            }
        }
    }

    pub fn draw_rect_outline(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        thickness: i32,
        a: u8,
        r: u8,
        g: u8,
        b: u8,
    ) {
        self.fill_rect(x, y, w, thickness, a, r, g, b);
        self.fill_rect(x, y + h - thickness, w, thickness, a, r, g, b);
        self.fill_rect(x, y, thickness, h, a, r, g, b);
        self.fill_rect(x + w - thickness, y, thickness, h, a, r, g, b);
    }

    #[inline]
    fn rounded_rect_sdf(px: i32, py: i32, x: i32, y: i32, w: i32, h: i32, rad: f32) -> f32 {
        let cx = x as f32 + w as f32 * 0.5;
        let cy = y as f32 + h as f32 * 0.5;
        let hx = (w as f32 * 0.5 - rad).max(0.0);
        let hy = (h as f32 * 0.5 - rad).max(0.0);
        let dx = (px as f32 + 0.5 - cx).abs() - hx;
        let dy = (py as f32 + 0.5 - cy).abs() - hy;
        (dx.max(0.0) * dx.max(0.0) + dy.max(0.0) * dy.max(0.0)).sqrt()
            + dx.min(0.0).max(dy.min(0.0))
            - rad
    }

    pub fn fill_rounded_rect(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        a: u8,
        r: u8,
        g: u8,
        b: u8,
    ) {
        if w <= 0 || h <= 0 || a == 0 {
            return;
        }
        let rad_i = radius.min(w / 2).min(h / 2).max(0);
        let rad = rad_i as f32;
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(self.width);
        let y1 = (y + h).min(self.height);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let stride = self.width;
        let buf = self.slice_mut();

        let sa_full = a as u32;
        let inv_full = 255 - sa_full;
        let sr_full = ((r as u32 * sa_full) + 127) / 255;
        let sg_full = ((g as u32 * sa_full) + 127) / 255;
        let sb_full = ((b as u32 * sa_full) + 127) / 255;
        let solid_px = (255u32 << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32);

        let fill_span_solid = |buf: &mut [u32], row: usize, sx0: i32, sx1: i32| {
            if sx0 >= sx1 {
                return;
            }
            let slice = &mut buf[row + sx0 as usize..row + sx1 as usize];
            if sa_full >= 255 {
                slice.fill(solid_px);
            } else {
                for dst_ref in slice.iter_mut() {
                    let dst = *dst_ref;
                    if dst == 0 {
                        *dst_ref = (sa_full << 24) | (sr_full << 16) | (sg_full << 8) | sb_full;
                    } else {
                        let da = (dst >> 24) & 0xFF;
                        let dr = (dst >> 16) & 0xFF;
                        let dg = (dst >> 8) & 0xFF;
                        let db = dst & 0xFF;
                        let oa = sa_full + (da * inv_full + 127) / 255;
                        let or = sr_full + (dr * inv_full + 127) / 255;
                        let og = sg_full + (dg * inv_full + 127) / 255;
                        let ob = sb_full + (db * inv_full + 127) / 255;
                        *dst_ref = (oa.min(255) << 24)
                            | (or.min(255) << 16)
                            | (og.min(255) << 8)
                            | ob.min(255);
                    }
                }
            }
        };

        let blend_sdf_pixel = |buf: &mut [u32], row: usize, px: i32, py: i32| {
            let dist = Self::rounded_rect_sdf(px, py, x, y, w, h, rad);
            let cov = (0.5 - dist).clamp(0.0, 1.0);
            if cov <= 0.0 {
                return;
            }
            let sa = ((a as f32) * cov).round() as u32;
            let sr = ((r as u32 * sa) + 127) / 255;
            let sg = ((g as u32 * sa) + 127) / 255;
            let sb = ((b as u32 * sa) + 127) / 255;
            if sa >= 255 {
                buf[row + px as usize] = (255 << 24) | (sr << 16) | (sg << 8) | sb;
            } else {
                let inv = 255 - sa;
                let dst = buf[row + px as usize];
                let da = (dst >> 24) & 0xFF;
                let dr = (dst >> 16) & 0xFF;
                let dg = (dst >> 8) & 0xFF;
                let db = dst & 0xFF;
                let oa = sa + (da * inv + 127) / 255;
                let or = sr + (dr * inv + 127) / 255;
                let og = sg + (dg * inv + 127) / 255;
                let ob = sb + (db * inv + 127) / 255;
                buf[row + px as usize] = (oa.min(255) << 24)
                    | (or.min(255) << 16)
                    | (og.min(255) << 8)
                    | ob.min(255);
            }
        };

        let top_corner_end = y + rad_i + 1;
        let bot_corner_start = y + h - rad_i - 1;
        let mid_x0 = (x + rad_i + 1).clamp(x0, x1);
        let mid_x1 = (x + w - rad_i - 1).clamp(mid_x0, x1);

        for py in y0..y1 {
            let row = (py * stride) as usize;
            if py >= top_corner_end && py < bot_corner_start {
                // Banda central completamente plana: sin SDF ni sqrt
                fill_span_solid(buf, row, x0, x1);
            } else {
                // Solo evaluar SDF en las esquinas izquierda y derecha; centro plano rápido
                for px in x0..mid_x0 {
                    blend_sdf_pixel(buf, row, px, py);
                }
                fill_span_solid(buf, row, mid_x0, mid_x1);
                for px in mid_x1..x1 {
                    blend_sdf_pixel(buf, row, px, py);
                }
            }
        }
    }

    /// Dibuja un anillo redondeado sólido de grosor arbitrario mediante SDF en una sola pasada
    /// (sin huecos ni anillos concéntricos en las esquinas).
    pub fn draw_rounded_rect_ring(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        outer_radius: i32,
        thickness: i32,
        a: u8,
        r: u8,
        g: u8,
        b: u8,
    ) {
        if w <= 0 || h <= 0 || thickness <= 0 {
            return;
        }
        let thick = thickness.min(w / 2).min(h / 2).max(1);
        let rad_out = outer_radius.min(w / 2).min(h / 2).max(0) as f32;
        let iw = (w - thick * 2).max(0);
        let ih = (h - thick * 2).max(0);
        let rad_in = (rad_out - thick as f32).max(0.0);

        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(self.width);
        let y1 = (y + h).min(self.height);
        let stride = self.width;
        let buf = self.slice_mut();

        let inner_left = x + thick + 1;
        let inner_right = x + w - thick - 1;
        let inner_top = y + thick + 1;
        let inner_bottom = y + h - thick - 1;

        for py in y0..y1 {
            let row = (py * stride) as usize;
            let in_y_interior = py > inner_top && py < inner_bottom;
            for px in x0..x1 {
                if in_y_interior && px > inner_left && px < inner_right {
                    continue;
                }
                let d_out = Self::rounded_rect_sdf(px, py, x, y, w, h, rad_out);
                let cov_out = (0.5 - d_out).clamp(0.0, 1.0);
                if cov_out <= 0.0 {
                    continue;
                }
                let cov_in = if iw > 0 && ih > 0 {
                    let d_in =
                        Self::rounded_rect_sdf(px, py, x + thick, y + thick, iw, ih, rad_in);
                    (0.5 - d_in).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let cov = (cov_out - cov_in).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let eff_a = ((a as f32 * cov).round() as u32).min(255);
                if eff_a == 0 {
                    continue;
                }
                let idx = row + px as usize;
                let pr = (r as u32 * eff_a + 127) / 255;
                let pg = (g as u32 * eff_a + 127) / 255;
                let pb = (b as u32 * eff_a + 127) / 255;
                buf[idx] = (eff_a << 24) | (pr << 16) | (pg << 8) | pb;
            }
        }
    }

    pub fn draw_rounded_rect_outline(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        a: u8,
        r: u8,
        g: u8,
        b: u8,
    ) {
        if w <= 0 || h <= 0 || a == 0 {
            return;
        }
        let rad_i = radius.min(w / 2).min(h / 2).max(0);
        let rad = rad_i as f32;
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(self.width);
        let y1 = (y + h).min(self.height);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let stride = self.width;
        let buf = self.slice_mut();

        let edge_pad = rad_i + 2;
        let top_band_end = y + 2;
        let bot_band_start = y + h - 2;
        let top_corner_end = y + edge_pad;
        let bot_corner_start = y + h - edge_pad;

        let stroke_px = |buf: &mut [u32], row: usize, px: i32, py: i32| {
            let dist = Self::rounded_rect_sdf(px, py, x, y, w, h, rad);
            let cov = (0.65 - (dist + 0.5).abs()).clamp(0.0, 1.0);
            if cov <= 0.0 {
                return;
            }
            let sa = ((a as f32) * cov).round() as u32;
            let inv = 255 - sa;
            let sr = ((r as u32 * sa) + 127) / 255;
            let sg = ((g as u32 * sa) + 127) / 255;
            let sb = ((b as u32 * sa) + 127) / 255;
            let dst = buf[row + px as usize];
            let da = (dst >> 24) & 0xFF;
            let dr = (dst >> 16) & 0xFF;
            let dg = (dst >> 8) & 0xFF;
            let db = dst & 0xFF;
            let oa = sa + (da * inv + 127) / 255;
            let or = sr + (dr * inv + 127) / 255;
            let og = sg + (dg * inv + 127) / 255;
            let ob = sb + (db * inv + 127) / 255;
            buf[row + px as usize] = (oa.min(255) << 24)
                | (or.min(255) << 16)
                | (og.min(255) << 8)
                | ob.min(255);
        };

        for py in y0..y1 {
            let row = (py * stride) as usize;
            if py < top_band_end || py >= bot_band_start {
                for px in x0..x1 {
                    stroke_px(buf, row, px, py);
                }
            } else if py < top_corner_end || py >= bot_corner_start {
                let lx1 = (x + edge_pad).clamp(x0, x1);
                let rx0 = (x + w - edge_pad).clamp(lx1, x1);
                for px in x0..lx1 {
                    stroke_px(buf, row, px, py);
                }
                for px in rx0..x1 {
                    stroke_px(buf, row, px, py);
                }
            } else {
                let lx1 = (x + 2).clamp(x0, x1);
                let rx0 = (x + w - 2).clamp(lx1, x1);
                for px in x0..lx1 {
                    stroke_px(buf, row, px, py);
                }
                for px in rx0..x1 {
                    stroke_px(buf, row, px, py);
                }
            }
        }
    }

    pub fn fill_circle(&mut self, cx: i32, cy: i32, radius: i32, a: u8, r: u8, g: u8, b: u8) {
        if radius <= 0 {
            return;
        }
        let x0 = (cx - radius - 1).max(0);
        let y0 = (cy - radius - 1).max(0);
        let x1 = (cx + radius + 2).min(self.width);
        let y1 = (cy + radius + 2).min(self.height);
        let stride = self.width;
        let r_f = radius as f32;
        let buf = self.slice_mut();

        for py in y0..y1 {
            let dy = py as f32 - cy as f32;
            let row = (py * stride) as usize;
            for px in x0..x1 {
                let dx = px as f32 - cx as f32;
                let dist = (dx * dx + dy * dy).sqrt();
                let cov = (r_f + 0.5 - dist).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let sa = ((a as f32) * cov).round() as u32;
                let inv = 255 - sa;
                let sr = ((r as u32 * sa) + 127) / 255;
                let sg = ((g as u32 * sa) + 127) / 255;
                let sb = ((b as u32 * sa) + 127) / 255;
                let dst = buf[row + px as usize];
                let da = (dst >> 24) & 0xFF;
                let dr = (dst >> 16) & 0xFF;
                let dg = (dst >> 8) & 0xFF;
                let db = dst & 0xFF;
                let oa = sa + (da * inv + 127) / 255;
                let or = sr + (dr * inv + 127) / 255;
                let og = sg + (dg * inv + 127) / 255;
                let ob = sb + (db * inv + 127) / 255;
                buf[row + px as usize] = (oa.min(255) << 24)
                    | (or.min(255) << 16)
                    | (og.min(255) << 8)
                    | ob.min(255);
            }
        }
    }

    /// Draws GDI text onto the surface, then fixes GDI's zeroed alpha channel on drawn pixels.
    pub fn draw_text(&mut self, text: &str, x: i32, y: i32, w: i32, h: i32, font: HFONT, r: u8, g: u8, b: u8, align: u32) {
        use windows::Win32::Graphics::Gdi::{DrawTextW, DRAW_TEXT_FORMAT};
        unsafe {
            let old_font = SelectObject(self.hdc, font);
            SetBkMode(self.hdc, TRANSPARENT);
            SetTextColor(self.hdc, rgb_colorref(r, g, b));
            let mut rc = RECT {
                left: x,
                top: y,
                right: x + w,
                bottom: y + h,
            };
            let mut wide = to_wide(text);
            // Pop null terminator for DrawTextW length or pass -1
            let _ = wide.pop();
            // Clear sentinel alpha in target rect? Instead, set alpha=255 for any pixel GDI touched!
            // To detect GDI-touched pixels cleanly, we check pixels where alpha == 0 && (rgb != 0) or use a temp mask.
            // Even simpler: DrawTextW on non-black text onto a dark bg keeps alpha=0 on touched pixels.
            // So before DrawTextW, we can't rely on alpha==0 if background is transparent.
            // Let's set a sentinel or simply force alpha=255 on any pixel that changed!
            let x0 = x.max(0);
            let y0 = y.max(0);
            let x1 = (x + w).min(self.width);
            let y1 = (y + h).min(self.height);
            let bw = (x1 - x0).max(0) as usize;
            let bh = (y1 - y0).max(0) as usize;
            let mut before = vec![0u32; bw * bh];
            let stride = self.width;
            {
                let buf = self.slice_mut();
                for row in 0..bh {
                    let src_off = ((y0 + row as i32) * stride + x0) as usize;
                    before[row * bw..(row + 1) * bw].copy_from_slice(&buf[src_off..src_off + bw]);
                }
            }
            DrawTextW(self.hdc, &mut wide, &mut rc, DRAW_TEXT_FORMAT(align));
            {
                let buf = self.slice_mut();
                for row in 0..bh {
                    let src_off = ((y0 + row as i32) * stride + x0) as usize;
                    for col in 0..bw {
                        let idx = src_off + col;
                        if buf[idx] != before[row * bw + col] {
                            buf[idx] |= 0xFF00_0000;
                        }
                    }
                }
            }
            SelectObject(self.hdc, old_font);
        }
    }

    pub fn present(&self, hwnd: HWND, screen_x: i32, screen_y: i32) {
        self.present_alpha(hwnd, screen_x, screen_y, 255);
    }

    pub fn present_alpha(&self, hwnd: HWND, screen_x: i32, screen_y: i32, global_alpha: u8) {
        unsafe {
            let hdc_screen = GetDC(HWND::default());
            let pt_dst = POINT { x: screen_x, y: screen_y };
            let size = SIZE { cx: self.width, cy: self.height };
            let pt_src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: global_alpha,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                hwnd,
                hdc_screen,
                Some(&pt_dst),
                Some(&size),
                self.hdc,
                Some(&pt_src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            ReleaseDC(HWND::default(), hdc_screen);
        }
    }
}

impl Drop for AlphaSurface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.hdc, self.old_obj);
            let _ = DeleteObject(self.hbmp);
            let _ = DeleteDC(self.hdc);
        }
    }
}

pub fn default_arrow_cursor() -> PCWSTR {
    IDC_ARROW
}

pub fn set_autostart_enabled(enabled: bool) {
    use windows::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_SET_VALUE, REG_SZ,
    };
    unsafe {
        let subkey = to_wide("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
        let val_name = to_wide("RustPowerToys");
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        )
        .is_ok()
        {
            if enabled {
                if let Ok(exe_path) = std::env::current_exe() {
                    let quoted = format!("\"{}\" --hidden", exe_path.display());
                    let wide_val = to_wide(&quoted);
                    let bytes = std::slice::from_raw_parts(
                        wide_val.as_ptr() as *const u8,
                        wide_val.len() * 2,
                    );
                    let _ = RegSetValueExW(
                        hkey,
                        PCWSTR(val_name.as_ptr()),
                        0,
                        REG_SZ,
                        Some(bytes),
                    );
                }
            } else {
                let _ = RegDeleteValueW(hkey, PCWSTR(val_name.as_ptr()));
            }
            let _ = RegCloseKey(hkey);
        }
    }
}
