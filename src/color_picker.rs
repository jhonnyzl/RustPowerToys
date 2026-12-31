use std::cell::RefCell;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetPixel, ReleaseDC, DT_CENTER, DT_LEFT, DT_SINGLELINE, DT_VCENTER,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, KillTimer,
    PostMessageW, SendMessageW, SetForegroundWindow, SetTimer, SetWindowPos, SetWindowsHookExW,
    ShowWindow, UnhookWindowsHookEx, HHOOK, HMENU, HTCAPTION, HWND_TOPMOST, IDC_ARROW,
    KBDLLHOOKSTRUCT, MSLLHOOKSTRUCT, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_SHOW, WH_KEYBOARD_LL,
    WH_MOUSE_LL, WM_APP, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_NCLBUTTONDOWN, WM_RBUTTONDOWN, WM_TIMER, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::config::AppConfig;
use crate::win_utils::{
    copy_text_to_clipboard, create_ui_font, primary_monitor_work_rect, register_window_class,
    to_wide, AlphaSurface,
};

pub const WM_COLOR_PICKED: u32 = WM_APP + 10;
const WM_PICKER_UPDATE: u32 = WM_APP + 11;
const WM_PICKER_FINISH: u32 = WM_APP + 12;
const WM_PICKER_CANCEL: u32 = WM_APP + 13;

const PILL_W: i32 = 142;
const PILL_H: i32 = 48;
const ED_W: i32 = 440;
const ED_H: i32 = 316;
const TIMER_ANIM: usize = 201;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HoverTarget {
    None,
    PickBtn,
    CloseBtn,
    Card(usize),
    History(usize),
    Shade(usize),
}

struct PickerState {
    pill_hwnd: HWND,
    main_hwnd: HWND,
    mouse_hook: HHOOK,
    kbd_hook: HHOOK,
    cursor: POINT,
    current_rgb: [u8; 3],
}

struct EditorState {
    hwnd: HWND,
    main_hwnd: HWND,
    win_x: i32,
    win_y: i32,
    rgb: [u8; 3],
    shades: Vec<[u8; 3]>,
    history: Vec<[u8; 3]>,
    hovered: HoverTarget,
    pressed: HoverTarget,
    copied_row: Option<usize>,
    anim_ticks: u8,
    copy_rects: Vec<(RECT, String)>,
    history_rects: Vec<(RECT, [u8; 3])>,
    shade_rects: Vec<(RECT, [u8; 3])>,
    pick_btn_rect: RECT,
    close_btn_rect: RECT,
}

thread_local! {
    static PICKER_STATE: RefCell<Option<PickerState>> = const { RefCell::new(None) };
    static EDITOR_STATE: RefCell<Option<EditorState>> = const { RefCell::new(None) };
}

pub fn rgb_to_hex(r: u8, g: u8, b: u8) -> String {
    format!("{:02x}{:02x}{:02x}", r, g, b)
}

pub fn rgb_to_hex_hash(r: u8, g: u8, b: u8) -> String {
    format!("#{:02X}{:02X}{:02X}", r, g, b)
}

pub fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (u16, u8, u8) {
    let rf = r as f32 / 255.0;
    let gf = g as f32 / 255.0;
    let bf = b as f32 / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let l = (max + min) / 2.0;
    if (max - min).abs() < 1e-5 {
        return (0, 0, (l * 100.0).round() as u8);
    }
    let d = max - min;
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let mut h = if (max - rf).abs() < 1e-5 {
        (gf - bf) / d + if gf < bf { 6.0 } else { 0.0 }
    } else if (max - gf).abs() < 1e-5 {
        (bf - rf) / d + 2.0
    } else {
        (rf - gf) / d + 4.0
    };
    h /= 6.0;
    ((h * 360.0).round() as u16 % 360, (s * 100.0).round() as u8, (l * 100.0).round() as u8)
}

