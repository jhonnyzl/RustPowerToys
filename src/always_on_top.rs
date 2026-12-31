use std::cell::RefCell;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::{DeleteObject, DT_CENTER, DT_LEFT, DT_SINGLELINE, DT_VCENTER};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, VK_CONTROL, VK_ESCAPE, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU,
    VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, GetForegroundWindow,
    GetWindowLongW, GetWindowRect, IsIconic, IsWindow, IsWindowVisible, KillTimer, PostMessageW,
    SendMessageW, SetForegroundWindow, SetLayeredWindowAttributes, SetTimer, SetWindowLongW,
    SetWindowPos, SetWindowsHookExW, ShowWindow, UnhookWindowsHookEx, GWL_EXSTYLE, HHOOK, HMENU,
    HTCAPTION, HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW, KBDLLHOOKSTRUCT, LWA_ALPHA, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, SW_SHOW, WH_KEYBOARD_LL, WM_APP, WM_KEYDOWN,
    WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCLBUTTONDOWN, WM_SYSKEYDOWN,
    WM_SYSKEYUP, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::config::AppConfig;
use crate::keyboard_manager::vk_name;
use crate::win_utils::{
    create_ui_font, primary_monitor_work_rect, register_window_class, to_wide, AlphaSurface,
};

pub const WM_AOT_UPDATED: u32 = WM_APP + 35;
const WM_AOT_CAPTURE_REFRESH: u32 = WM_APP + 36;
const WM_AOT_CAPTURE_STOP: u32 = WM_APP + 37;
const TIMER_AOT_SYNC: usize = 301;
const AOT_W: i32 = 460;
const AOT_H: i32 = 432;

const COLOR_PRESETS: [[u8; 3]; 6] = [
    [0, 145, 255],  // Azul
    [32, 210, 80],  // Verde
    [255, 72, 48],  // Rojo
    [255, 193, 7],  // Amarillo
    [130, 95, 235], // Morado
    [245, 245, 250], // Blanco
];

struct PinnedWindow {
    target: HWND,
    border_hwnd: HWND,
    last_rect: RECT,
    last_visible: bool,
    opacity: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AotHit {
    None,
    CloseBtn,
    HotkeyBtn,
    ToggleBorder,
    Color(usize),
    OpMinus,
    OpPlus,
    ThickMinus,
    ThickPlus,
    SaveBtn,
}

struct AotSettingsState {
    hwnd: HWND,
    main_hwnd: HWND,
    win_x: i32,
    win_y: i32,
    config: AppConfig,
    capturing_hotkey: bool,
    live_mods: u32,
    capture_hook: HHOOK,
    hovered: AotHit,
    pressed: AotHit,
    close_rect: RECT,
    hotkey_rect: RECT,
    toggle_rect: RECT,
    color_rects: Vec<RECT>,
    op_minus_rect: RECT,
    op_plus_rect: RECT,
    thick_minus_rect: RECT,
    thick_plus_rect: RECT,
    save_rect: RECT,
}

pub fn format_hotkey(mods: u32, vk: u16) -> String {
    let mut parts = Vec::new();
    if (mods & 8) != 0 {
        parts.push("Win".to_string());
    }
    if (mods & 2) != 0 {
        parts.push("Ctrl".to_string());
    }
    if (mods & 4) != 0 {
        parts.push("Shift".to_string());
    }
    if (mods & 1) != 0 {
        parts.push("Alt".to_string());
    }
    parts.push(vk_name(vk));
    parts.join(" + ")
}

fn format_live_mods(mods: u32) -> String {
    if mods == 0 {
        return "Presiona atajo...".to_string();
    }
    let mut parts = Vec::new();
    if (mods & 8) != 0 {
        parts.push("Win");
    }
    if (mods & 2) != 0 {
        parts.push("Ctrl");
    }
    if (mods & 4) != 0 {
        parts.push("Shift");
    }
    if (mods & 1) != 0 {
        parts.push("Alt");
    }
    format!("{} + ...", parts.join(" + "))
}

fn mod_bit_for_vk(vk: u16) -> Option<u32> {
    if vk == VK_MENU.0 || vk == VK_LMENU.0 || vk == VK_RMENU.0 {
        Some(1)
    } else if vk == VK_CONTROL.0 || vk == VK_LCONTROL.0 || vk == VK_RCONTROL.0 {
        Some(2)
    } else if vk == VK_SHIFT.0 || vk == VK_LSHIFT.0 || vk == VK_RSHIFT.0 {
        Some(4)
    } else if vk == VK_LWIN.0 || vk == VK_RWIN.0 {
        Some(8)
    } else {
        None
    }
}

unsafe extern "system" fn aot_capture_kbd_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code >= 0 {
        let info = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let msg = wparam.0 as u32;
        let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
        let vk = info.vkCode as u16;

        let post = AOT_UI.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let st = borrow.as_mut()?;
            if !st.capturing_hotkey {
                return None;
            }
            if let Some(bit) = mod_bit_for_vk(vk) {
                if is_down {
                    st.live_mods |= bit;
                } else if is_up {
                    st.live_mods &= !bit;
                }
                return Some((st.hwnd, WM_AOT_CAPTURE_REFRESH));
            }
            if is_down {
                if vk == VK_ESCAPE.0 && st.live_mods == 0 {
                    st.capturing_hotkey = false;
                    st.live_mods = 0;
                    return Some((st.hwnd, WM_AOT_CAPTURE_STOP));
                }
                let mods = if st.live_mods == 0 { 2 | 4 } else { st.live_mods };
                st.config.aot_hotkey_mods = mods;
                st.config.aot_hotkey_vk = vk;
                st.capturing_hotkey = false;
                st.live_mods = 0;
                return Some((st.hwnd, WM_AOT_CAPTURE_STOP));
            }
            None
        });

        if let Some((hwnd, msg_id)) = post {
            let _ = PostMessageW(hwnd, msg_id, WPARAM(0), LPARAM(0));
        }
        // Block all hotkeys/keys from reaching other apps or our own global hotkeys while capturing
        return LRESULT(1);
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

