use std::cell::RefCell;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetMonitorInfoW, MonitorFromPoint, DT_CENTER, DT_LEFT, DT_SINGLELINE,
    DT_VCENTER, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, VK_BACK, VK_CAPITAL, VK_CONTROL, VK_DELETE, VK_END,
    VK_ESCAPE, VK_HOME, VK_LEFT, VK_NUMLOCK, VK_RETURN, VK_RIGHT, VK_SCROLL,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetWindowRect, KillTimer,
    LoadCursorW, PostMessageW, SendMessageW, SetCursor, SetForegroundWindow, SetTimer, ShowWindow,
    HMENU, HTCAPTION, IDC_ARROW, IDC_HAND, SW_HIDE, SW_SHOW, SW_SHOWNA, WM_APP, WM_CHAR,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCLBUTTONDOWN, WM_SETCURSOR,
    WM_TIMER, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    WS_POPUP,
};

use crate::config::{AppConfig, CapsLockConfig};
use crate::win_utils::{
    create_ui_font, primary_monitor_work_rect, register_window_class, to_wide, AlphaSurface,
};

pub const WM_CAPS_UPDATED: u32 = WM_APP + 60;
const TIMER_CAPS_POLL: usize = 501;
const TIMER_CAPS_HIDE: usize = 502;
const TIMER_CAPS_FADE: usize = 503;
const TIMER_CAPS_SAVED: usize = 504;

const SET_W: i32 = 600;
const SET_H: i32 = 556;

const SLIDER_X: i32 = 342;
const SLIDER_W: i32 = 186;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FadePhase {
    Hidden,
    FadingIn,
    Showing,
    FadingOut,
}

struct CapsRuntime {
    main_hwnd: HWND,
    osd_hwnd: HWND,
    cfg: CapsLockConfig,
    last_caps: bool,
    last_num: bool,
    last_scroll: bool,
    osd_visible: bool,
    osd_persistent: bool,
    osd_text: String,
    osd_is_on: bool,
    cached_surf: Option<AlphaSurface>,
    osd_pos: (i32, i32),
    fade_phase: FadePhase,
    fade_alpha: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CapsTab {
    General,
    Appearance,
    Texts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CapsHit {
    None,
    CloseBtn,
    Tab(usize),
    ToggleEnabled,
    ToggleFade,
    ToggleNotifyCaps,
    ToggleNotifyNum,
    ToggleNotifyScroll,
    PersistCapsOff,
    PersistCapsOn,
    PersistNumOff,
    PersistNumOn,
    PersistScrollOff,
    PersistScrollOn,
    TestOnBtn,
    TestOffBtn,
    DurMinus,
    DurPlus,
    OpMinus,
    OpPlus,
    ThickMinus,
    ThickPlus,
    WidthMinus,
    WidthPlus,
    HeightMinus,
    HeightPlus,
    FontMinus,
    FontPlus,
    Pos(u8),
    ColorSlot(usize),   // 0=bg_on, 1=bg_off, 2=text_on, 3=text_off, 4=border_on, 5=border_off
    RgbSlider(usize),   // 0=R, 1=G, 2=B
    TextField(usize),   // 0..=5
    SaveBtn,
}

struct CapsSettingsState {
    hwnd: HWND,
    main_hwnd: HWND,
    win_x: i32,
    win_y: i32,
    tab: CapsTab,
    cfg: CapsLockConfig,
    active_color_slot: usize,
    dragging_slider: Option<usize>,
    editing_text: Option<usize>,
    text_cursor: usize,
    text_select_all: bool,
    hovered: CapsHit,
    pressed: CapsHit,
    saved_ticks: i32,
}

thread_local! {
    static CAPS_RT: RefCell<Option<CapsRuntime>> = const { RefCell::new(None) };
    static CAPS_UI: RefCell<Option<CapsSettingsState>> = const { RefCell::new(None) };
}

fn key_toggled(vk: u16) -> bool {
    unsafe { (GetKeyState(vk as i32) & 1) != 0 }
}

fn monitor_work_at_cursor() -> RECT {
    unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let hm = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hm, &mut mi).as_bool() {
            return mi.rcWork;
        }
    }
    primary_monitor_work_rect()
}

pub fn osd_origin_for_pos(work: &RECT, pos: u8, w: i32, h: i32) -> (i32, i32) {
    let margin = 26;
    let col = pos % 3;
    let row = (pos / 3).min(2);
    let x = match col {
        0 => work.left + margin,
        1 => work.left + ((work.right - work.left) - w) / 2,
        _ => work.right - w - margin,
    };
    let y = match row {
        0 => work.top + margin,
        1 => work.top + ((work.bottom - work.top) - h) / 2,
        _ => work.bottom - h - margin,
    };
    (x, y)
}

fn get_color_slot(cfg: &CapsLockConfig, slot: usize) -> [u8; 3] {
    match slot {
        0 => cfg.bg_on,
        1 => cfg.bg_off,
        2 => cfg.text_on,
        3 => cfg.text_off,
        4 => cfg.border_on,
        _ => cfg.border_off,
    }
}

fn set_color_slot(cfg: &mut CapsLockConfig, slot: usize, col: [u8; 3]) {
    match slot {
        0 => cfg.bg_on = col,
        1 => cfg.bg_off = col,
        2 => cfg.text_on = col,
        3 => cfg.text_off = col,
        4 => cfg.border_on = col,
        _ => cfg.border_off = col,
    }
}

fn get_text_slot_mut(cfg: &mut CapsLockConfig, slot: usize) -> &mut String {
    match slot {
        0 => &mut cfg.text_caps_on,
        1 => &mut cfg.text_caps_off,
        2 => &mut cfg.text_num_on,
        3 => &mut cfg.text_num_off,
        4 => &mut cfg.text_scroll_on,
        _ => &mut cfg.text_scroll_off,
    }
}

pub fn init_caps_indicator(main_hwnd: HWND, config: &AppConfig) {
    let cls = "RustPowerToys_CapsOSD";
    let _ = register_window_class(cls, Some(osd_wnd_proc), IDC_ARROW);
    let wc = to_wide(cls);
    let wt = to_wide("CapsOSD");
    let osd_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE,
            PCWSTR(wc.as_ptr()),
            PCWSTR(wt.as_ptr()),
            WS_POPUP,
            0,
            0,
            config.caps_indicator.osd_width.clamp(160, 720),
            config.caps_indicator.osd_height.clamp(40, 200),
            HWND::default(),
            HMENU::default(),
            None,
            None,
        )
        .unwrap_or_default()
    };

    CAPS_RT.with(|c| {
        *c.borrow_mut() = Some(CapsRuntime {
            main_hwnd,
            osd_hwnd,
            cfg: config.caps_indicator.clone(),
            last_caps: key_toggled(VK_CAPITAL.0),
            last_num: key_toggled(VK_NUMLOCK.0),
            last_scroll: key_toggled(VK_SCROLL.0),
            osd_visible: false,
            osd_persistent: false,
            osd_text: String::new(),
            osd_is_on: false,
            cached_surf: None,
            osd_pos: (0, 0),
            fade_phase: FadePhase::Hidden,
            fade_alpha: 0.0,
        });
    });

    unsafe {
        let _ = SetTimer(main_hwnd, TIMER_CAPS_POLL, 45, None);
    }
    check_persistent_overlay();
}

pub fn update_caps_config(config: &AppConfig) {
    CAPS_RT.with(|c| {
        if let Some(rt) = c.borrow_mut().as_mut() {
            rt.cfg = config.caps_indicator.clone();
        }
    });
    check_persistent_overlay();
}