fn compute_shades(rgb: [u8; 3]) -> Vec<[u8; 3]> {
    let factors = [1.45_f32, 1.2, 1.0, 0.72, 0.45, 0.2];
    factors
        .into_iter()
        .map(|f| {
            if f >= 1.0 {
                let t = f - 1.0;
                [
                    (rgb[0] as f32 + (255.0 - rgb[0] as f32) * t).clamp(0.0, 255.0) as u8,
                    (rgb[1] as f32 + (255.0 - rgb[1] as f32) * t).clamp(0.0, 255.0) as u8,
                    (rgb[2] as f32 + (255.0 - rgb[2] as f32) * t).clamp(0.0, 255.0) as u8,
                ]
            } else {
                [
                    (rgb[0] as f32 * f).clamp(0.0, 255.0) as u8,
                    (rgb[1] as f32 * f).clamp(0.0, 255.0) as u8,
                    (rgb[2] as f32 * f).clamp(0.0, 255.0) as u8,
                ]
            }
        })
        .collect()
}

fn sample_screen_pixel(x: i32, y: i32) -> [u8; 3] {
    unsafe {
        let hdc = GetDC(HWND::default());
        let cr = GetPixel(hdc, x, y);
        ReleaseDC(HWND::default(), hdc);
        if cr.0 == u32::MAX {
            return [0, 0, 0];
        }
        [(cr.0 & 0xFF) as u8, ((cr.0 >> 8) & 0xFF) as u8, ((cr.0 >> 16) & 0xFF) as u8]
    }
}