fn stop_capture_hook_in_state(st: &mut AotSettingsState) {
    st.capturing_hotkey = false;
    st.live_mods = 0;
    if !st.capture_hook.is_invalid() {
        unsafe {
            let _ = UnhookWindowsHookEx(st.capture_hook);
        }
        st.capture_hook = HHOOK::default();
    }
}

thread_local! {
    static PINNED: RefCell<Vec<PinnedWindow>> = const { RefCell::new(Vec::new()) };
    static AOT_CFG: RefCell<AppConfig> = RefCell::new(AppConfig::load());
    static AOT_UI: RefCell<Option<AotSettingsState>> = const { RefCell::new(None) };
}

pub fn init_always_on_top(config: &AppConfig) {
    AOT_CFG.with(|c| *c.borrow_mut() = config.clone());
}

pub fn update_aot_config(config: &AppConfig) {
    AOT_CFG.with(|c| *c.borrow_mut() = config.clone());
    PINNED.with(|cell| {
        let mut list = cell.borrow_mut();
        for p in list.iter_mut() {
            if config.aot_show_border {
                if let Some(rc) = get_target_bounds(p.target) {
                    render_border(p.border_hwnd, &rc, config);
                    let pad = config.aot_border_thickness.clamp(1, 10);
                    unsafe {
                        let _ = SetWindowPos(
                            p.border_hwnd,
                            HWND_TOPMOST,
                            rc.left - pad,
                            rc.top - pad,
                            (rc.right - rc.left) + pad * 2,
                            (rc.bottom - rc.top) + pad * 2,
                            SWP_NOACTIVATE | SWP_SHOWWINDOW,
                        );
                    }
                    p.last_visible = true;
                }
            } else if p.last_visible {
                p.last_visible = false;
                unsafe {
                    let _ = ShowWindow(p.border_hwnd, SW_HIDE);
                }
            }
        }
    });
}

fn get_target_bounds(hwnd: HWND) -> Option<RECT> {
    unsafe {
        if !IsWindow(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return None;
        }
        let mut ext = RECT::default();
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut ext as *mut _ as *mut _,
            std::mem::size_of::<RECT>() as u32,
        )
        .is_ok()
        {
            return Some(ext);
        }
        let mut rc = RECT::default();
        if GetWindowRect(hwnd, &mut rc).is_ok() {
            return Some(rc);
        }
        None
    }
}