pub fn shutdown_caps_indicator() {
    CAPS_UI.with(|c| {
        if let Some(st) = c.borrow_mut().take() {
            unsafe {
                let _ = KillTimer(st.hwnd, TIMER_CAPS_SAVED);
                let _ = DestroyWindow(st.hwnd);
            }
        }
    });
    CAPS_RT.with(|c| {
        if let Some(rt) = c.borrow_mut().take() {
            unsafe {
                let _ = KillTimer(rt.main_hwnd, TIMER_CAPS_POLL);
                let _ = KillTimer(rt.main_hwnd, TIMER_CAPS_HIDE);
                let _ = KillTimer(rt.main_hwnd, TIMER_CAPS_FADE);
                if !rt.osd_hwnd.0.is_null() {
                    let _ = DestroyWindow(rt.osd_hwnd);
                }
            }
        }
    });
}

fn should_persist(cfg: &CapsLockConfig, caps: bool, num: bool, scroll: bool) -> Option<(String, bool)> {
    if !cfg.enabled {
        return None;
    }
    if caps && cfg.persist_caps_on {
        return Some((cfg.text_caps_on.clone(), true));
    }
    if !caps && cfg.persist_caps_off {
        return Some((cfg.text_caps_off.clone(), false));
    }
    if num && cfg.persist_num_on {
        return Some((cfg.text_num_on.clone(), true));
    }
    if !num && cfg.persist_num_off {
        return Some((cfg.text_num_off.clone(), false));
    }
    if scroll && cfg.persist_scroll_on {
        return Some((cfg.text_scroll_on.clone(), true));
    }
    if !scroll && cfg.persist_scroll_off {
        return Some((cfg.text_scroll_off.clone(), false));
    }
    None
}

fn begin_fade_out(rt: &mut CapsRuntime, main_hwnd: HWND) {
    if rt.cfg.fade_enabled && rt.cached_surf.is_some() && rt.osd_visible {
        rt.fade_phase = FadePhase::FadingOut;
        unsafe {
            let _ = SetTimer(main_hwnd, TIMER_CAPS_FADE, 16, None);
        }
    } else {
        rt.fade_phase = FadePhase::Hidden;
        rt.fade_alpha = 0.0;
        rt.osd_visible = false;
        unsafe {
            let _ = KillTimer(main_hwnd, TIMER_CAPS_FADE);
            let _ = ShowWindow(rt.osd_hwnd, SW_HIDE);
        }
    }
}

fn check_persistent_overlay() {
    let info = CAPS_RT.with(|c| {
        let mut b = c.borrow_mut();
        let rt = b.as_mut()?;
        let caps = key_toggled(VK_CAPITAL.0);
        let num = key_toggled(VK_NUMLOCK.0);
        let scroll = key_toggled(VK_SCROLL.0);
        if let Some((txt, is_on)) = should_persist(&rt.cfg, caps, num, scroll) {
            rt.osd_persistent = true;
            Some((rt.main_hwnd, txt, is_on, true))
        } else {
            let was_persist = rt.osd_persistent;
            rt.osd_persistent = false;
            if was_persist && rt.osd_visible {
                begin_fade_out(rt, rt.main_hwnd);
            }
            None
        }
    });
    if let Some((main_hwnd, txt, is_on, persist)) = info {
        show_osd(&txt, is_on, persist, main_hwnd);
    }
}

fn build_osd_surface(cfg: &CapsLockConfig, text: &str, is_on: bool) -> Option<AlphaSurface> {
    let ow = cfg.osd_width.clamp(160, 720);
    let oh = cfg.osd_height.clamp(40, 200);
    let fsize = cfg.font_size.clamp(12, 48);
    let alpha = ((cfg.opacity.clamp(20, 100) as u16 * 255) / 100) as u8;
    let bg = if is_on { cfg.bg_on } else { cfg.bg_off };
    let fg = if is_on { cfg.text_on } else { cfg.text_off };
    let bd = if is_on { cfg.border_on } else { cfg.border_off };
    let thick = cfg.border_thickness.clamp(0, 8);

    let mut surf = AlphaSurface::new(ow, oh)?;
    surf.clear(0);
    if thick > 0 {
        surf.fill_rounded_rect(0, 0, ow, oh, 6, alpha, bd[0], bd[1], bd[2]);
        surf.fill_rounded_rect(thick, thick, ow - thick * 2, oh - thick * 2, 4, alpha, bg[0], bg[1], bg[2]);
    } else {
        surf.fill_rounded_rect(0, 0, ow, oh, 6, alpha, bg[0], bg[1], bg[2]);
    }

    let font = create_ui_font(fsize, false, true);
    surf.draw_text(
        text,
        thick + 8,
        thick,
        ow - (thick + 8) * 2,
        oh - thick * 2,
        font,
        fg[0],
        fg[1],
        fg[2],
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
    );
    unsafe { let _ = DeleteObject(font); }
    Some(surf)
}

fn show_osd(text: &str, is_on: bool, persistent: bool, main_hwnd: HWND) {
    let work = monitor_work_at_cursor();
    CAPS_RT.with(|c| {
        let mut b = c.borrow_mut();
        let Some(rt) = b.as_mut() else { return };
        if rt.osd_hwnd.0.is_null() {
            return;
        }
        let ow = rt.cfg.osd_width.clamp(160, 720);
        let oh = rt.cfg.osd_height.clamp(40, 200);
        let Some(surf) = build_osd_surface(&rt.cfg, text, is_on) else { return };
        let (ox, oy) = osd_origin_for_pos(&work, rt.cfg.position, ow, oh);
        rt.osd_pos = (ox, oy);
        rt.osd_persistent = persistent;
        rt.osd_visible = true;
        rt.osd_text = text.to_string();
        rt.osd_is_on = is_on;

        let start_alpha = if rt.cfg.fade_enabled { 0.08_f32 } else { 1.0_f32 };
        rt.fade_alpha = start_alpha;
        surf.present_alpha(rt.osd_hwnd, ox, oy, (start_alpha * 255.0).round() as u8);
        rt.cached_surf = Some(surf);

        unsafe {
            let _ = ShowWindow(rt.osd_hwnd, SW_SHOWNA);
            let _ = KillTimer(main_hwnd, TIMER_CAPS_HIDE);
            let _ = KillTimer(main_hwnd, TIMER_CAPS_FADE);
            if rt.cfg.fade_enabled {
                rt.fade_phase = FadePhase::FadingIn;
                let _ = SetTimer(main_hwnd, TIMER_CAPS_FADE, 16, None);
            } else {
                rt.fade_phase = FadePhase::Showing;
            }
            if !persistent {
                let dur = rt.cfg.duration_ms.clamp(200, 3000);
                let _ = SetTimer(main_hwnd, TIMER_CAPS_HIDE, dur, None);
            }
        }
    });
}