pub fn start_color_picker(main_hwnd: HWND) {
    stop_color_picker();

    let class_name = "RustPowerToys_ColorPill";
    let _ = register_window_class(class_name, Some(pill_wnd_proc), IDC_ARROW);

    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }

    let wide_class = to_wide(class_name);
    let wide_title = to_wide("ColorPill");
    let pill_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT,
            PCWSTR(wide_class.as_ptr()),
            PCWSTR(wide_title.as_ptr()),
            WS_POPUP,
            pt.x + 18,
            pt.y + 18,
            PILL_W,
            PILL_H,
            HWND::default(),
            HMENU::default(),
            None,
            None,
        )
        .unwrap_or_default()
    };

    if pill_hwnd.0.is_null() {
        return;
    }

    let mouse_hook = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(ll_mouse_proc), None, 0) }
        .unwrap_or_default();
    let kbd_hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(ll_kbd_proc), None, 0) }
        .unwrap_or_default();

    let rgb = sample_screen_pixel(pt.x, pt.y);

    PICKER_STATE.with(|cell| {
        *cell.borrow_mut() = Some(PickerState {
            pill_hwnd,
            main_hwnd,
            mouse_hook,
            kbd_hook,
            cursor: pt,
            current_rgb: rgb,
        });
    });

    render_pill();
    unsafe {
        let _ = SetWindowPos(
            pill_hwnd,
            HWND_TOPMOST,
            pt.x + 18,
            pt.y + 18,
            PILL_W,
            PILL_H,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

fn stop_color_picker() {
    PICKER_STATE.with(|cell| {
        if let Some(st) = cell.borrow_mut().take() {
            unsafe {
                if !st.mouse_hook.is_invalid() {
                    let _ = UnhookWindowsHookEx(st.mouse_hook);
                }
                if !st.kbd_hook.is_invalid() {
                    let _ = UnhookWindowsHookEx(st.kbd_hook);
                }
                if !st.pill_hwnd.0.is_null() {
                    let _ = DestroyWindow(st.pill_hwnd);
                }
            }
        }
    });
}

fn render_pill() {
    PICKER_STATE.with(|cell| {
        let borrow = cell.borrow();
        let Some(st) = borrow.as_ref() else { return };
        let Some(mut surf) = AlphaSurface::new(PILL_W, PILL_H) else { return };

        surf.clear(0);
        surf.fill_rounded_rect(0, 0, PILL_W, PILL_H, 11, 245, 44, 38, 36);
        surf.draw_rounded_rect_outline(0, 0, PILL_W, PILL_H, 11, 180, 120, 110, 108);

        let rgb = st.current_rgb;
        surf.fill_rounded_rect(10, 10, 28, 28, 7, 255, rgb[0], rgb[1], rgb[2]);
        surf.draw_rounded_rect_outline(10, 10, 28, 28, 7, 130, 255, 255, 255);

        let font = create_ui_font(17, false, true);
        let hex = rgb_to_hex(rgb[0], rgb[1], rgb[2]);
        surf.draw_text(
            &hex,
            48,
            0,
            PILL_W - 56,
            PILL_H,
            font,
            245,
            245,
            245,
            (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
        );
        unsafe {
            let _ = DeleteObject(font);
        }

        surf.present(st.pill_hwnd, st.cursor.x + 18, st.cursor.y + 18);
    });
}

unsafe extern "system" fn ll_mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let info = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        let msg = wparam.0 as u32;
        if msg == WM_MOUSEMOVE {
            let pill = PICKER_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let st = borrow.as_mut()?;
                st.cursor = info.pt;
                Some(st.pill_hwnd)
            });
            if let Some(hwnd) = pill {
                let _ = PostMessageW(hwnd, WM_PICKER_UPDATE, WPARAM(0), LPARAM(0));
            }
        } else if msg == WM_LBUTTONDOWN {
            let pill = PICKER_STATE.with(|cell| cell.borrow().as_ref().map(|s| s.pill_hwnd));
            if let Some(hwnd) = pill {
                let _ = PostMessageW(hwnd, WM_PICKER_FINISH, WPARAM(0), LPARAM(0));
            }
            return LRESULT(1);
        } else if msg == WM_RBUTTONDOWN {
            let pill = PICKER_STATE.with(|cell| cell.borrow().as_ref().map(|s| s.pill_hwnd));
            if let Some(hwnd) = pill {
                let _ = PostMessageW(hwnd, WM_PICKER_CANCEL, WPARAM(0), LPARAM(0));
            }
            return LRESULT(1);
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

unsafe extern "system" fn ll_kbd_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let info = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        if info.vkCode == VK_ESCAPE.0 as u32 {
            let pill = PICKER_STATE.with(|cell| cell.borrow().as_ref().map(|s| s.pill_hwnd));
            if let Some(hwnd) = pill {
                let _ = PostMessageW(hwnd, WM_PICKER_CANCEL, WPARAM(0), LPARAM(0));
            }
            return LRESULT(1);
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

unsafe extern "system" fn pill_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_PICKER_UPDATE => {
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let rgb = sample_screen_pixel(pt.x, pt.y);
            PICKER_STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.cursor = pt;
                    st.current_rgb = rgb;
                }
            });
            render_pill();
            LRESULT(0)
        }
        WM_PICKER_FINISH => {
            let result = PICKER_STATE.with(|cell| {
                cell.borrow()
                    .as_ref()
                    .map(|st| (st.main_hwnd, st.current_rgb))
            });
            stop_color_picker();
            if let Some((main_hwnd, rgb)) = result {
                let hex = rgb_to_hex_hash(rgb[0], rgb[1], rgb[2]);
                copy_text_to_clipboard(&hex);
                let packed = (rgb[0] as usize) | ((rgb[1] as usize) << 8) | ((rgb[2] as usize) << 16);
                let _ = PostMessageW(main_hwnd, WM_COLOR_PICKED, WPARAM(packed), LPARAM(0));
            }
            LRESULT(0)
        }
        WM_PICKER_CANCEL => {
            stop_color_picker();
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn show_color_editor(main_hwnd: HWND, rgb: [u8; 3], config: &AppConfig) {
    EDITOR_STATE.with(|cell| {
        if let Some(st) = cell.borrow_mut().take() {
            unsafe {
                let _ = DestroyWindow(st.hwnd);
            }
        }
    });

    let class_name = "RustPowerToys_ColorEditor";
    let _ = register_window_class(class_name, Some(editor_wnd_proc), IDC_ARROW);

    let mon = primary_monitor_work_rect();
    let win_x = mon.left + (mon.right - mon.left - ED_W) / 2;
    let win_y = mon.top + (mon.bottom - mon.top - ED_H) / 2;

    let wide_class = to_wide(class_name);
    let wide_title = to_wide("Selector de colores");
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            PCWSTR(wide_class.as_ptr()),
            PCWSTR(wide_title.as_ptr()),
            WS_POPUP,
            win_x,
            win_y,
            ED_W,
            ED_H,
            HWND::default(),
            HMENU::default(),
            None,
            None,
        )
        .unwrap_or_default()
    };

    if hwnd.0.is_null() {
        return;
    }

    let shades = compute_shades(rgb);

    EDITOR_STATE.with(|cell| {
        *cell.borrow_mut() = Some(EditorState {
            hwnd,
            main_hwnd,
            win_x,
            win_y,
            rgb,
            shades,
            history: config.color_history.clone(),
            hovered: HoverTarget::None,
            pressed: HoverTarget::None,
            copied_row: None,
            anim_ticks: 0,
            copy_rects: Vec::new(),
            history_rects: Vec::new(),
            shade_rects: Vec::new(),
            pick_btn_rect: RECT { left: 20, top: 48, right: 140, bottom: 82 },
            close_btn_rect: RECT { left: ED_W - 44, top: 8, right: ED_W - 8, bottom: 38 },
        });
    });

    render_editor();
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