fn render_border(border_hwnd: HWND, rc: &RECT, cfg: &AppConfig) {
    let thick = cfg.aot_border_thickness.clamp(1, 10);
    let pad = thick;
    let w = (rc.right - rc.left) + pad * 2;
    let h = (rc.bottom - rc.top) + pad * 2;
    if w <= 0 || h <= 0 {
        return;
    }
    let Some(mut surf) = AlphaSurface::new(w, h) else { return };
    surf.clear(0);
    let [r, g, b] = if cfg.aot_use_accent {
        crate::theme::windows_system_accent_rgb()
    } else {
        cfg.aot_border_color
    };
    let alpha = ((cfg.aot_border_opacity.clamp(20, 100) as u32 * 255) / 100) as u8;
    surf.draw_rounded_rect_ring(0, 0, w, h, 8 + thick, thick, alpha, r, g, b);
    surf.present(border_hwnd, rc.left - pad, rc.top - pad);
}

pub fn toggle_always_on_top(main_hwnd: HWND) {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() || fg == main_hwnd {
            return;
        }

        let existing_idx = PINNED.with(|cell| {
            cell.borrow().iter().position(|p| p.target == fg)
        });

        if let Some(idx) = existing_idx {
            let _ = SetWindowPos(
                fg,
                HWND_NOTOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            let empty = PINNED.with(|cell| {
                let mut list = cell.borrow_mut();
                let removed = list.remove(idx);
                if removed.opacity < 255 {
                    let _ = SetLayeredWindowAttributes(fg, COLORREF(0), 255, LWA_ALPHA);
                }
                let _ = DestroyWindow(removed.border_hwnd);
                list.is_empty()
            });
            if empty {
                let _ = KillTimer(main_hwnd, TIMER_AOT_SYNC);
            }
            return;
        }

        let _ = SetWindowPos(
            fg,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );

        let class_name = "RustPowerToys_AOTBorder";
        let _ = register_window_class(class_name, Some(aot_border_wnd_proc), IDC_ARROW);
        let wide_class = to_wide(class_name);
        let wide_title = to_wide("AOTBorder");
        let border_hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT,
            PCWSTR(wide_class.as_ptr()),
            PCWSTR(wide_title.as_ptr()),
            WS_POPUP,
            0,
            0,
            100,
            100,
            HWND::default(),
            HMENU::default(),
            None,
            None,
        )
        .unwrap_or_default();

        if border_hwnd.0.is_null() {
            return;
        }

        let cfg = AOT_CFG.with(|c| c.borrow().clone());
        let bounds = get_target_bounds(fg).unwrap_or_default();
        let mut visible = false;
        if cfg.aot_show_border && bounds.right > bounds.left && bounds.bottom > bounds.top {
            render_border(border_hwnd, &bounds, &cfg);
            let pad = cfg.aot_border_thickness.clamp(1, 10);
            let _ = SetWindowPos(
                border_hwnd,
                HWND_TOPMOST,
                bounds.left - pad,
                bounds.top - pad,
                (bounds.right - bounds.left) + pad * 2,
                (bounds.bottom - bounds.top) + pad * 2,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            visible = true;
        }

        let was_empty = PINNED.with(|cell| {
            let mut list = cell.borrow_mut();
            let empty = list.is_empty();
            list.push(PinnedWindow {
                target: fg,
                border_hwnd,
                last_rect: bounds,
                last_visible: visible,
                opacity: 255,
            });
            empty
        });

        if was_empty {
            let _ = SetTimer(main_hwnd, TIMER_AOT_SYNC, 45, None);
        }
    }
}

pub fn adjust_pinned_opacity(delta: i16) {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return;
        }
        PINNED.with(|cell| {
            let mut list = cell.borrow_mut();
            if let Some(p) = list.iter_mut().find(|p| p.target == fg) {
                let next = (p.opacity as i16 + delta).clamp(50, 255) as u8;
                p.opacity = next;
                let ex = GetWindowLongW(fg, GWL_EXSTYLE);
                if (ex & WS_EX_LAYERED.0 as i32) == 0 {
                    let _ = SetWindowLongW(fg, GWL_EXSTYLE, ex | WS_EX_LAYERED.0 as i32);
                }
                let _ = SetLayeredWindowAttributes(fg, COLORREF(0), next, LWA_ALPHA);
            }
        });
    }
}