pub fn handle_caps_timer(main_hwnd: HWND, timer_id: usize) -> bool {
    if timer_id == TIMER_CAPS_POLL {
        let notify = CAPS_RT.with(|c| {
            let mut b = c.borrow_mut();
            let rt = b.as_mut()?;
            let caps = key_toggled(VK_CAPITAL.0);
            let num = key_toggled(VK_NUMLOCK.0);
            let scroll = key_toggled(VK_SCROLL.0);

            let mut msg: Option<(String, bool, bool)> = None;
            let mut key_changed = false;
            if caps != rt.last_caps {
                rt.last_caps = caps;
                key_changed = true;
                if rt.cfg.enabled && rt.cfg.notify_caps {
                    let t = if caps { rt.cfg.text_caps_on.clone() } else { rt.cfg.text_caps_off.clone() };
                    let p = (caps && rt.cfg.persist_caps_on) || (!caps && rt.cfg.persist_caps_off);
                    msg = Some((t, caps, p));
                }
            } else if num != rt.last_num {
                rt.last_num = num;
                key_changed = true;
                if rt.cfg.enabled && rt.cfg.notify_num {
                    let t = if num { rt.cfg.text_num_on.clone() } else { rt.cfg.text_num_off.clone() };
                    let p = (num && rt.cfg.persist_num_on) || (!num && rt.cfg.persist_num_off);
                    msg = Some((t, num, p));
                }
            } else if scroll != rt.last_scroll {
                rt.last_scroll = scroll;
                key_changed = true;
                if rt.cfg.enabled && rt.cfg.notify_scroll {
                    let t = if scroll { rt.cfg.text_scroll_on.clone() } else { rt.cfg.text_scroll_off.clone() };
                    let p = (scroll && rt.cfg.persist_scroll_on) || (!scroll && rt.cfg.persist_scroll_off);
                    msg = Some((t, scroll, p));
                }
            }
            if msg.is_none() && key_changed {
                if let Some((ptxt, pon)) = should_persist(&rt.cfg, caps, num, scroll) {
                    if !rt.osd_visible || rt.osd_text != ptxt || rt.osd_is_on != pon {
                        msg = Some((ptxt, pon, true));
                    }
                } else if rt.osd_persistent && rt.osd_visible {
                    rt.osd_persistent = false;
                    begin_fade_out(rt, main_hwnd);
                }
            }
            msg
        });

        if let Some((txt, is_on, is_persist)) = notify {
            show_osd(&txt, is_on, is_persist, main_hwnd);
        }
        return true;
    }

    if timer_id == TIMER_CAPS_HIDE {
        unsafe { let _ = KillTimer(main_hwnd, TIMER_CAPS_HIDE); }
        let restore_persist = CAPS_RT.with(|c| {
            let mut b = c.borrow_mut();
            let Some(rt) = b.as_mut() else { return None };
            let caps = key_toggled(VK_CAPITAL.0);
            let num = key_toggled(VK_NUMLOCK.0);
            let scroll = key_toggled(VK_SCROLL.0);
            if let Some((txt, is_on)) = should_persist(&rt.cfg, caps, num, scroll) {
                rt.osd_persistent = true;
                if rt.osd_visible && rt.osd_text == txt && rt.osd_is_on == is_on {
                    return None;
                }
                return Some((txt, is_on));
            }
            begin_fade_out(rt, main_hwnd);
            None
        });
        if let Some((txt, is_on)) = restore_persist {
            show_osd(&txt, is_on, true, main_hwnd);
        }
        return true;
    }

    if timer_id == TIMER_CAPS_FADE {
        let stop_timer = CAPS_RT.with(|c| {
            let mut b = c.borrow_mut();
            let Some(rt) = b.as_mut() else { return true };
            match rt.fade_phase {
                FadePhase::FadingIn => {
                    rt.fade_alpha = (rt.fade_alpha + 0.14).min(1.0);
                    if let Some(surf) = rt.cached_surf.as_ref() {
                        surf.present_alpha(rt.osd_hwnd, rt.osd_pos.0, rt.osd_pos.1, (rt.fade_alpha * 255.0).round() as u8);
                    }
                    if rt.fade_alpha >= 1.0 {
                        rt.fade_phase = FadePhase::Showing;
                        return true;
                    }
                    false
                }
                FadePhase::FadingOut => {
                    rt.fade_alpha = (rt.fade_alpha - 0.10).max(0.0);
                    if rt.fade_alpha <= 0.01 {
                        rt.fade_phase = FadePhase::Hidden;
                        rt.osd_visible = false;
                        rt.fade_alpha = 0.0;
                        unsafe { let _ = ShowWindow(rt.osd_hwnd, SW_HIDE); }
                        return true;
                    }
                    if let Some(surf) = rt.cached_surf.as_ref() {
                        surf.present_alpha(rt.osd_hwnd, rt.osd_pos.0, rt.osd_pos.1, (rt.fade_alpha * 255.0).round() as u8);
                    }
                    false
                }
                _ => true,
            }
        });
        if stop_timer {
            unsafe { let _ = KillTimer(main_hwnd, TIMER_CAPS_FADE); }
        }
        return true;
    }

    false
}

unsafe extern "system" fn osd_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

// ============================================================================
// Fluent UI Settings Window
// ============================================================================