fn render_editor() {
    EDITOR_STATE.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(st) = borrow.as_mut() else { return };
        let Some(mut surf) = AlphaSurface::new(ED_W, ED_H) else { return };

        let t = crate::theme::current();
        surf.clear(0);
        // Main Fluent rounded container
        surf.fill_rounded_rect(0, 0, ED_W, ED_H, 12, 246, t.bg[0], t.bg[1], t.bg[2]);
        // Subtle header panel
        surf.fill_rounded_rect(1, 1, ED_W - 2, 92, 11, 255, t.header_bg[0], t.header_bg[1], t.header_bg[2]);
        surf.fill_rect(1, 80, ED_W - 2, 14, 255, t.header_bg[0], t.header_bg[1], t.header_bg[2]);
        // Outer Fluent border
        surf.draw_rounded_rect_outline(0, 0, ED_W, ED_H, 12, 165, t.border[0], t.border[1], t.border[2]);

        let font_title = create_ui_font(14, false, true);
        let font_btn = create_ui_font(14, false, true);
        let font_val = create_ui_font(15, false, false);
        let font_small = create_ui_font(13, false, false);

        // Title & icono propio de la app (color fijo, no sigue el acento)
        surf.fill_rounded_rect(20, 14, 14, 14, 4, 255, 34, 150, 243);
        surf.draw_text(
            "Selector de colores",
            42,
            8,
            240,
            28,
            font_title,
            t.text[0],
            t.text[1],
            t.text[2],
            (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
        );

        // Close button with Fluent red hover
        let close_rc = st.close_btn_rect;
        if st.hovered == HoverTarget::CloseBtn {
            let is_press = st.pressed == HoverTarget::CloseBtn;
            let (r, g, b) = if is_press { (165, 32, 32) } else { (196, 43, 43) };
            surf.fill_rounded_rect(
                close_rc.left,
                close_rc.top,
                close_rc.right - close_rc.left,
                close_rc.bottom - close_rc.top,
                6,
                255,
                r,
                g,
                b,
            );
        }
        surf.draw_text(
            "✕",
            close_rc.left,
            close_rc.top,
            close_rc.right - close_rc.left,
            close_rc.bottom - close_rc.top,
            font_small,
            245,
            245,
            245,
            (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
        );

        // "Seleccionar" button with hover + click sink
        let mut pb = st.pick_btn_rect;
        let is_pb_hov = st.hovered == HoverTarget::PickBtn;
        let is_pb_press = st.pressed == HoverTarget::PickBtn;
        if is_pb_press {
            pb.left += 1;
            pb.top += 1;
            pb.right -= 1;
            pb.bottom -= 1;
        }
        let (pr, pg, pb_col) = if is_pb_press {
            (t.row_bg[0], t.row_bg[1], t.row_bg[2])
        } else if is_pb_hov {
            (t.surface_hover[0], t.surface_hover[1], t.surface_hover[2])
        } else {
            (t.surface[0], t.surface[1], t.surface[2])
        };
        surf.fill_rounded_rect(pb.left, pb.top, pb.right - pb.left, pb.bottom - pb.top, 7, 255, pr, pg, pb_col);
        surf.draw_rounded_rect_outline(
            pb.left,
            pb.top,
            pb.right - pb.left,
            pb.bottom - pb.top,
            7,
            if is_pb_hov { 220 } else { 150 },
            t.border[0],
            t.border[1],
            t.border[2],
        );
        surf.draw_text(
            "Seleccionar",
            pb.left,
            pb.top,
            pb.right - pb.left,
            pb.bottom - pb.top,
            font_btn,
            t.text[0],
            t.text[1],
            t.text[2],
            (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
        );

        // Circular history swatches
        st.history_rects.clear();
        for (i, &col) in st.history.iter().take(7).enumerate() {
            let cx = 172 + (i as i32) * 36;
            let cy = 65;
            let is_sel = col == st.rgb;
            let is_hov = st.hovered == HoverTarget::History(i);
            let is_press = st.pressed == HoverTarget::History(i);
            if is_sel || is_hov {
                surf.fill_circle(
                    cx,
                    cy,
                    15,
                    if is_sel { 220 } else { 140 },
                    235,
                    235,
                    245,
                );
                surf.fill_circle(cx, cy, 13, 255, t.header_bg[0], t.header_bg[1], t.header_bg[2]);
            }
            let rad = if is_press { 10 } else if is_hov { 12 } else { 11 };
            surf.fill_circle(cx, cy, rad, 255, col[0], col[1], col[2]);
            st.history_rects.push((
                RECT { left: cx - 15, top: cy - 15, right: cx + 15, bottom: cy + 15 },
                col,
            ));
        }

        // Left vertical shade strip with rounded capsule look
        st.shade_rects.clear();
        for (i, &sh) in st.shades.iter().enumerate() {
            let sy = 108 + (i as i32) * 31;
            let is_hov = st.hovered == HoverTarget::Shade(i);
            let sx = if is_hov { 18 } else { 20 };
            let sw = if is_hov { 26 } else { 22 };
            let rad = if i == 0 || i == st.shades.len() - 1 { 6 } else { 2 };
            surf.fill_rounded_rect(sx, sy, sw, 30, rad, 255, sh[0], sh[1], sh[2]);
            if sh == st.rgb || is_hov {
                surf.draw_rounded_rect_outline(sx, sy, sw, 30, rad, 220, 255, 255, 255);
            }
            st.shade_rects.push((
                RECT { left: 16, top: sy, right: 46, bottom: sy + 30 },
                sh,
            ));
        }

        // HEX / RGB / HSL cards with hover, click press, and animated "Copiado ✓"
        let [r, g, b] = st.rgb;
        let hex = rgb_to_hex(r, g, b);
        let rgb_s = format!("rgb({}, {}, {})", r, g, b);
        let (h, s, l) = rgb_to_hsl(r, g, b);
        let hsl_s = format!("hsl({}, {}%, {}%)", h, s, l);

        let rows = vec![("HEX", hex), ("RGB", rgb_s), ("HSL", hsl_s)];
        st.copy_rects.clear();

        for (i, (label, val)) in rows.into_iter().enumerate() {
            let ry = 108 + (i as i32) * 62;
            let is_hov = st.hovered == HoverTarget::Card(i);
            let is_press = st.pressed == HoverTarget::Card(i);
            let is_copied = st.copied_row == Some(i) && st.anim_ticks > 0;

            let mut cx = 58;
            let mut cy = ry;
            let mut cw = 362;
            let mut ch = 50;
            if is_press {
                cx += 1;
                cy += 1;
                cw -= 2;
                ch -= 2;
            }

            let (cr, cg, cb) = if is_copied {
                (34, 68, 48)
            } else if is_press {
                (t.bg[0], t.bg[1], t.bg[2])
            } else if is_hov {
                (t.row_hover[0], t.row_hover[1], t.row_hover[2])
            } else {
                (t.row_bg[0], t.row_bg[1], t.row_bg[2])
            };
            surf.fill_rounded_rect(cx, cy, cw, ch, 8, 255, cr, cg, cb);

            let ac = crate::theme::accent_rgb();
            let (br, bg_c, bb, ba) = if is_copied {
                (70, 210, 125, 220)
            } else if is_hov {
                (ac[0], ac[1], ac[2], 190)
            } else {
                (t.border[0], t.border[1], t.border[2], 140)
            };
            surf.draw_rounded_rect_outline(cx, cy, cw, ch, 8, ba, br, bg_c, bb);

            surf.draw_text(
                label,
                cx + 16,
                cy,
                48,
                ch,
                font_small,
                t.text_muted[0],
                t.text_muted[1],
                t.text_muted[2],
                (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
            );

            surf.draw_text(
                &val,
                cx + 72,
                cy,
                205,
                ch,
                font_val,
                t.text[0],
                t.text[1],
                t.text[2],
                (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
            );

            // Copy badge on the right
            let badge_x = cx + cw - 78;
            let badge_y = cy + 11;
            if is_copied {
                surf.fill_rounded_rect(badge_x, badge_y, 66, 28, 6, 255, 42, 165, 95);
                surf.draw_text(
                    "Copiado ✓",
                    badge_x,
                    badge_y,
                    66,
                    28,
                    font_small,
                    255,
                    255,
                    255,
                    (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
                );
            } else {
                surf.fill_rounded_rect(
                    badge_x,
                    badge_y,
                    66,
                    28,
                    6,
                    255,
                    if is_hov { t.accent[0] } else { t.surface[0] },
                    if is_hov { t.accent[1] } else { t.surface[1] },
                    if is_hov { t.accent[2] } else { t.surface[2] },
                );
                let copy_fg = if is_hov { t.accent_text_on } else { t.text };
                surf.draw_text(
                    "Copiar",
                    badge_x,
                    badge_y,
                    66,
                    28,
                    font_small,
                    copy_fg[0],
                    copy_fg[1],
                    copy_fg[2],
                    (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
                );
            }

            let copy_val = if label == "HEX" { format!("#{}", val) } else { val };
            st.copy_rects.push((
                RECT { left: 58, top: ry, right: 420, bottom: ry + 50 },
                copy_val,
            ));
        }

        unsafe {
            let _ = DeleteObject(font_title);
            let _ = DeleteObject(font_btn);
            let _ = DeleteObject(font_val);
            let _ = DeleteObject(font_small);
        }

        surf.present(st.hwnd, st.win_x, st.win_y);
    });
}

fn hit_test_editor(st: &EditorState, x: i32, y: i32) -> HoverTarget {
    let in_rc = |rc: &RECT| x >= rc.left && x <= rc.right && y >= rc.top && y <= rc.bottom;
    if in_rc(&st.close_btn_rect) {
        return HoverTarget::CloseBtn;
    }
    if in_rc(&st.pick_btn_rect) {
        return HoverTarget::PickBtn;
    }
    for (i, (rc, _)) in st.copy_rects.iter().enumerate() {
        if in_rc(rc) {
            return HoverTarget::Card(i);
        }
    }
    for (i, (rc, _)) in st.history_rects.iter().enumerate() {
        if in_rc(rc) {
            return HoverTarget::History(i);
        }
    }
    for (i, (rc, _)) in st.shade_rects.iter().enumerate() {
        if in_rc(rc) {
            return HoverTarget::Shade(i);
        }
    }
    HoverTarget::None
}

unsafe extern "system" fn editor_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let changed = EDITOR_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return false };
                let hit = hit_test_editor(st, x, y);
                if st.hovered != hit {
                    st.hovered = hit;
                    true
                } else {
                    false
                }
            });
            if changed {
                render_editor();
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let hit = EDITOR_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return HoverTarget::None };
                let h = hit_test_editor(st, x, y);
                st.pressed = h;
                h
            });
            if hit == HoverTarget::None && y <= 40 {
                // Drag window from title bar
                let _ = ReleaseCapture();
                SendMessageW(hwnd, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(0));
                let mut rc = RECT::default();
                if windows::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd, &mut rc).is_ok() {
                    EDITOR_STATE.with(|cell| {
                        if let Some(st) = cell.borrow_mut().as_mut() {
                            st.win_x = rc.left;
                            st.win_y = rc.top;
                        }
                    });
                }
                return LRESULT(0);
            }
            render_editor();
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut action: Option<u8> = None;
            let mut main_hwnd = HWND::default();

            EDITOR_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return };
                main_hwnd = st.main_hwnd;
                let hit = hit_test_editor(st, x, y);
                let was_pressed = st.pressed;
                st.pressed = HoverTarget::None;
                if hit != was_pressed {
                    return;
                }
                match hit {
                    HoverTarget::CloseBtn => action = Some(2),
                    HoverTarget::PickBtn => action = Some(1),
                    HoverTarget::Card(i) => {
                        if let Some((_, val)) = st.copy_rects.get(i) {
                            copy_text_to_clipboard(val);
                            st.copied_row = Some(i);
                            st.anim_ticks = 14;
                            let _ = SetTimer(hwnd, TIMER_ANIM, 55, None);
                        }
                    }
                    HoverTarget::History(i) => {
                        if let Some((_, col)) = st.history_rects.get(i) {
                            st.rgb = *col;
                            st.shades = compute_shades(*col);
                            let hex = rgb_to_hex_hash(col[0], col[1], col[2]);
                            copy_text_to_clipboard(&hex);
                            st.copied_row = Some(0);
                            st.anim_ticks = 14;
                            let _ = SetTimer(hwnd, TIMER_ANIM, 55, None);
                        }
                    }
                    HoverTarget::Shade(i) => {
                        if let Some((_, sh)) = st.shade_rects.get(i) {
                            st.rgb = *sh;
                            let hex = rgb_to_hex_hash(sh[0], sh[1], sh[2]);
                            copy_text_to_clipboard(&hex);
                            st.copied_row = Some(0);
                            st.anim_ticks = 14;
                            let _ = SetTimer(hwnd, TIMER_ANIM, 55, None);
                        }
                    }
                    HoverTarget::None => {}
                }
            });

            if let Some(act) = action {
                EDITOR_STATE.with(|cell| {
                    if let Some(st) = cell.borrow_mut().take() {
                        let _ = DestroyWindow(st.hwnd);
                    }
                });
                if act == 1 {
                    start_color_picker(main_hwnd);
                }
            } else {
                render_editor();
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_ANIM {
                let done = EDITOR_STATE.with(|cell| {
                    let mut borrow = cell.borrow_mut();
                    let Some(st) = borrow.as_mut() else { return true };
                    if st.anim_ticks > 0 {
                        st.anim_ticks -= 1;
                    }
                    if st.anim_ticks == 0 {
                        st.copied_row = None;
                        let _ = KillTimer(hwnd, TIMER_ANIM);
                    }
                    false
                });
                if !done {
                    render_editor();
                }
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_KEYDOWN => {
            if wparam.0 as u16 == VK_ESCAPE.0 {
                EDITOR_STATE.with(|cell| {
                    if let Some(st) = cell.borrow_mut().take() {
                        let _ = DestroyWindow(st.hwnd);
                    }
                });
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_color_conversions() {
        assert_eq!(rgb_to_hex(0, 120, 212), "0078d4");
        assert_eq!(rgb_to_hex_hash(0, 120, 212), "#0078D4");
        assert_eq!(rgb_to_hsl(255, 0, 0), (0, 100, 50));
    }
}