pub fn handle_aot_timer(main_hwnd: HWND, timer_id: usize) -> bool {
    if timer_id != TIMER_AOT_SYNC {
        return false;
    }
    let cfg = AOT_CFG.with(|c| c.borrow().clone());
    let pad = cfg.aot_border_thickness.clamp(1, 10);
    unsafe {
        let is_empty = PINNED.with(|cell| {
            let mut list = cell.borrow_mut();
            list.retain(|p| {
                if !IsWindow(p.target).as_bool() {
                    let _ = DestroyWindow(p.border_hwnd);
                    false
                } else {
                    true
                }
            });

            for p in list.iter_mut() {
                if !cfg.aot_show_border {
                    if p.last_visible {
                        p.last_visible = false;
                        let _ = ShowWindow(p.border_hwnd, SW_HIDE);
                    }
                    continue;
                }
                match get_target_bounds(p.target) {
                    Some(rc) => {
                        if !p.last_visible || rc != p.last_rect {
                            p.last_rect = rc;
                            p.last_visible = true;
                            render_border(p.border_hwnd, &rc, &cfg);
                            let _ = SetWindowPos(
                                p.border_hwnd,
                                HWND_TOPMOST,
                                rc.left - pad,
                                rc.top - pad,
                                (rc.right - rc.left) + pad * 2,
                                (rc.bottom - rc.top) + pad * 2,
                                SWP_NOACTIVATE | SWP_SHOWWINDOW,
                            );
                        }
                    }
                    None => {
                        if p.last_visible {
                            p.last_visible = false;
                            let _ = ShowWindow(p.border_hwnd, SW_HIDE);
                        }
                    }
                }
            }
            list.is_empty()
        });

        if is_empty {
            let _ = KillTimer(main_hwnd, TIMER_AOT_SYNC);
        }
    }
    true
}