pub fn open_caps_settings(main_hwnd: HWND, config: &AppConfig) {
    CAPS_UI.with(|c| {
        if let Some(old) = c.borrow_mut().take() {
            unsafe {
                let _ = KillTimer(old.hwnd, TIMER_CAPS_SAVED);
                let _ = DestroyWindow(old.hwnd);
            }
        }
    });

    let cls = "RustPowerToys_CapsSettings";
    let _ = register_window_class(cls, Some(settings_wnd_proc), IDC_ARROW);
    let work = monitor_work_at_cursor();
    let win_x = work.left + ((work.right - work.left) - SET_W) / 2;
    let win_y = work.top + ((work.bottom - work.top) - SET_H) / 2;

    let wc = to_wide(cls);
    let wt = to_wide("CapsLock Indicator");
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            PCWSTR(wc.as_ptr()),
            PCWSTR(wt.as_ptr()),
            WS_POPUP,
            win_x,
            win_y,
            SET_W,
            SET_H,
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

    CAPS_UI.with(|c| {
        *c.borrow_mut() = Some(CapsSettingsState {
            hwnd,
            main_hwnd,
            win_x,
            win_y,
            tab: CapsTab::General,
            cfg: config.caps_indicator.clone(),
            active_color_slot: 0,
            dragging_slider: None,
            editing_text: None,
            text_cursor: 0,
            text_select_all: false,
            hovered: CapsHit::None,
            pressed: CapsHit::None,
            saved_ticks: 0,
        });
    });

    render_settings();
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

fn draw_checkbox(
    surf: &mut AlphaSurface,
    x: i32,
    y: i32,
    label: &str,
    checked: bool,
    hov: bool,
    font: windows::Win32::Graphics::Gdi::HFONT,
) {
    let t = crate::theme::current();
    let ac = t.accent;
    let bg = if checked { (ac[0], ac[1], ac[2]) } else if hov { (t.surface_hover[0], t.surface_hover[1], t.surface_hover[2]) } else { (t.surface[0], t.surface[1], t.surface[2]) };
    surf.fill_rounded_rect(x, y + 4, 18, 18, 4, 255, bg.0, bg.1, bg.2);
    if !checked {
        surf.draw_rounded_rect_outline(x, y + 4, 18, 18, 4, 140, t.toggle_off_border[0], t.toggle_off_border[1], t.toggle_off_border[2]);
    } else {
        surf.draw_text("✓", x, y + 4, 18, 18, font, t.accent_text_on[0], t.accent_text_on[1], t.accent_text_on[2], (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);
    }
    if !label.is_empty() {
        surf.draw_text(label, x + 26, y, 250, 26, font, t.text[0], t.text[1], t.text[2], (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);
    }
}

fn render_settings() {
    CAPS_UI.with(|c| {
        let b = c.borrow();
        let Some(st) = b.as_ref() else { return };
        let Some(mut surf) = AlphaSurface::new(SET_W, SET_H) else { return };

        let font_title = create_ui_font(18, true, false);
        let font_btn = create_ui_font(14, false, true);
        let font_sub = create_ui_font(13, false, false);
        let font_prev = create_ui_font(st.cfg.font_size.clamp(12, 26), false, true);

        let t = crate::theme::current();
        surf.clear(0);
        surf.fill_rounded_rect(0, 0, SET_W, SET_H, 12, 248, t.bg[0], t.bg[1], t.bg[2]);
        surf.draw_rounded_rect_outline(0, 0, SET_W, SET_H, 12, 165, t.border[0], t.border[1], t.border[2]);

        // Header (icono con color propio de la app)
        surf.fill_rounded_rect(20, 16, 14, 14, 4, 255, 40, 180, 99);
        surf.draw_text("CapsLock Indicator", 42, 10, 260, 28, font_title, t.text[0], t.text[1], t.text[2], (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);

        if st.hovered == CapsHit::CloseBtn {
            surf.fill_rounded_rect(SET_W - 44, 10, 34, 28, 6, 255, 196, 43, 43);
        }
        surf.draw_text("✕", SET_W - 44, 10, 34, 28, font_sub, 245, 245, 248, (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);

        // 3 Tabs
        for (i, label) in ["General", "Apariencia", "Textos"].iter().enumerate() {
            let tx = 20 + i as i32 * 130;
            let active = (i == 0 && st.tab == CapsTab::General)
                || (i == 1 && st.tab == CapsTab::Appearance)
                || (i == 2 && st.tab == CapsTab::Texts);
            let hov = st.hovered == CapsHit::Tab(i);
            let ac = t.accent;
            let (r, g, b_c) = if active { (ac[0], ac[1], ac[2]) } else if hov { (t.surface_hover[0], t.surface_hover[1], t.surface_hover[2]) } else { (t.surface[0], t.surface[1], t.surface[2]) };
            surf.fill_rounded_rect(tx, 52, 120, 32, 7, 255, r, g, b_c);
            let tf = if active { t.accent_text_on } else { t.text };
            surf.draw_text(label, tx, 52, 120, 32, font_btn, tf[0], tf[1], tf[2], (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);
        }

        // Global enable switch
        surf.draw_text("Activo:", SET_W - 140, 52, 54, 32, font_sub, 200, 205, 216, (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);
        let on = st.cfg.enabled;
        let ac_sw = t.accent;
        surf.fill_rounded_rect(SET_W - 82, 57, 48, 22, 11, 255, if on { ac_sw[0] } else { t.toggle_off_bg[0] }, if on { ac_sw[1] } else { t.toggle_off_bg[1] }, if on { ac_sw[2] } else { t.toggle_off_bg[2] });
        surf.fill_circle(if on { SET_W - 46 } else { SET_W - 70 }, 68, 8, 255, 248, 248, 252);

        match st.tab {
            CapsTab::General => {
                // Card 1: Notify on change
                surf.fill_rounded_rect(20, 100, SET_W - 40, 134, 8, 255, t.row_bg[0], t.row_bg[1], t.row_bg[2]);
                surf.draw_text("Mostrar notificaciones cuando cambie...", 36, 110, 340, 22, font_btn, t.accent[0], t.accent[1], t.accent[2], (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);
                draw_checkbox(&mut surf, 36, 140, "Mayúsculas (Caps Lock)", st.cfg.notify_caps, st.hovered == CapsHit::ToggleNotifyCaps, font_sub);
                draw_checkbox(&mut surf, 36, 170, "Números (Num Lock)", st.cfg.notify_num, st.hovered == CapsHit::ToggleNotifyNum, font_sub);
                draw_checkbox(&mut surf, 36, 200, "Bloq. Despl (Scroll Lock)", st.cfg.notify_scroll, st.hovered == CapsHit::ToggleNotifyScroll, font_sub);

                // Card 2: Persistent overlay
                surf.fill_rounded_rect(20, 246, SET_W - 40, 130, 8, 255, t.row_bg[0], t.row_bg[1], t.row_bg[2]);
                surf.draw_text("Mostrar superposición persistente cuando...", 36, 256, 360, 22, font_btn, t.accent[0], t.accent[1], t.accent[2], (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);
                surf.draw_text("Mayúsculas (Caps Lock):", 36, 288, 196, 24, font_sub, t.text_secondary[0], t.text_secondary[1], t.text_secondary[2], (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);
                draw_checkbox(&mut surf, 256, 286, "Off", st.cfg.persist_caps_off, st.hovered == CapsHit::PersistCapsOff, font_sub);
                draw_checkbox(&mut surf, 346, 286, "On", st.cfg.persist_caps_on, st.hovered == CapsHit::PersistCapsOn, font_sub);

                surf.draw_text("Números (Num Lock):", 36, 316, 196, 24, font_sub, t.text_secondary[0], t.text_secondary[1], t.text_secondary[2], (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);
                draw_checkbox(&mut surf, 256, 314, "Off", st.cfg.persist_num_off, st.hovered == CapsHit::PersistNumOff, font_sub);
                draw_checkbox(&mut surf, 346, 314, "On", st.cfg.persist_num_on, st.hovered == CapsHit::PersistNumOn, font_sub);

                surf.draw_text("Bloq. Despl (Scroll Lock):", 36, 344, 196, 24, font_sub, t.text_secondary[0], t.text_secondary[1], t.text_secondary[2], (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);
                draw_checkbox(&mut surf, 256, 342, "Off", st.cfg.persist_scroll_off, st.hovered == CapsHit::PersistScrollOff, font_sub);
                draw_checkbox(&mut surf, 346, 342, "On", st.cfg.persist_scroll_on, st.hovered == CapsHit::PersistScrollOn, font_sub);

                // Card 3: Fade animation toggle
                surf.fill_rounded_rect(20, 388, SET_W - 40, 44, 8, 255, t.row_bg[0], t.row_bg[1], t.row_bg[2]);
                draw_checkbox(&mut surf, 36, 397, "Efecto Fade-in / Fade-out al entrar y salir", st.cfg.fade_enabled, st.hovered == CapsHit::ToggleFade, font_btn);

                // Test buttons
                let draw_test = |surf: &mut AlphaSurface, x: i32, lbl: &str, hov: bool, bg: [u8; 3]| {
                    let r = if hov { bg[0].saturating_add(18) } else { bg[0] };
                    let g = if hov { bg[1].saturating_add(18) } else { bg[1] };
                    let bc = if hov { bg[2].saturating_add(18) } else { bg[2] };
                    surf.fill_rounded_rect(x, 444, 270, 36, 7, 255, r, g, bc);
                    surf.draw_text(lbl, x, 444, 270, 36, font_btn, 255, 255, 255, (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);
                };
                draw_test(&mut surf, 20, "Probar Activado", st.hovered == CapsHit::TestOnBtn, [33, 138, 33]);
                draw_test(&mut surf, 310, "Probar Desactivado", st.hovered == CapsHit::TestOffBtn, [68, 52, 56]);
            }
            CapsTab::Appearance => {
                // Left column: 6 steppers + 3x3 grid
                surf.fill_rounded_rect(20, 100, 266, 232, 8, 255, t.row_bg[0], t.row_bg[1], t.row_bg[2]);
                let draw_stepper = |surf: &mut AlphaSurface, y: i32, lbl: &str, val: &str, hm: bool, hp: bool| {
                    surf.draw_text(lbl, 34, y, 96, 28, font_sub, 220, 224, 232, (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);
                    surf.fill_rounded_rect(136, y + 1, 26, 26, 5, 255, if hm { 72 } else { 54 }, if hm { 72 } else { 54 }, if hm { 84 } else { 64 });
                    surf.draw_text("-", 136, y + 1, 26, 26, font_btn, t.text[0], t.text[1], t.text[2], (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);
                    surf.draw_text(val, 162, y, 74, 28, font_sub, t.text[0], t.text[1], t.text[2], (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);
                    surf.fill_rounded_rect(238, y + 1, 26, 26, 5, 255, if hp { 72 } else { 54 }, if hp { 72 } else { 54 }, if hp { 84 } else { 64 });
                    surf.draw_text("+", 238, y + 1, 26, 26, font_btn, t.text[0], t.text[1], t.text[2], (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);
                };
                draw_stepper(&mut surf, 112, "Duración", &format!("{} ms", st.cfg.duration_ms), st.hovered == CapsHit::DurMinus, st.hovered == CapsHit::DurPlus);
                draw_stepper(&mut surf, 148, "Opacidad", &format!("{}%", st.cfg.opacity), st.hovered == CapsHit::OpMinus, st.hovered == CapsHit::OpPlus);
                draw_stepper(&mut surf, 184, "Borde", &format!("{} px", st.cfg.border_thickness), st.hovered == CapsHit::ThickMinus, st.hovered == CapsHit::ThickPlus);
                draw_stepper(&mut surf, 220, "Ancho", &format!("{} px", st.cfg.osd_width), st.hovered == CapsHit::WidthMinus, st.hovered == CapsHit::WidthPlus);
                draw_stepper(&mut surf, 256, "Alto", &format!("{} px", st.cfg.osd_height), st.hovered == CapsHit::HeightMinus, st.hovered == CapsHit::HeightPlus);
                draw_stepper(&mut surf, 292, "Texto", &format!("{} px", st.cfg.font_size), st.hovered == CapsHit::FontMinus, st.hovered == CapsHit::FontPlus);

                // 3x3 position grid
                surf.fill_rounded_rect(20, 344, 266, 138, 8, 255, t.row_bg[0], t.row_bg[1], t.row_bg[2]);
                surf.draw_text("Posición en pantalla", 34, 352, 220, 22, font_btn, t.accent[0], t.accent[1], t.accent[2], (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);
                for pos in 0u8..9u8 {
                    let col = (pos % 3) as i32;
                    let row = (pos / 3) as i32;
                    let px = 38 + col * 78;
                    let py = 380 + row * 32;
                    let is_sel = st.cfg.position == pos;
                    let is_h = st.hovered == CapsHit::Pos(pos);
                    let ac_p = crate::theme::current();
                    let (r, g, bc) = if is_sel { (ac_p.accent[0], ac_p.accent[1], ac_p.accent[2]) } else if is_h { (66, 70, 82) } else { (52, 54, 62) };
                    surf.fill_rounded_rect(px, py, 70, 24, 5, 255, r, g, bc);
                    surf.draw_rounded_rect_outline(px, py, 70, 24, 5, if is_sel { 220 } else { 90 }, if is_sel { ac_p.accent_border[0] } else { 110 }, if is_sel { ac_p.accent_border[1] } else { 115 }, if is_sel { ac_p.accent_border[2] } else { 125 });
                }

                // Right column: 6 selectable color slots + RGB Picker + live preview
                surf.fill_rounded_rect(300, 100, 280, 152, 8, 255, t.row_bg[0], t.row_bg[1], t.row_bg[2]);
                surf.draw_text("Selecciona un color para editar (RGB)", 314, 108, 252, 22, font_btn, t.accent[0], t.accent[1], t.accent[2], (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);
                let slot_labels = [
                    ("Fondo ON", st.cfg.bg_on),
                    ("Fondo OFF", st.cfg.bg_off),
                    ("Texto ON", st.cfg.text_on),
                    ("Texto OFF", st.cfg.text_off),
                    ("Borde ON", st.cfg.border_on),
                    ("Borde OFF", st.cfg.border_off),
                ];
                for (i, (lbl, col)) in slot_labels.iter().enumerate() {
                    let cx = 312 + (i % 2) as i32 * 130;
                    let cy = 136 + (i / 2) as i32 * 36;
                    let is_sel = st.active_color_slot == i;
                    let hov = st.hovered == CapsHit::ColorSlot(i);
                    surf.fill_rounded_rect(cx, cy, 124, 30, 5, 255, if is_sel { 52 } else if hov { 62 } else { 50 }, if is_sel { 68 } else if hov { 64 } else { 52 }, if is_sel { 92 } else if hov { 76 } else { 60 });
                    surf.draw_rounded_rect_outline(cx, cy, 124, 30, 5, if is_sel { 235 } else { 80 }, if is_sel { 0 } else { 110 }, if is_sel { 145 } else { 115 }, if is_sel { 255 } else { 125 });
                    surf.fill_rounded_rect(cx + 6, cy + 6, 22, 18, 3, 255, col[0], col[1], col[2]);
                    surf.draw_rounded_rect_outline(cx + 6, cy + 6, 22, 18, 3, 180, 230, 230, 235);
                    surf.draw_text(lbl, cx + 34, cy, 86, 30, font_sub, t.text[0], t.text[1], t.text[2], (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);
                }

                // Embedded RGB Slider Picker
                let active_col = get_color_slot(&st.cfg, st.active_color_slot);
                surf.fill_rounded_rect(300, 262, 280, 146, 8, 255, t.row_bg[0], t.row_bg[1], t.row_bg[2]);
                surf.fill_rounded_rect(314, 272, 26, 22, 4, 255, active_col[0], active_col[1], active_col[2]);
                surf.draw_rounded_rect_outline(314, 272, 26, 22, 4, 190, 230, 230, 240);
                let hex = format!("#{:02X}{:02X}{:02X}   ({}, {}, {})", active_col[0], active_col[1], active_col[2], active_col[0], active_col[1], active_col[2]);
                surf.draw_text(&hex, 348, 270, 220, 26, font_btn, t.text[0], t.text[1], t.text[2], (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);

                let chan_meta = [
                    ("R", active_col[0], [235u8, 70, 70]),
                    ("G", active_col[1], [56, 205, 100]),
                    ("B", active_col[2], [60, 155, 255]),
                ];
                for (ci, (clbl, val, tint)) in chan_meta.iter().enumerate() {
                    let sy = 308 + ci as i32 * 32;
                    surf.draw_text(clbl, 314, sy, 20, 22, font_btn, tint[0], tint[1], tint[2], (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);
                    surf.fill_rounded_rect(SLIDER_X, sy + 7, SLIDER_W, 8, 4, 255, 62, 64, 74);
                    let fill_w = ((SLIDER_W as f32) * (*val as f32 / 255.0)).round() as i32;
                    if fill_w > 0 {
                        surf.fill_rounded_rect(SLIDER_X, sy + 7, fill_w.max(4), 8, 4, 255, tint[0], tint[1], tint[2]);
                    }
                    let knob_x = SLIDER_X + fill_w;
                    surf.fill_circle(knob_x, sy + 11, 8, 255, 248, 248, 252);
                    surf.fill_circle(knob_x, sy + 11, 4, 255, tint[0], tint[1], tint[2]);
                    surf.draw_text(&format!("{}", val), SLIDER_X + SLIDER_W + 10, sy, 34, 22, font_sub, t.text_secondary[0], t.text_secondary[1], t.text_secondary[2], (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);
                }

                // Live Preview Strip
                let show_on = st.active_color_slot % 2 == 0;
                let p_bg = if show_on { st.cfg.bg_on } else { st.cfg.bg_off };
                let p_fg = if show_on { st.cfg.text_on } else { st.cfg.text_off };
                let p_bd = if show_on { st.cfg.border_on } else { st.cfg.border_off };
                let p_txt = if show_on { st.cfg.text_caps_on.as_str() } else { st.cfg.text_caps_off.as_str() };
                let thick = st.cfg.border_thickness.clamp(0, 8);
                let alpha = ((st.cfg.opacity.clamp(20, 100) as u16 * 255) / 100) as u8;
                surf.fill_rounded_rect(300, 420, 280, 62, 6, alpha, p_bd[0], p_bd[1], p_bd[2]);
                surf.fill_rounded_rect(300 + thick, 420 + thick, 280 - thick * 2, 62 - thick * 2, 4, alpha, p_bg[0], p_bg[1], p_bg[2]);
                surf.draw_text(p_txt, 300 + thick + 6, 420 + thick, 280 - (thick + 6) * 2, 62 - thick * 2, font_prev, p_fg[0], p_fg[1], p_fg[2], (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);
            }
            CapsTab::Texts => {
                surf.fill_rounded_rect(20, 100, SET_W - 40, 382, 8, 255, t.row_bg[0], t.row_bg[1], t.row_bg[2]);
                surf.draw_text("Flechas ◄►, Inicio/Fin, Supr y Ctrl+A disponibles al editar:", 36, 114, 530, 24, font_btn, t.accent[0], t.accent[1], t.accent[2], (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);

                let rows = [
                    ("Mayúsculas ON:", st.cfg.text_caps_on.as_str()),
                    ("Mayúsculas OFF:", st.cfg.text_caps_off.as_str()),
                    ("Números ON:", st.cfg.text_num_on.as_str()),
                    ("Números OFF:", st.cfg.text_num_off.as_str()),
                    ("Bloq. Despl ON:", st.cfg.text_scroll_on.as_str()),
                    ("Bloq. Despl OFF:", st.cfg.text_scroll_off.as_str()),
                ];
                for (i, (lbl, val)) in rows.iter().enumerate() {
                    let ry = 152 + i as i32 * 52;
                    let editing = st.editing_text == Some(i);
                    let hov = st.hovered == CapsHit::TextField(i);
                    surf.draw_text(lbl, 36, ry, 145, 36, font_sub, t.text_secondary[0], t.text_secondary[1], t.text_secondary[2], (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);
                    surf.fill_rounded_rect(188, ry, 376, 36, 6, 255, if editing { 44 } else if hov { 52 } else { 32 }, if editing { 56 } else if hov { 54 } else { 34 }, if editing { 78 } else if hov { 64 } else { 40 });
                    if editing && st.text_select_all && !val.is_empty() {
                        surf.fill_rounded_rect(194, ry + 5, 364, 26, 4, 255, 0, 102, 184);
                    }
                    surf.draw_rounded_rect_outline(188, ry, 376, 36, 6, if editing { 235 } else { 110 }, if editing { 0 } else { 100 }, if editing { 155 } else { 105 }, if editing { 255 } else { 120 });
                    let shown = if editing && !st.text_select_all {
                        let chars: Vec<char> = val.chars().collect();
                        let pos = st.text_cursor.min(chars.len());
                        let mut out = String::with_capacity(val.len() + 1);
                        for ch in &chars[..pos] { out.push(*ch); }
                        out.push('|');
                        for ch in &chars[pos..] { out.push(*ch); }
                        out
                    } else {
                        val.to_string()
                    };
                    surf.draw_text(&shown, 200, ry, 352, 36, font_btn, t.text[0], t.text[1], t.text[2], (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);
                }
            }
        }

        // Save button
        let save_hov = st.hovered == CapsHit::SaveBtn;
        let saved = st.saved_ticks > 0;
        let ac_sv = crate::theme::current();
        let (sr, sg, sb) = if saved { (34, 138, 72) } else if save_hov { (ac_sv.accent_hover[0], ac_sv.accent_hover[1], ac_sv.accent_hover[2]) } else { (ac_sv.accent[0], ac_sv.accent[1], ac_sv.accent[2]) };
        let save_fg = if saved { [255, 255, 255] } else { ac_sv.accent_text_on };
        surf.fill_rounded_rect(SET_W - 210, SET_H - 54, 190, 36, 7, 255, sr, sg, sb);
        surf.draw_text(if saved { "¡Guardado! ✓" } else { "Aplicar y guardar" }, SET_W - 210, SET_H - 54, 190, 36, font_btn, save_fg[0], save_fg[1], save_fg[2], (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);
        surf.draw_text("Atajo: Ctrl+Shift+L", 22, SET_H - 54, 220, 36, font_sub, 165, 170, 182, (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);

        unsafe {
            let _ = DeleteObject(font_title);
            let _ = DeleteObject(font_btn);
            let _ = DeleteObject(font_sub);
            let _ = DeleteObject(font_prev);
        }
        surf.present(st.hwnd, st.win_x, st.win_y);
    });
}

fn slider_value_from_x(x: i32) -> u8 {
    let t = ((x - SLIDER_X) as f32 / SLIDER_W as f32).clamp(0.0, 1.0);
    (t * 255.0).round() as u8
}

fn hit_test_settings(st: &CapsSettingsState, x: i32, y: i32) -> CapsHit {
    if x >= SET_W - 44 && x <= SET_W - 10 && y >= 10 && y <= 38 {
        return CapsHit::CloseBtn;
    }
    if y >= 52 && y <= 84 {
        if x >= 20 && x <= 140 { return CapsHit::Tab(0); }
        if x >= 150 && x <= 270 { return CapsHit::Tab(1); }
        if x >= 280 && x <= 400 { return CapsHit::Tab(2); }
        if x >= SET_W - 82 && x <= SET_W - 34 { return CapsHit::ToggleEnabled; }
    }
    if x >= SET_W - 210 && x <= SET_W - 20 && y >= SET_H - 54 && y <= SET_H - 18 {
        return CapsHit::SaveBtn;
    }
    match st.tab {
        CapsTab::General => {
            if x >= 36 && x <= 340 {
                if y >= 140 && y <= 166 { return CapsHit::ToggleNotifyCaps; }
                if y >= 170 && y <= 196 { return CapsHit::ToggleNotifyNum; }
                if y >= 200 && y <= 226 { return CapsHit::ToggleNotifyScroll; }
                if y >= 397 && y <= 423 { return CapsHit::ToggleFade; }
            }
            if y >= 286 && y <= 312 {
                if x >= 256 && x <= 326 { return CapsHit::PersistCapsOff; }
                if x >= 346 && x <= 416 { return CapsHit::PersistCapsOn; }
            }
            if y >= 314 && y <= 340 {
                if x >= 256 && x <= 326 { return CapsHit::PersistNumOff; }
                if x >= 346 && x <= 416 { return CapsHit::PersistNumOn; }
            }
            if y >= 342 && y <= 368 {
                if x >= 256 && x <= 326 { return CapsHit::PersistScrollOff; }
                if x >= 346 && x <= 416 { return CapsHit::PersistScrollOn; }
            }
            if y >= 444 && y <= 480 {
                if x >= 20 && x <= 290 { return CapsHit::TestOnBtn; }
                if x >= 310 && x <= 580 { return CapsHit::TestOffBtn; }
            }
        }
        CapsTab::Appearance => {
            let ys = [112, 148, 184, 220, 256, 292];
            for (i, ry) in ys.iter().enumerate() {
                if y >= *ry + 1 && y <= *ry + 27 {
                    if x >= 136 && x <= 162 {
                        return match i {
                            0 => CapsHit::DurMinus,
                            1 => CapsHit::OpMinus,
                            2 => CapsHit::ThickMinus,
                            3 => CapsHit::WidthMinus,
                            4 => CapsHit::HeightMinus,
                            _ => CapsHit::FontMinus,
                        };
                    }
                    if x >= 238 && x <= 264 {
                        return match i {
                            0 => CapsHit::DurPlus,
                            1 => CapsHit::OpPlus,
                            2 => CapsHit::ThickPlus,
                            3 => CapsHit::WidthPlus,
                            4 => CapsHit::HeightPlus,
                            _ => CapsHit::FontPlus,
                        };
                    }
                }
            }
            for pos in 0u8..9u8 {
                let col = (pos % 3) as i32;
                let row = (pos / 3) as i32;
                let px = 38 + col * 78;
                let py = 380 + row * 32;
                if x >= px && x <= px + 70 && y >= py && y <= py + 24 {
                    return CapsHit::Pos(pos);
                }
            }
            for i in 0..6 {
                let cx = 312 + (i % 2) as i32 * 130;
                let cy = 136 + (i / 2) as i32 * 36;
                if x >= cx && x <= cx + 124 && y >= cy && y <= cy + 30 {
                    return CapsHit::ColorSlot(i);
                }
            }
            for ci in 0..3 {
                let sy = 308 + ci as i32 * 32;
                if x >= SLIDER_X - 8 && x <= SLIDER_X + SLIDER_W + 8 && y >= sy && y <= sy + 24 {
                    return CapsHit::RgbSlider(ci);
                }
            }
        }
        CapsTab::Texts => {
            for i in 0..6 {
                let ry = 152 + i as i32 * 52;
                if x >= 188 && x <= 564 && y >= ry && y <= ry + 36 {
                    return CapsHit::TextField(i);
                }
            }
        }
    }
    CapsHit::None
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TIMER => {
            if wparam.0 == TIMER_CAPS_SAVED {
                let done = CAPS_UI.with(|c| {
                    let mut b = c.borrow_mut();
                    let Some(st) = b.as_mut() else { return true };
                    st.saved_ticks = (st.saved_ticks - 1).max(0);
                    st.saved_ticks == 0
                });
                if done {
                    let _ = KillTimer(hwnd, TIMER_CAPS_SAVED);
                }
                render_settings();
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_SETCURSOR => {
            let over = CAPS_UI.with(|c| c.borrow().as_ref().is_some_and(|s| s.hovered != CapsHit::None));
            if let Ok(cur) = LoadCursorW(None, if over { IDC_HAND } else { IDC_ARROW }) {
                SetCursor(cur);
                return LRESULT(1);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let changed = CAPS_UI.with(|c| {
                let mut b = c.borrow_mut();
                let Some(st) = b.as_mut() else { return false };
                if let Some(ci) = st.dragging_slider {
                    let mut col = get_color_slot(&st.cfg, st.active_color_slot);
                    col[ci] = slider_value_from_x(x);
                    set_color_slot(&mut st.cfg, st.active_color_slot, col);
                    return true;
                }
                let h = hit_test_settings(st, x, y);
                if h != st.hovered {
                    st.hovered = h;
                    true
                } else {
                    false
                }
            });
            if changed {
                render_settings();
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let hit = CAPS_UI.with(|c| {
                let mut b = c.borrow_mut();
                let Some(st) = b.as_mut() else { return CapsHit::None };
                let h = hit_test_settings(st, x, y);
                st.pressed = h;
                if let CapsHit::RgbSlider(ci) = h {
                    st.dragging_slider = Some(ci);
                    let mut col = get_color_slot(&st.cfg, st.active_color_slot);
                    col[ci] = slider_value_from_x(x);
                    set_color_slot(&mut st.cfg, st.active_color_slot, col);
                    SetCapture(hwnd);
                }
                h
            });
            if matches!(hit, CapsHit::RgbSlider(_)) {
                render_settings();
                return LRESULT(0);
            }
            if hit == CapsHit::None && y <= 46 {
                SendMessageW(hwnd, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(0));
                let mut rc = RECT::default();
                if GetWindowRect(hwnd, &mut rc).is_ok() {
                    CAPS_UI.with(|c| {
                        if let Some(st) = c.borrow_mut().as_mut() {
                            st.win_x = rc.left;
                            st.win_y = rc.top;
                        }
                    });
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let _ = ReleaseCapture();
            let mut close = false;
            let mut preview_test: Option<(HWND, String, bool)> = None;
            let mut saved_notify: Option<HWND> = None;

            CAPS_UI.with(|c| {
                let mut b = c.borrow_mut();
                let Some(st) = b.as_mut() else { return };
                if st.dragging_slider.take().is_some() {
                    st.pressed = CapsHit::None;
                    return;
                }
                let hit = hit_test_settings(st, x, y);
                let prev = st.pressed;
                st.pressed = CapsHit::None;
                if hit != prev {
                    return;
                }
                if !matches!(hit, CapsHit::TextField(_)) {
                    st.editing_text = None;
                }
                match hit {
                    CapsHit::CloseBtn => close = true,
                    CapsHit::Tab(i) => {
                        st.editing_text = None;
                        st.tab = match i { 1 => CapsTab::Appearance, 2 => CapsTab::Texts, _ => CapsTab::General };
                    }
                    CapsHit::ToggleEnabled => st.cfg.enabled = !st.cfg.enabled,
                    CapsHit::ToggleFade => st.cfg.fade_enabled = !st.cfg.fade_enabled,
                    CapsHit::ToggleNotifyCaps => st.cfg.notify_caps = !st.cfg.notify_caps,
                    CapsHit::ToggleNotifyNum => st.cfg.notify_num = !st.cfg.notify_num,
                    CapsHit::ToggleNotifyScroll => st.cfg.notify_scroll = !st.cfg.notify_scroll,
                    CapsHit::PersistCapsOff => st.cfg.persist_caps_off = !st.cfg.persist_caps_off,
                    CapsHit::PersistCapsOn => st.cfg.persist_caps_on = !st.cfg.persist_caps_on,
                    CapsHit::PersistNumOff => st.cfg.persist_num_off = !st.cfg.persist_num_off,
                    CapsHit::PersistNumOn => st.cfg.persist_num_on = !st.cfg.persist_num_on,
                    CapsHit::PersistScrollOff => st.cfg.persist_scroll_off = !st.cfg.persist_scroll_off,
                    CapsHit::PersistScrollOn => st.cfg.persist_scroll_on = !st.cfg.persist_scroll_on,
                    CapsHit::TestOnBtn => preview_test = Some((st.main_hwnd, st.cfg.text_caps_on.clone(), true)),
                    CapsHit::TestOffBtn => preview_test = Some((st.main_hwnd, st.cfg.text_caps_off.clone(), false)),
                    CapsHit::DurMinus => st.cfg.duration_ms = st.cfg.duration_ms.saturating_sub(100).max(200),
                    CapsHit::DurPlus => st.cfg.duration_ms = (st.cfg.duration_ms + 100).min(3000),
                    CapsHit::OpMinus => st.cfg.opacity = st.cfg.opacity.saturating_sub(5).max(20),
                    CapsHit::OpPlus => st.cfg.opacity = (st.cfg.opacity + 5).min(100),
                    CapsHit::ThickMinus => st.cfg.border_thickness = (st.cfg.border_thickness - 1).max(0),
                    CapsHit::ThickPlus => st.cfg.border_thickness = (st.cfg.border_thickness + 1).min(8),
                    CapsHit::WidthMinus => st.cfg.osd_width = (st.cfg.osd_width - 20).max(160),
                    CapsHit::WidthPlus => st.cfg.osd_width = (st.cfg.osd_width + 20).min(720),
                    CapsHit::HeightMinus => st.cfg.osd_height = (st.cfg.osd_height - 8).max(40),
                    CapsHit::HeightPlus => st.cfg.osd_height = (st.cfg.osd_height + 8).min(200),
                    CapsHit::FontMinus => st.cfg.font_size = (st.cfg.font_size - 2).max(12),
                    CapsHit::FontPlus => st.cfg.font_size = (st.cfg.font_size + 2).min(48),
                    CapsHit::Pos(p) => st.cfg.position = p,
                    CapsHit::ColorSlot(s) => st.active_color_slot = s,
                    CapsHit::TextField(idx) => {
                        st.editing_text = Some(idx);
                        let len = get_text_slot_mut(&mut st.cfg, idx).chars().count();
                        st.text_cursor = len;
                        st.text_select_all = false;
                    }
                    CapsHit::SaveBtn => {
                        let mut full = AppConfig::load();
                        full.caps_indicator = st.cfg.clone();
                        full.save();
                        st.saved_ticks = 28;
                        let _ = SetTimer(hwnd, TIMER_CAPS_SAVED, 50, None);
                        saved_notify = Some(st.main_hwnd);
                    }
                    _ => {}
                }
            });

            if close {
                CAPS_UI.with(|c| {
                    if let Some(old) = c.borrow_mut().take() {
                        let _ = KillTimer(old.hwnd, TIMER_CAPS_SAVED);
                        let _ = DestroyWindow(old.hwnd);
                    }
                });
                return LRESULT(0);
            }
            if let Some((mh, txt, is_on)) = preview_test {
                CAPS_RT.with(|c| {
                    if let Some(rt) = c.borrow_mut().as_mut() {
                        if let Some(ui) = CAPS_UI.with(|u| u.borrow().as_ref().map(|s| s.cfg.clone())) {
                            rt.cfg = ui;
                        }
                    }
                });
                show_osd(&txt, is_on, false, mh);
            }
            if let Some(mh) = saved_notify {
                let _ = PostMessageW(mh, WM_CAPS_UPDATED, WPARAM(0), LPARAM(0));
            }
            render_settings();
            LRESULT(0)
        }
        WM_CHAR => {
            let ch = char::from_u32(wparam.0 as u32);
            let handled = CAPS_UI.with(|c| {
                let mut b = c.borrow_mut();
                let Some(st) = b.as_mut() else { return false };
                let Some(idx) = st.editing_text else { return false };
                if let Some(ch) = ch {
                    if !ch.is_control() {
                        let select_all = st.text_select_all;
                        let mut cur = st.text_cursor;
                        let target = get_text_slot_mut(&mut st.cfg, idx);
                        if select_all {
                            target.clear();
                            cur = 0;
                            st.text_select_all = false;
                        }
                        let mut chars: Vec<char> = target.chars().collect();
                        if chars.len() < 40 {
                            let pos = cur.min(chars.len());
                            chars.insert(pos, ch);
                            *target = chars.into_iter().collect();
                            st.text_cursor = pos + 1;
                        }
                        return true;
                    }
                }
                false
            });
            if handled {
                render_settings();
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            let ctrl_down = unsafe { (GetKeyState(VK_CONTROL.0 as i32) & (0x8000u16 as i16)) != 0 };
            if ctrl_down && vk == b'A' as u16 {
                let handled = CAPS_UI.with(|c| {
                    let mut b = c.borrow_mut();
                    let Some(st) = b.as_mut() else { return false };
                    if st.editing_text.is_some() {
                        st.text_select_all = true;
                        return true;
                    }
                    false
                });
                if handled {
                    render_settings();
                    return LRESULT(0);
                }
            }
            if vk == VK_LEFT.0 || vk == VK_RIGHT.0 || vk == VK_HOME.0 || vk == VK_END.0 {
                let handled = CAPS_UI.with(|c| {
                    let mut b = c.borrow_mut();
                    let Some(st) = b.as_mut() else { return false };
                    let Some(idx) = st.editing_text else { return false };
                    let len = get_text_slot_mut(&mut st.cfg, idx).chars().count();
                    st.text_select_all = false;
                    if vk == VK_LEFT.0 {
                        st.text_cursor = st.text_cursor.min(len).saturating_sub(1);
                    } else if vk == VK_RIGHT.0 {
                        st.text_cursor = (st.text_cursor + 1).min(len);
                    } else if vk == VK_HOME.0 {
                        st.text_cursor = 0;
                    } else {
                        st.text_cursor = len;
                    }
                    true
                });
                if handled {
                    render_settings();
                    return LRESULT(0);
                }
            }
            if vk == VK_BACK.0 {
                let handled = CAPS_UI.with(|c| {
                    let mut b = c.borrow_mut();
                    let Some(st) = b.as_mut() else { return false };
                    let Some(idx) = st.editing_text else { return false };
                    let select_all = st.text_select_all;
                    let cur = st.text_cursor;
                    let target = get_text_slot_mut(&mut st.cfg, idx);
                    if select_all {
                        target.clear();
                        st.text_cursor = 0;
                        st.text_select_all = false;
                    } else {
                        let mut chars: Vec<char> = target.chars().collect();
                        let pos = cur.min(chars.len());
                        if pos > 0 {
                            chars.remove(pos - 1);
                            *target = chars.into_iter().collect();
                            st.text_cursor = pos - 1;
                        }
                    }
                    true
                });
                if handled {
                    render_settings();
                    return LRESULT(0);
                }
            } else if vk == VK_DELETE.0 {
                let handled = CAPS_UI.with(|c| {
                    let mut b = c.borrow_mut();
                    let Some(st) = b.as_mut() else { return false };
                    let Some(idx) = st.editing_text else { return false };
                    let select_all = st.text_select_all;
                    let cur = st.text_cursor;
                    let target = get_text_slot_mut(&mut st.cfg, idx);
                    if select_all {
                        target.clear();
                        st.text_cursor = 0;
                        st.text_select_all = false;
                    } else {
                        let mut chars: Vec<char> = target.chars().collect();
                        let pos = cur.min(chars.len());
                        if pos < chars.len() {
                            chars.remove(pos);
                            *target = chars.into_iter().collect();
                        }
                    }
                    true
                });
                if handled {
                    render_settings();
                    return LRESULT(0);
                }
            } else if vk == VK_RETURN.0 {
                let handled = CAPS_UI.with(|c| {
                    let mut b = c.borrow_mut();
                    let Some(st) = b.as_mut() else { return false };
                    if st.editing_text.take().is_some() {
                        return true;
                    }
                    false
                });
                if handled {
                    render_settings();
                    return LRESULT(0);
                }
            } else if vk == VK_ESCAPE.0 {
                let unfocused = CAPS_UI.with(|c| {
                    let mut b = c.borrow_mut();
                    let Some(st) = b.as_mut() else { return false };
                    st.editing_text.take().is_some()
                });
                if unfocused {
                    render_settings();
                } else {
                    CAPS_UI.with(|c| {
                        if let Some(old) = c.borrow_mut().take() {
                            let _ = KillTimer(old.hwnd, TIMER_CAPS_SAVED);
                            let _ = DestroyWindow(old.hwnd);
                        }
                    });
                }
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osd_position_grid_places_left_center_correctly() {
        let work = RECT { left: 0, top: 0, right: 1920, bottom: 1040 };
        let (x, y) = osd_origin_for_pos(&work, 3, 286, 64);
        assert_eq!(x, 26);
        assert_eq!(y, (1040 - 64) / 2);
        let (rx, by) = osd_origin_for_pos(&work, 8, 286, 64);
        assert_eq!(rx, 1920 - 286 - 26);
        assert_eq!(by, 1040 - 64 - 26);
    }

    #[test]
    fn slider_maps_endpoints_to_rgb_bounds() {
        assert_eq!(slider_value_from_x(SLIDER_X), 0);
        assert_eq!(slider_value_from_x(SLIDER_X - 50), 0);
        assert_eq!(slider_value_from_x(SLIDER_X + SLIDER_W), 255);
        assert_eq!(slider_value_from_x(SLIDER_X + SLIDER_W + 50), 255);
    }
}