pub fn shutdown_always_on_top() {
    PINNED.with(|cell| {
        for p in cell.borrow_mut().drain(..) {
            unsafe {
                if IsWindow(p.target).as_bool() {
                    let _ = SetWindowPos(
                        p.target,
                        HWND_NOTOPMOST,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                }
                let _ = DestroyWindow(p.border_hwnd);
            }
        }
    });
}

unsafe extern "system" fn aot_border_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

// ============================================================================
// Always on Top Settings UI Window
// ============================================================================

pub fn open_aot_settings(main_hwnd: HWND, config: &AppConfig) {
    AOT_UI.with(|cell| {
        if let Some(mut st) = cell.borrow_mut().take() {
            stop_capture_hook_in_state(&mut st);
            unsafe {
                let _ = DestroyWindow(st.hwnd);
            }
        }
    });

    let class_name = "RustPowerToys_AOTSettings";
    let _ = register_window_class(class_name, Some(aot_ui_wnd_proc), IDC_ARROW);

    let mon = primary_monitor_work_rect();
    let win_x = mon.left + (mon.right - mon.left - AOT_W) / 2;
    let win_y = mon.top + (mon.bottom - mon.top - AOT_H) / 2;

    let wide_class = to_wide(class_name);
    let wide_title = to_wide("Siempre en primer plano");
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            PCWSTR(wide_class.as_ptr()),
            PCWSTR(wide_title.as_ptr()),
            WS_POPUP,
            win_x,
            win_y,
            AOT_W,
            AOT_H,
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

    AOT_UI.with(|cell| {
        *cell.borrow_mut() = Some(AotSettingsState {
            hwnd,
            main_hwnd,
            win_x,
            win_y,
            config: config.clone(),
            capturing_hotkey: false,
            live_mods: 0,
            capture_hook: HHOOK::default(),
            hovered: AotHit::None,
            pressed: AotHit::None,
            close_rect: RECT { left: AOT_W - 44, top: 8, right: AOT_W - 8, bottom: 38 },
            hotkey_rect: RECT { left: AOT_W - 210, top: 96, right: AOT_W - 22, bottom: 126 },
            toggle_rect: RECT { left: AOT_W - 128, top: 148, right: AOT_W - 22, bottom: 178 },
            color_rects: Vec::new(),
            op_minus_rect: RECT { left: AOT_W - 134, top: 256, right: AOT_W - 102, bottom: 284 },
            op_plus_rect: RECT { left: AOT_W - 54, top: 256, right: AOT_W - 22, bottom: 284 },
            thick_minus_rect: RECT { left: AOT_W - 134, top: 308, right: AOT_W - 102, bottom: 336 },
            thick_plus_rect: RECT { left: AOT_W - 54, top: 308, right: AOT_W - 22, bottom: 336 },
            save_rect: RECT { left: AOT_W - 166, top: AOT_H - 52, right: AOT_W - 22, bottom: AOT_H - 18 },
        });
    });

    render_aot_ui();
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

fn render_aot_ui() {
    AOT_UI.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(st) = borrow.as_mut() else { return };
        let Some(mut surf) = AlphaSurface::new(AOT_W, AOT_H) else { return };

        let th = crate::theme::current();
        surf.clear(0);
        surf.fill_rounded_rect(0, 0, AOT_W, AOT_H, 12, 246, th.bg[0], th.bg[1], th.bg[2]);
        surf.fill_rounded_rect(1, 1, AOT_W - 2, 78, 11, 255, th.header_bg[0], th.header_bg[1], th.header_bg[2]);
        surf.fill_rect(1, 66, AOT_W - 2, 14, 255, th.header_bg[0], th.header_bg[1], th.header_bg[2]);
        surf.draw_rounded_rect_outline(0, 0, AOT_W, AOT_H, 12, 165, th.border[0], th.border[1], th.border[2]);

        let font_title = create_ui_font(15, true, false);
        let font_btn = create_ui_font(13, false, true);
        let font_sub = create_ui_font(13, false, false);
        surf.fill_rounded_rect(22, 14, 14, 14, 4, 255, th.accent[0], th.accent[1], th.accent[2]);
        surf.draw_text(
            "Siempre en primer plano (Always on Top)",
            44,
            8,
            340,
            28,
            font_title,
            th.text[0],
            th.text[1],
            th.text[2],
            (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
        );
        let hk_str = format_hotkey(st.config.aot_hotkey_mods, st.config.aot_hotkey_vk);
        surf.draw_text(
            &format!("Anclar/desanclar: {}   |   Opacidad: Ctrl+Shift+ +/-", hk_str),
            22,
            42,
            AOT_W - 44,
            24,
            font_sub,
            th.text_secondary[0],
            th.text_secondary[1],
            th.text_secondary[2],
            (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
        );

        let cr = st.close_rect;
        if st.hovered == AotHit::CloseBtn {
            surf.fill_rounded_rect(cr.left, cr.top, cr.right - cr.left, cr.bottom - cr.top, 6, 255, 196, 43, 43);
        }
        surf.draw_text(
            "✕",
            cr.left,
            cr.top,
            cr.right - cr.left,
            cr.bottom - cr.top,
            font_sub,
            245,
            245,
            245,
            (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
        );

        // Row 0: Editable Activation Hotkey
        surf.fill_rounded_rect(20, 90, AOT_W - 40, 42, 8, 255, th.row_bg[0], th.row_bg[1], th.row_bg[2]);
        surf.draw_text(
            "Acceso directo de activación",
            34,
            90,
            210,
            42,
            font_btn,
            th.text[0],
            th.text[1],
            th.text[2],
            (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
        );
        let hr = st.hotkey_rect;
        let h_hov = st.hovered == AotHit::HotkeyBtn;
        let h_cap = st.capturing_hotkey;
        surf.fill_rounded_rect(
            hr.left,
            hr.top,
            hr.right - hr.left,
            hr.bottom - hr.top,
            7,
            255,
            if h_cap { th.accent_pill_bg[0] } else if h_hov { th.surface_hover[0] } else { th.surface[0] },
            if h_cap { th.accent_pill_bg[1] } else if h_hov { th.surface_hover[1] } else { th.surface[1] },
            if h_cap { th.accent_pill_bg[2] } else if h_hov { th.surface_hover[2] } else { th.surface[2] },
        );
        surf.draw_rounded_rect_outline(
            hr.left,
            hr.top,
            hr.right - hr.left,
            hr.bottom - hr.top,
            7,
            if h_cap || h_hov { 220 } else { 150 },
            if h_cap { th.accent_border[0] } else { th.border[0] },
            if h_cap { th.accent_border[1] } else { th.border[1] },
            if h_cap { th.accent_border[2] } else { th.border[2] },
        );
        let h_txt = if h_cap { format_live_mods(st.live_mods) } else { hk_str };
        surf.draw_text(
            &h_txt,
            hr.left + 6,
            hr.top,
            hr.right - hr.left - 12,
            hr.bottom - hr.top,
            font_btn,
            th.text[0],
            th.text[1],
            th.text[2],
            (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
        );

        // Row 1: Show border toggle
        surf.fill_rounded_rect(20, 142, AOT_W - 40, 42, 8, 255, th.row_bg[0], th.row_bg[1], th.row_bg[2]);
        surf.draw_text(
            "Mostrar borde alrededor de la ventana anclada",
            34,
            142,
            290,
            42,
            font_btn,
            th.text[0],
            th.text[1],
            th.text[2],
            (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
        );
        let tr = st.toggle_rect;
        let on = st.config.aot_show_border;
        let t_hov = st.hovered == AotHit::ToggleBorder;
        surf.fill_rounded_rect(
            tr.left,
            tr.top,
            tr.right - tr.left,
            tr.bottom - tr.top,
            7,
            255,
            if on { if t_hov { th.accent_hover[0] } else { th.accent[0] } } else if t_hov { th.surface_hover[0] } else { th.toggle_off_bg[0] },
            if on { if t_hov { th.accent_hover[1] } else { th.accent[1] } } else if t_hov { th.surface_hover[1] } else { th.toggle_off_bg[1] },
            if on { if t_hov { th.accent_hover[2] } else { th.accent[2] } } else if t_hov { th.surface_hover[2] } else { th.toggle_off_bg[2] },
        );
        let t_fg = if on { th.accent_text_on } else { th.text_secondary };
        surf.draw_text(
            if on { "Activado" } else { "Desactivado" },
            tr.left,
            tr.top,
            tr.right - tr.left,
            tr.bottom - tr.top,
            font_btn,
            t_fg[0],
            t_fg[1],
            t_fg[2],
            (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
        );

        // Row 2: Border color (index 0 = Windows Accent selectable, 1..=6 = fixed presets)
        surf.fill_rounded_rect(20, 194, AOT_W - 40, 48, 8, 255, th.row_bg[0], th.row_bg[1], th.row_bg[2]);
        surf.draw_text(
            "Color del borde",
            34,
            194,
            145,
            48,
            font_btn,
            th.text[0],
            th.text[1],
            th.text[2],
            (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
        );
        st.color_rects.clear();
        // Swatch 0: Acento de Windows seleccionable (siempre lee el color real de Windows)
        {
            let cx = 202;
            let cy = 218;
            let col = crate::theme::windows_system_accent_rgb();
            let w_fg = crate::theme::contrast_text(col);
            let is_sel = st.config.aot_use_accent;
            let is_hov = st.hovered == AotHit::Color(0);
            if is_sel || is_hov {
                surf.fill_circle(cx, cy, 14, if is_sel { 225 } else { 140 }, 240, 240, 245);
                surf.fill_circle(cx, cy, 12, 255, th.row_bg[0], th.row_bg[1], th.row_bg[2]);
            }
            surf.fill_circle(cx, cy, if is_hov { 11 } else { 10 }, 255, col[0], col[1], col[2]);
            surf.draw_text(
                "W",
                cx - 10,
                cy - 10,
                20,
                20,
                font_sub,
                w_fg[0],
                w_fg[1],
                w_fg[2],
                (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
            );
            st.color_rects.push(RECT { left: cx - 14, top: cy - 14, right: cx + 14, bottom: cy + 14 });
        }
        for (i, &col) in COLOR_PRESETS.iter().enumerate() {
            let cx = 236 + (i as i32) * 34;
            let cy = 218;
            let is_sel = !st.config.aot_use_accent && st.config.aot_border_color == col;
            let is_hov = st.hovered == AotHit::Color(i + 1);
            if is_sel || is_hov {
                surf.fill_circle(cx, cy, 14, if is_sel { 225 } else { 140 }, 240, 240, 245);
                surf.fill_circle(cx, cy, 12, 255, th.row_bg[0], th.row_bg[1], th.row_bg[2]);
            }
            surf.fill_circle(cx, cy, if is_hov { 11 } else { 10 }, 255, col[0], col[1], col[2]);
            st.color_rects.push(RECT { left: cx - 14, top: cy - 14, right: cx + 14, bottom: cy + 14 });
        }

        // Row 3: Opacity (%)
        surf.fill_rounded_rect(20, 250, AOT_W - 40, 44, 8, 255, th.row_bg[0], th.row_bg[1], th.row_bg[2]);
        surf.draw_text(
            "Opacidad (%)",
            34,
            250,
            140,
            44,
            font_btn,
            th.text[0],
            th.text[1],
            th.text[2],
            (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
        );
        // Progress bar
        let bar_w = 120;
        let op_fill = (bar_w * st.config.aot_border_opacity as i32) / 100;
        surf.fill_rounded_rect(180, 269, bar_w, 6, 3, 255, th.border[0], th.border[1], th.border[2]);
        let ac = th.accent;
        surf.fill_rounded_rect(180, 269, op_fill.max(6), 6, 3, 255, ac[0], ac[1], ac[2]);

        let draw_step_btn = |surf: &mut AlphaSurface, rc: RECT, txt: &str, hov: bool| {
            surf.fill_rounded_rect(
                rc.left,
                rc.top,
                rc.right - rc.left,
                rc.bottom - rc.top,
                6,
                255,
                if hov { th.surface_hover[0] } else { th.surface[0] },
                if hov { th.surface_hover[1] } else { th.surface[1] },
                if hov { th.surface_hover[2] } else { th.surface[2] },
            );
            surf.draw_text(
                txt,
                rc.left,
                rc.top,
                rc.right - rc.left,
                rc.bottom - rc.top,
                font_btn,
                th.text[0],
                th.text[1],
                th.text[2],
                (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
            );
        };

        draw_step_btn(&mut surf, st.op_minus_rect, "-", st.hovered == AotHit::OpMinus);
        surf.draw_text(
            &format!("{}%", st.config.aot_border_opacity),
            st.op_minus_rect.right,
            256,
            st.op_plus_rect.left - st.op_minus_rect.right,
            28,
            font_btn,
            th.text[0],
            th.text[1],
            th.text[2],
            (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
        );
        draw_step_btn(&mut surf, st.op_plus_rect, "+", st.hovered == AotHit::OpPlus);

        // Row 4: Thickness (px)
        surf.fill_rounded_rect(20, 302, AOT_W - 40, 44, 8, 255, th.row_bg[0], th.row_bg[1], th.row_bg[2]);
        surf.draw_text(
            "Grosor (px)",
            34,
            302,
            140,
            44,
            font_btn,
            th.text[0],
            th.text[1],
            th.text[2],
            (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
        );
        let th_fill = (bar_w * st.config.aot_border_thickness) / 10;
        surf.fill_rounded_rect(180, 321, bar_w, 6, 3, 255, th.border[0], th.border[1], th.border[2]);
        surf.fill_rounded_rect(180, 321, th_fill.max(8), 6, 3, 255, ac[0], ac[1], ac[2]);

        draw_step_btn(&mut surf, st.thick_minus_rect, "-", st.hovered == AotHit::ThickMinus);
        surf.draw_text(
            &format!("{} px", st.config.aot_border_thickness),
            st.thick_minus_rect.right,
            308,
            st.thick_plus_rect.left - st.thick_minus_rect.right,
            28,
            font_btn,
            th.text[0],
            th.text[1],
            th.text[2],
            (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
        );
        draw_step_btn(&mut surf, st.thick_plus_rect, "+", st.hovered == AotHit::ThickPlus);

        // Save button
        let sr = st.save_rect;
        let save_hov = st.hovered == AotHit::SaveBtn;
        surf.fill_rounded_rect(
            sr.left,
            sr.top,
            sr.right - sr.left,
            sr.bottom - sr.top,
            7,
            255,
            if save_hov { th.accent_hover[0] } else { th.accent[0] },
            if save_hov { th.accent_hover[1] } else { th.accent[1] },
            if save_hov { th.accent_hover[2] } else { th.accent[2] },
        );
        surf.draw_text(
            "Guardar y cerrar",
            sr.left,
            sr.top,
            sr.right - sr.left,
            sr.bottom - sr.top,
            font_btn,
            th.accent_text_on[0],
            th.accent_text_on[1],
            th.accent_text_on[2],
            (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
        );

        unsafe {
            let _ = DeleteObject(font_title);
            let _ = DeleteObject(font_btn);
            let _ = DeleteObject(font_sub);
        }

        surf.present(st.hwnd, st.win_x, st.win_y);
    });
}

fn hit_test_aot(st: &AotSettingsState, x: i32, y: i32) -> AotHit {
    let in_rc = |rc: &RECT| x >= rc.left && x <= rc.right && y >= rc.top && y <= rc.bottom;
    if in_rc(&st.close_rect) {
        return AotHit::CloseBtn;
    }
    if in_rc(&st.hotkey_rect) {
        return AotHit::HotkeyBtn;
    }
    if in_rc(&st.toggle_rect) {
        return AotHit::ToggleBorder;
    }
    if in_rc(&st.op_minus_rect) {
        return AotHit::OpMinus;
    }
    if in_rc(&st.op_plus_rect) {
        return AotHit::OpPlus;
    }
    if in_rc(&st.thick_minus_rect) {
        return AotHit::ThickMinus;
    }
    if in_rc(&st.thick_plus_rect) {
        return AotHit::ThickPlus;
    }
    if in_rc(&st.save_rect) {
        return AotHit::SaveBtn;
    }
    for (i, rc) in st.color_rects.iter().enumerate() {
        if in_rc(rc) {
            return AotHit::Color(i);
        }
    }
    AotHit::None
}

unsafe extern "system" fn aot_ui_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let changed = AOT_UI.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return false };
                let hit = hit_test_aot(st, x, y);
                if st.hovered != hit {
                    st.hovered = hit;
                    true
                } else {
                    false
                }
            });
            if changed {
                render_aot_ui();
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let hit = AOT_UI.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return AotHit::None };
                let h = hit_test_aot(st, x, y);
                st.pressed = h;
                h
            });
            if hit == AotHit::None && y <= 44 {
                let _ = ReleaseCapture();
                SendMessageW(hwnd, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(0));
                let mut rc = RECT::default();
                if GetWindowRect(hwnd, &mut rc).is_ok() {
                    AOT_UI.with(|cell| {
                        if let Some(st) = cell.borrow_mut().as_mut() {
                            st.win_x = rc.left;
                            st.win_y = rc.top;
                        }
                    });
                }
                return LRESULT(0);
            }
            render_aot_ui();
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut close_save: Option<(HWND, bool)> = None;

            AOT_UI.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return };
                let hit = hit_test_aot(st, x, y);
                let was = st.pressed;
                st.pressed = AotHit::None;
                if hit != was {
                    return;
                }
                match hit {
                    AotHit::CloseBtn => close_save = Some((st.main_hwnd, false)),
                    AotHit::SaveBtn => {
                        st.config.save();
                        update_aot_config(&st.config);
                        close_save = Some((st.main_hwnd, true));
                    }
                    AotHit::HotkeyBtn => {
                        if st.capturing_hotkey {
                            stop_capture_hook_in_state(st);
                        } else {
                            st.capturing_hotkey = true;
                            st.live_mods = 0;
                            st.capture_hook = unsafe {
                                SetWindowsHookExW(WH_KEYBOARD_LL, Some(aot_capture_kbd_proc), None, 0)
                            }
                            .unwrap_or_default();
                        }
                    }
                    AotHit::ToggleBorder => {
                        st.config.aot_show_border = !st.config.aot_show_border;
                        update_aot_config(&st.config);
                    }
                    AotHit::Color(i) => {
                        if i == 0 {
                            st.config.aot_use_accent = true;
                            update_aot_config(&st.config);
                        } else if let Some(&col) = COLOR_PRESETS.get(i - 1) {
                            st.config.aot_use_accent = false;
                            st.config.aot_border_color = col;
                            update_aot_config(&st.config);
                        }
                    }
                    AotHit::OpMinus => {
                        st.config.aot_border_opacity = st.config.aot_border_opacity.saturating_sub(10).max(20);
                        update_aot_config(&st.config);
                    }
                    AotHit::OpPlus => {
                        st.config.aot_border_opacity = (st.config.aot_border_opacity + 10).min(100);
                        update_aot_config(&st.config);
                    }
                    AotHit::ThickMinus => {
                        st.config.aot_border_thickness = (st.config.aot_border_thickness - 1).max(1);
                        update_aot_config(&st.config);
                    }
                    AotHit::ThickPlus => {
                        st.config.aot_border_thickness = (st.config.aot_border_thickness + 1).min(10);
                        update_aot_config(&st.config);
                    }
                    AotHit::None => {}
                }
            });

            if let Some((main_hwnd, saved)) = close_save {
                AOT_UI.with(|cell| {
                    if let Some(mut st) = cell.borrow_mut().take() {
                        stop_capture_hook_in_state(&mut st);
                        let _ = DestroyWindow(st.hwnd);
                    }
                });
                if saved {
                    let _ = PostMessageW(main_hwnd, WM_AOT_UPDATED, WPARAM(0), LPARAM(0));
                }
            } else {
                render_aot_ui();
            }
            LRESULT(0)
        }
        WM_AOT_CAPTURE_REFRESH => {
            render_aot_ui();
            LRESULT(0)
        }
        WM_AOT_CAPTURE_STOP => {
            AOT_UI.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    stop_capture_hook_in_state(st);
                }
            });
            render_aot_ui();
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                AOT_UI.with(|cell| {
                    if let Some(mut st) = cell.borrow_mut().take() {
                        stop_capture_hook_in_state(&mut st);
                        let _ = DestroyWindow(st.hwnd);
                    }
                });
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
