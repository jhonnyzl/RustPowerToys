use std::cell::RefCell;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::{
    DeleteObject, MonitorFromPoint, MonitorFromWindow, DT_CENTER, DT_LEFT, DT_SINGLELINE,
    DT_VCENTER, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, VK_BACK, VK_CONTROL, VK_DELETE, VK_ESCAPE, VK_LWIN,
    VK_MENU, VK_RETURN, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetAncestor, GetClassNameW, GetCursorPos,
    GetForegroundWindow, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, IsWindow,
    IsWindowVisible, KillTimer, PostMessageW, SendMessageTimeoutW, SendMessageW,
    SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, WindowFromPoint,
    EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZESTART, GA_ROOT, GWL_STYLE, HMENU, HTCAPTION,
    HTMAXBUTTON, HWND_TOPMOST, IDC_ARROW, SMTO_ABORTIFHUNG, SMTO_BLOCK, SWP_NOACTIVATE,
    SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, SW_SHOW, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
    WM_APP, WM_CHAR, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCHITTEST,
    WM_NCLBUTTONDOWN, WM_TIMER, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_MAXIMIZEBOX, WS_POPUP, WS_THICKFRAME,
};

use crate::config::{preset_zones, AppConfig, LayoutPreset, MonitorZoneConfig, ZoneNorm};
use crate::win_utils::{
    create_ui_font, get_all_monitors, monitor_info_from_hmonitor, primary_monitor_work_rect,
    register_window_class, to_wide, AlphaSurface, MonitorRects,
};

pub const WM_CONFIG_UPDATED: u32 = WM_APP + 20;
const TIMER_DRAG_POLL: usize = 101;
const TIMER_FZ_SAVED: usize = 102;
const TIMER_MAX_HOVER: usize = 103;

const FLYOUT_W: i32 = 240;
const FLYOUT_H: i32 = 148;

const ED_W: i32 = 1140;
const ED_H: i32 = 790;
const IDENT_W: i32 = 240;
const IDENT_H: i32 = 132;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EdgeSide {
    Left,
    Right,
    Top,
    Bottom,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EdHit {
    None,
    CloseBtn,
    MonitorTab(usize),
    PresetBtn(usize),
    Zone(usize),
    EdgeHandle(EdgeSide),
    SpacingMinus,
    SpacingPlus,
    DockMinus,
    DockPlus,
    WidthMinus,
    WidthInput,
    WidthPlus,
    HeightMinus,
    HeightInput,
    HeightPlus,
    SplitH,
    SplitV,
    DeleteZone,
    ResetBtn,
    DragHotkeyBtn,
    AddFloating,
    MaxHoverToggle,
    ApplyBtn,
}

struct DragState {
    active_hwnd: Option<HWND>,
    overlay_hwnd: HWND,
    main_hwnd: HWND,
    hook: HWINEVENTHOOK,
    config: AppConfig,
    current_zones: Vec<RECT>,
    current_zone_floating: Vec<bool>,
    current_mon_work: RECT,
    hovered_zone: Option<usize>,
    last_overlay_visible: bool,
    last_hovered: Option<usize>,
    cycle_index: usize,
}

struct EditorState {
    hwnd: HWND,
    ident_hwnd: HWND,
    main_hwnd: HWND,
    win_x: i32,
    win_y: i32,
    config: AppConfig,
    monitors: Vec<MonitorRects>,
    active_mon_idx: usize,
    mon_cfg: MonitorZoneConfig,
    working_zones: Vec<ZoneNorm>,
    selected_zone: Option<usize>,
    hovered: EdHit,
    pressed: EdHit,
    dragging_edge: Option<EdgeSide>,
    dragging_floating: Option<(usize, f32, f32)>,
    editing_dim: Option<u8>, // 1 = width, 2 = height
    dim_buffer: String,
    saved_ticks: u8,
    monitor_tab_rects: Vec<RECT>,
    preset_btns: Vec<(RECT, LayoutPreset, &'static str)>,
    preview_rect: RECT,
    zone_preview_rects: Vec<RECT>,
    handle_rects: Vec<(EdgeSide, RECT)>,
    close_rect: RECT,
    spacing_minus_rect: RECT,
    spacing_plus_rect: RECT,
    dock_minus_rect: RECT,
    dock_plus_rect: RECT,
    width_minus_rect: RECT,
    width_input_rect: RECT,
    width_plus_rect: RECT,
    height_minus_rect: RECT,
    height_input_rect: RECT,
    height_plus_rect: RECT,
    split_h_rect: RECT,
    split_v_rect: RECT,
    delete_rect: RECT,
    reset_rect: RECT,
    drag_hotkey_rect: RECT,
    add_floating_rect: RECT,
    max_hover_rect: RECT,
    apply_rect: RECT,
}

struct FlyoutState {
    hwnd: HWND,
    visible: bool,
    win_x: i32,
    win_y: i32,
    target_hwnd: Option<HWND>,
    hover_candidate: Option<HWND>,
    hover_ticks: u8,
    leave_ticks: u8,
    zones: Vec<RECT>,
    zone_floating: Vec<bool>,
    mini_rects: Vec<RECT>,
    hovered_idx: Option<usize>,
}

thread_local! {
    static DRAG_STATE: RefCell<Option<DragState>> = const { RefCell::new(None) };
    static EDITOR_STATE: RefCell<Option<EditorState>> = const { RefCell::new(None) };
    static FLYOUT_STATE: RefCell<Option<FlyoutState>> = const { RefCell::new(None) };
}

pub fn compute_zone_rects(work: &RECT, zones: &[ZoneNorm], spacing: i32) -> Vec<RECT> {
    let w = (work.right - work.left) as f32;
    let h = (work.bottom - work.top) as f32;
    let half_gap = spacing / 2;
    zones
        .iter()
        .map(|z| {
            let mut l = work.left + (z.left * w).round() as i32;
            let mut t = work.top + (z.top * h).round() as i32;
            let mut r = work.left + (z.right * w).round() as i32;
            let mut b = work.top + (z.bottom * h).round() as i32;
            if !z.is_floating {
                l += if z.left <= 0.001 { spacing } else { half_gap };
                t += if z.top <= 0.001 { spacing } else { half_gap };
                r -= if z.right >= 0.999 { spacing } else { half_gap };
                b -= if z.bottom >= 0.999 { spacing } else { half_gap };
            }
            RECT {
                left: l,
                top: t,
                right: r.max(l + 40),
                bottom: b.max(t + 40),
            }
        })
        .collect()
}

pub fn init_fancyzones(main_hwnd: HWND, config: AppConfig) {
    let class_name = "RustPowerToys_FZOverlay";
    let _ = register_window_class(class_name, Some(overlay_wnd_proc), IDC_ARROW);

    let wide_class = to_wide(class_name);
    let wide_title = to_wide("FancyZones Overlay");
    let overlay_hwnd = unsafe {
        CreateWindowExW(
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
        .unwrap_or_default()
    };

    let hook = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_MOVESIZESTART,
            EVENT_SYSTEM_MOVESIZEEND,
            None,
            Some(win_event_proc),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        )
    };

    let enable_max_hover_timer = config.fancyzones_max_hover;
    DRAG_STATE.with(|cell| {
        *cell.borrow_mut() = Some(DragState {
            active_hwnd: None,
            overlay_hwnd,
            main_hwnd,
            hook,
            config,
            current_zones: Vec::new(),
            current_zone_floating: Vec::new(),
            current_mon_work: RECT::default(),
            hovered_zone: None,
            last_overlay_visible: false,
            last_hovered: None,
            cycle_index: 0,
        });
    });

    let fly_class = "RustPowerToys_FZSnapFlyout";
    let _ = register_window_class(fly_class, Some(flyout_wnd_proc), IDC_ARROW);
    let wide_fly_class = to_wide(fly_class);
    let wide_fly_title = to_wide("FancyZones Snap Flyout");
    let fly_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            PCWSTR(wide_fly_class.as_ptr()),
            PCWSTR(wide_fly_title.as_ptr()),
            WS_POPUP,
            0,
            0,
            FLYOUT_W,
            FLYOUT_H,
            HWND::default(),
            HMENU::default(),
            None,
            None,
        )
        .unwrap_or_default()
    };

    FLYOUT_STATE.with(|cell| {
        *cell.borrow_mut() = Some(FlyoutState {
            hwnd: fly_hwnd,
            visible: false,
            win_x: 0,
            win_y: 0,
            target_hwnd: None,
            hover_candidate: None,
            hover_ticks: 0,
            leave_ticks: 0,
            zones: Vec::new(),
            zone_floating: Vec::new(),
            mini_rects: Vec::new(),
            hovered_idx: None,
        });
    });

    if enable_max_hover_timer {
        unsafe {
            let _ = SetTimer(main_hwnd, TIMER_MAX_HOVER, 110, None);
        }
    }
}

pub fn shutdown_fancyzones() {
    DRAG_STATE.with(|cell| {
        if let Some(st) = cell.borrow_mut().take() {
            unsafe {
                let _ = KillTimer(st.main_hwnd, TIMER_MAX_HOVER);
                if !st.hook.is_invalid() {
                    let _ = UnhookWinEvent(st.hook);
                }
                if !st.overlay_hwnd.0.is_null() {
                    let _ = DestroyWindow(st.overlay_hwnd);
                }
            }
        }
    });
    FLYOUT_STATE.with(|cell| {
        if let Some(fs) = cell.borrow_mut().take() {
            unsafe {
                if !fs.hwnd.0.is_null() {
                    let _ = DestroyWindow(fs.hwnd);
                }
            }
        }
    });
}

pub fn update_fancyzones_config(config: AppConfig) {
    let want_hover = config.fancyzones_max_hover;
    let main_hwnd = DRAG_STATE.with(|cell| {
        if let Some(st) = cell.borrow_mut().as_mut() {
            st.config = config;
            Some(st.main_hwnd)
        } else {
            None
        }
    });
    if let Some(mh) = main_hwnd {
        unsafe {
            if want_hover {
                let _ = SetTimer(mh, TIMER_MAX_HOVER, 110, None);
            } else {
                let _ = KillTimer(mh, TIMER_MAX_HOVER);
            }
        }
    }
    if !want_hover {
        hide_snap_flyout();
    }
}

fn snap_window_to_rect(hwnd: HWND, target: &RECT) {
    unsafe {
        let mut win_rc = RECT::default();
        let mut ext_rc = RECT::default();
        let mut pad_l = 0;
        let mut pad_t = 0;
        let mut pad_r = 0;
        let mut pad_b = 0;
        if GetWindowRect(hwnd, &mut win_rc).is_ok()
            && DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                &mut ext_rc as *mut _ as *mut _,
                std::mem::size_of::<RECT>() as u32,
            )
            .is_ok()
        {
            pad_l = ext_rc.left - win_rc.left;
            pad_t = ext_rc.top - win_rc.top;
            pad_r = win_rc.right - ext_rc.right;
            pad_b = win_rc.bottom - ext_rc.bottom;
        }

        let x = target.left - pad_l;
        let y = target.top - pad_t;
        let w = (target.right - target.left) + pad_l + pad_r;
        let h = (target.bottom - target.top) + pad_t + pad_b;
        let _ = SetWindowPos(hwnd, HWND::default(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

pub fn snap_foreground_cycle(forward: bool) {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return;
        }
        let hmon = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
        let Some(mon) = monitor_info_from_hmonitor(hmon) else { return };
        let target = DRAG_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let st = borrow.as_mut()?;
            let mc = st.config.config_for_monitor(&mon.key);
            let zones = mc.active_zones();
            let eff_work = mc.effective_work(mon.work);
            let rects = compute_zone_rects(&eff_work, &zones, mc.zone_spacing);
            if rects.is_empty() {
                return None;
            }
            if forward {
                st.cycle_index = (st.cycle_index + 1) % rects.len();
            } else if st.cycle_index == 0 {
                st.cycle_index = rects.len() - 1;
            } else {
                st.cycle_index -= 1;
            }
            Some(rects[st.cycle_index])
        });
        if let Some(rc) = target {
            snap_window_to_rect(fg, &rc);
        }
    }
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    _id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if id_object != 0 || hwnd.0.is_null() {
        return;
    }
    if event == EVENT_SYSTEM_MOVESIZESTART {
        DRAG_STATE.with(|cell| {
            if let Some(st) = cell.borrow_mut().as_mut() {
                st.active_hwnd = Some(hwnd);
                st.hovered_zone = None;
                st.last_hovered = None;
                st.last_overlay_visible = false;
                let _ = SetTimer(st.main_hwnd, TIMER_DRAG_POLL, 16, None);
            }
        });
    } else if event == EVENT_SYSTEM_MOVESIZEEND {
        let snap_info = DRAG_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let st = borrow.as_mut()?;
            let _ = KillTimer(st.main_hwnd, TIMER_DRAG_POLL);
            let target_hwnd = st.active_hwnd.take();
            let hovered = st.hovered_zone.take();
            let target_rect = hovered.and_then(|idx| st.current_zones.get(idx).copied());
            if st.last_overlay_visible {
                let _ = ShowWindow(st.overlay_hwnd, SW_HIDE);
                st.last_overlay_visible = false;
            }
            match (target_hwnd, target_rect) {
                (Some(h), Some(r)) if h == hwnd => Some((h, r)),
                _ => None,
            }
        });
        if let Some((h, r)) = snap_info {
            snap_window_to_rect(h, &r);
        }
    }
}

fn drag_mods_pressed(mods: u32) -> bool {
    if mods == 0 {
        return true;
    }
    unsafe {
        let alt = (GetAsyncKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0;
        let ctrl = (GetAsyncKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
        let shift = (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
        let win = ((GetAsyncKeyState(VK_LWIN.0 as i32) as u16 & 0x8000) != 0)
            || ((GetAsyncKeyState(VK_RWIN.0 as i32) as u16 & 0x8000) != 0);
        ((mods & 1) == 0 || alt)
            && ((mods & 2) == 0 || ctrl)
            && ((mods & 4) == 0 || shift)
            && ((mods & 8) == 0 || win)
    }
}

fn drag_mods_label(mods: u32) -> &'static str {
    match mods {
        4 => "Shift + Arrastrar",
        2 => "Ctrl + Arrastrar",
        1 => "Alt + Arrastrar",
        6 => "Ctrl + Shift + Arrastrar",
        8 => "Win + Arrastrar",
        _ => "Siempre al arrastrar",
    }
}

pub fn handle_drag_timer(timer_id: usize) -> bool {
    if timer_id == TIMER_MAX_HOVER {
        handle_max_hover_timer();
        return true;
    }
    if timer_id != TIMER_DRAG_POLL {
        return false;
    }
    unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);

        DRAG_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let Some(st) = borrow.as_mut() else { return };
            if st.active_hwnd.is_none() {
                let _ = KillTimer(st.main_hwnd, TIMER_DRAG_POLL);
                return;
            }

            let mods_down = drag_mods_pressed(st.config.fancyzones_drag_mods);
            if !mods_down {
                st.hovered_zone = None;
                if st.last_overlay_visible {
                    let _ = ShowWindow(st.overlay_hwnd, SW_HIDE);
                    st.last_overlay_visible = false;
                    st.last_hovered = None;
                }
                return;
            }

            let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            let Some(mon) = monitor_info_from_hmonitor(hmon) else { return };

            let mc = st.config.config_for_monitor(&mon.key);
            let eff_work = mc.effective_work(mon.work);
            let mon_changed = st.current_mon_work != eff_work;
            if mon_changed || !st.last_overlay_visible {
                st.current_mon_work = eff_work;
                let zones = mc.active_zones();
                st.current_zone_floating = zones.iter().map(|z| z.is_floating).collect();
                st.current_zones = compute_zone_rects(&eff_work, &zones, mc.zone_spacing);
            }

            if st.current_zones.is_empty() {
                st.hovered_zone = None;
                if st.last_overlay_visible {
                    let _ = ShowWindow(st.overlay_hwnd, SW_HIDE);
                    st.last_overlay_visible = false;
                    st.last_hovered = None;
                }
                return;
            }

            let mut hovered = None;
            // Priorizar zonas flotantes (de arriba hacia abajo)
            for (i, rc) in st.current_zones.iter().enumerate().rev() {
                if st.current_zone_floating.get(i).copied().unwrap_or(false)
                    && pt.x >= rc.left
                    && pt.x <= rc.right
                    && pt.y >= rc.top
                    && pt.y <= rc.bottom
                {
                    hovered = Some(i);
                    break;
                }
            }
            if hovered.is_none() {
                for (i, rc) in st.current_zones.iter().enumerate().rev() {
                    if !st.current_zone_floating.get(i).copied().unwrap_or(false)
                        && pt.x >= rc.left
                        && pt.x <= rc.right
                        && pt.y >= rc.top
                        && pt.y <= rc.bottom
                    {
                        hovered = Some(i);
                        break;
                    }
                }
            }
            st.hovered_zone = hovered;

            if !st.last_overlay_visible || mon_changed || st.last_hovered != hovered {
                st.last_hovered = hovered;
                st.last_overlay_visible = true;
                render_overlay(st);
                let w = st.current_mon_work.right - st.current_mon_work.left;
                let h = st.current_mon_work.bottom - st.current_mon_work.top;
                let _ = SetWindowPos(
                    st.overlay_hwnd,
                    HWND_TOPMOST,
                    st.current_mon_work.left,
                    st.current_mon_work.top,
                    w,
                    h,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        });
    }
    true
}

fn render_overlay(st: &DragState) {
    let mw = st.current_mon_work.right - st.current_mon_work.left;
    let mh = st.current_mon_work.bottom - st.current_mon_work.top;
    let Some(mut surf) = AlphaSurface::new(mw, mh) else { return };
    surf.clear(0);

    let font = create_ui_font(36, true, false);
    for pass in 0..2 {
        let want_floating = pass == 1;
        for (i, rc) in st.current_zones.iter().enumerate() {
            let is_floating = st.current_zone_floating.get(i).copied().unwrap_or(false);
            if is_floating != want_floating {
                continue;
            }
            let lx = rc.left - st.current_mon_work.left;
            let ly = rc.top - st.current_mon_work.top;
            let zw = rc.right - rc.left;
            let zh = rc.bottom - rc.top;
            let is_hover = st.hovered_zone == Some(i);

            if is_floating {
                if is_hover {
                    surf.fill_rounded_rect(lx, ly, zw, zh, 10, 175, 130, 80, 225);
                    surf.draw_rounded_rect_outline(lx, ly, zw, zh, 10, 255, 200, 165, 255);
                } else {
                    surf.fill_rounded_rect(lx, ly, zw, zh, 10, 130, 80, 50, 155);
                    surf.draw_rounded_rect_outline(lx, ly, zw, zh, 10, 220, 170, 130, 240);
                }
            } else if is_hover {
                surf.fill_rounded_rect(lx, ly, zw, zh, 10, 145, 0, 120, 212);
                surf.draw_rounded_rect_outline(lx, ly, zw, zh, 10, 255, 80, 185, 255);
            } else {
                surf.fill_rounded_rect(lx, ly, zw, zh, 10, 105, 30, 34, 42);
                surf.draw_rounded_rect_outline(lx, ly, zw, zh, 10, 200, 130, 140, 160);
            }

            let label = format!("{}", i + 1);
            surf.draw_text(
                &label,
                lx,
                ly,
                zw,
                zh,
                font,
                255,
                255,
                255,
                (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
            );
        }
    }

    unsafe {
        let _ = DeleteObject(font);
    }
    surf.present(st.overlay_hwnd, st.current_mon_work.left, st.current_mon_work.top);
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

// ============================================================================
// Windows 11-style Snap Layouts Flyout (hover over Maximize button)
// ============================================================================

fn hide_snap_flyout() {
    FLYOUT_STATE.with(|cell| {
        if let Some(fs) = cell.borrow_mut().as_mut() {
            fs.hover_candidate = None;
            fs.hover_ticks = 0;
            fs.leave_ticks = 0;
            if fs.visible {
                fs.visible = false;
                fs.target_hwnd = None;
                fs.hovered_idx = None;
                unsafe {
                    if !fs.hwnd.0.is_null() {
                        let _ = ShowWindow(fs.hwnd, SW_HIDE);
                    }
                }
            }
        }
    });
}

fn is_shell_or_own_window(hwnd: HWND) -> bool {
    unsafe {
        if hwnd.0.is_null() || !IsWindow(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() {
            return true;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == std::process::id() {
            return true;
        }
        let mut buf = [0u16; 64];
        let len = GetClassNameW(hwnd, &mut buf);
        if len > 0 {
            let cls = String::from_utf16_lossy(&buf[..len as usize]);
            if matches!(
                cls.as_str(),
                "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
            ) {
                return true;
            }
        }
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        if (style & (WS_MAXIMIZEBOX.0 | WS_THICKFRAME.0)) == 0 {
            return true;
        }
        false
    }
}

fn is_point_in_max_button_rect(root: HWND, pt: POINT) -> bool {
    unsafe {
        let mut ext_rc = RECT::default();
        let got_ext = DwmGetWindowAttribute(
            root,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut ext_rc as *mut _ as *mut _,
            std::mem::size_of::<RECT>() as u32,
        )
        .is_ok();
        if !got_ext && GetWindowRect(root, &mut ext_rc).is_err() {
            return false;
        }
        let w = ext_rc.right - ext_rc.left;
        let h = ext_rc.bottom - ext_rc.top;
        if w < 260 || h < 180 {
            return false;
        }
        // Standard Windows 10/11 caption buttons at top-right: [min][max][close]
        // Close button is ~46px wide at far right; Maximize is ~46px wide next to it.
        // Height covers both classic (32px) and modern tab/custom titlebars (up to ~44px).
        let max_left = ext_rc.right - 96;
        let max_right = ext_rc.right - 44;
        let max_top = ext_rc.top - 2;
        let max_bottom = ext_rc.top + 44;
        pt.x >= max_left && pt.x <= max_right && pt.y >= max_top && pt.y <= max_bottom
    }
}

fn hit_test_max_button(pt: POINT) -> Option<HWND> {
    unsafe {
        let under = WindowFromPoint(pt);
        if under.0.is_null() {
            return None;
        }
        let root = GetAncestor(under, GA_ROOT);
        if is_shell_or_own_window(root) {
            return None;
        }
        let lp = ((pt.y as u16 as usize) << 16) | (pt.x as u16 as usize);
        let mut result = 0usize;
        let ok = SendMessageTimeoutW(
            root,
            WM_NCHITTEST,
            WPARAM(0),
            LPARAM(lp as isize),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            45,
            Some(&mut result),
        );
        if ok.0 != 0 {
            let hit = result as i32;
            if hit == (HTMAXBUTTON as i32) {
                return Some(root);
            }
            // Never override explicit Close (20) or Minimize (8) hits
            if hit == 20 || hit == 8 {
                return None;
            }
        }
        // Also test the child window under cursor (UWP / Electron / custom chrome)
        if under != root {
            let mut child_res = 0usize;
            let ok_c = SendMessageTimeoutW(
                under,
                WM_NCHITTEST,
                WPARAM(0),
                LPARAM(lp as isize),
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                35,
                Some(&mut child_res),
            );
            if ok_c.0 != 0 {
                let chit = child_res as i32;
                if chit == (HTMAXBUTTON as i32) {
                    return Some(root);
                }
                if chit == 20 || chit == 8 {
                    return None;
                }
            }
        }
        // Geometry fallback for custom-drawn titlebars returning HTCLIENT/HTCAPTION
        if is_point_in_max_button_rect(root, pt) {
            return Some(root);
        }
        None
    }
}

fn handle_max_hover_timer() {
    let enabled = DRAG_STATE.with(|c| {
        c.borrow()
            .as_ref()
            .is_some_and(|s| s.config.fancyzones_max_hover && s.active_hwnd.is_none())
    });
    if !enabled {
        hide_snap_flyout();
        return;
    }

    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }

    let currently_visible = FLYOUT_STATE.with(|c| c.borrow().as_ref().is_some_and(|f| f.visible));
    if currently_visible {
        let inside_flyout = FLYOUT_STATE.with(|c| {
            c.borrow().as_ref().is_some_and(|f| {
                pt.x >= f.win_x - 10
                    && pt.x <= f.win_x + FLYOUT_W + 10
                    && pt.y >= f.win_y - 18
                    && pt.y <= f.win_y + FLYOUT_H + 10
            })
        });
        let still_on_max = hit_test_max_button(pt).is_some();
        if inside_flyout || still_on_max {
            FLYOUT_STATE.with(|c| {
                if let Some(f) = c.borrow_mut().as_mut() {
                    f.leave_ticks = 0;
                }
            });
        } else {
            let should_hide = FLYOUT_STATE.with(|c| {
                let mut b = c.borrow_mut();
                let Some(f) = b.as_mut() else { return false };
                f.leave_ticks = f.leave_ticks.saturating_add(1);
                f.leave_ticks >= 2
            });
            if should_hide {
                hide_snap_flyout();
            }
        }
        return;
    }

    let Some(target) = hit_test_max_button(pt) else {
        FLYOUT_STATE.with(|c| {
            if let Some(f) = c.borrow_mut().as_mut() {
                f.hover_candidate = None;
                f.hover_ticks = 0;
            }
        });
        return;
    };

    let should_open = FLYOUT_STATE.with(|c| {
        let mut b = c.borrow_mut();
        let Some(f) = b.as_mut() else { return false };
        if f.hover_candidate == Some(target) {
            f.hover_ticks = f.hover_ticks.saturating_add(1);
        } else {
            f.hover_candidate = Some(target);
            f.hover_ticks = 1;
        }
        f.hover_ticks >= 2
    });

    if should_open {
        show_snap_flyout(target, pt);
    }
}

fn show_snap_flyout(target_hwnd: HWND, pt: POINT) {
    let hmon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
    let Some(mon) = monitor_info_from_hmonitor(hmon) else { return };
    let (eff_work, zones_norm, spacing) = DRAG_STATE.with(|c| {
        let b = c.borrow();
        let Some(st) = b.as_ref() else {
            return (mon.work, Vec::new(), 12);
        };
        let mc = st.config.config_for_monitor(&mon.key);
        (mc.effective_work(mon.work), mc.active_zones(), mc.zone_spacing)
    });
    if zones_norm.is_empty() {
        return;
    }
    let real_zones = compute_zone_rects(&eff_work, &zones_norm, spacing);
    let zone_floating: Vec<bool> = zones_norm.iter().map(|z| z.is_floating).collect();

    let pad = 12;
    let mini_canvas = RECT {
        left: pad,
        top: 28,
        right: FLYOUT_W - pad,
        bottom: FLYOUT_H - pad,
    };
    let mini_rects = compute_zone_rects(&mini_canvas, &zones_norm, 4);

    let win_x = (pt.x - FLYOUT_W / 2 - 24).clamp(mon.work.left + 8, mon.work.right - FLYOUT_W - 8);
    let win_y = (pt.y + 18).clamp(mon.work.top + 8, mon.work.bottom - FLYOUT_H - 8);

    FLYOUT_STATE.with(|c| {
        if let Some(f) = c.borrow_mut().as_mut() {
            f.win_x = win_x;
            f.win_y = win_y;
            f.target_hwnd = Some(target_hwnd);
            f.zones = real_zones;
            f.zone_floating = zone_floating;
            f.mini_rects = mini_rects;
            f.hovered_idx = None;
            f.visible = true;
            f.leave_ticks = 0;
        }
    });

    render_snap_flyout();
    FLYOUT_STATE.with(|c| {
        if let Some(f) = c.borrow().as_ref() {
            unsafe {
                let _ = SetWindowPos(
                    f.hwnd,
                    HWND_TOPMOST,
                    f.win_x,
                    f.win_y,
                    FLYOUT_W,
                    FLYOUT_H,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        }
    });
}

fn render_snap_flyout() {
    FLYOUT_STATE.with(|c| {
        let b = c.borrow();
        let Some(f) = b.as_ref() else { return };
        if !f.visible || f.hwnd.0.is_null() {
            return;
        }
        let Some(mut surf) = AlphaSurface::new(FLYOUT_W, FLYOUT_H) else { return };
        surf.clear(0);
        surf.fill_rounded_rect(0, 0, FLYOUT_W, FLYOUT_H, 10, 248, 30, 32, 38);
        surf.draw_rounded_rect_outline(0, 0, FLYOUT_W, FLYOUT_H, 10, 185, 92, 98, 112);

        let font_hdr = create_ui_font(12, true, false);
        let font_num = create_ui_font(13, true, false);
        surf.draw_text(
            "FancyZones — Encajar ventana",
            12,
            6,
            FLYOUT_W - 24,
            18,
            font_hdr,
            195,
            205,
            220,
            (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
        );

        for pass in 0..2 {
            let want_flt = pass == 1;
            for (i, rc) in f.mini_rects.iter().enumerate() {
                let is_flt = f.zone_floating.get(i).copied().unwrap_or(false);
                if is_flt != want_flt {
                    continue;
                }
                let is_hov = f.hovered_idx == Some(i);
                let (r, g, b_col) = if is_flt {
                    if is_hov { (138, 82, 224) } else { (88, 56, 152) }
                } else if is_hov {
                    (0, 130, 232)
                } else {
                    (58, 66, 82)
                };
                let alpha = if is_flt && !is_hov { 215 } else { 255 };
                surf.fill_rounded_rect(
                    rc.left,
                    rc.top,
                    rc.right - rc.left,
                    rc.bottom - rc.top,
                    5,
                    alpha,
                    r,
                    g,
                    b_col,
                );
                let (br, bg, bb) = if is_flt {
                    (220, 175, 255)
                } else if is_hov {
                    (140, 210, 255)
                } else {
                    (115, 128, 148)
                };
                surf.draw_rounded_rect_outline(
                    rc.left,
                    rc.top,
                    rc.right - rc.left,
                    rc.bottom - rc.top,
                    5,
                    220,
                    br,
                    bg,
                    bb,
                );
                surf.draw_text(
                    &format!("{}", i + 1),
                    rc.left,
                    rc.top,
                    rc.right - rc.left,
                    rc.bottom - rc.top,
                    font_num,
                    255,
                    255,
                    255,
                    (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
                );
            }
        }

        unsafe {
            let _ = DeleteObject(font_hdr);
            let _ = DeleteObject(font_num);
        }
        surf.present(f.hwnd, f.win_x, f.win_y);
    });
}

fn flyout_hit_index(f: &FlyoutState, x: i32, y: i32) -> Option<usize> {
    for (i, rc) in f.mini_rects.iter().enumerate().rev() {
        if f.zone_floating.get(i).copied().unwrap_or(false)
            && x >= rc.left
            && x <= rc.right
            && y >= rc.top
            && y <= rc.bottom
        {
            return Some(i);
        }
    }
    for (i, rc) in f.mini_rects.iter().enumerate().rev() {
        if x >= rc.left && x <= rc.right && y >= rc.top && y <= rc.bottom {
            return Some(i);
        }
    }
    None
}

unsafe extern "system" fn flyout_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let changed = FLYOUT_STATE.with(|c| {
                let mut b = c.borrow_mut();
                let Some(f) = b.as_mut() else { return false };
                f.leave_ticks = 0;
                let h = flyout_hit_index(f, x, y);
                if f.hovered_idx != h {
                    f.hovered_idx = h;
                    true
                } else {
                    false
                }
            });
            if changed {
                render_snap_flyout();
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let snap_cmd = FLYOUT_STATE.with(|c| {
                let b = c.borrow();
                let f = b.as_ref()?;
                let idx = flyout_hit_index(f, x, y)?;
                let target = f.target_hwnd?;
                let rc = *f.zones.get(idx)?;
                Some((target, rc))
            });
            hide_snap_flyout();
            if let Some((target, rc)) = snap_cmd {
                snap_window_to_rect(target, &rc);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wparam.0 as u16 == VK_ESCAPE.0 {
                hide_snap_flyout();
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

// ============================================================================
// Versatile Per-Monitor FancyZones Editor
// ============================================================================

/// Moves a shared boundary `old_val` -> `new_val` for `selected_idx` and adapts all neighbor zones
/// that shared that exact edge (within tolerance 0.015). If there is no neighbor on that side,
/// allows expanding all the way to the monitor edge (0.0 or 1.0).
fn adjust_zone_edge(zones: &mut [ZoneNorm], selected_idx: usize, side: EdgeSide, target_norm: f32) {
    let min_span = 0.08_f32;
    let tol = 0.015_f32;
    let z = zones[selected_idx].clone();

    if z.is_floating {
        let mut zn = z;
        match side {
            EdgeSide::Left => zn.left = target_norm.clamp(0.0, zn.right - min_span),
            EdgeSide::Right => zn.right = target_norm.clamp(zn.left + min_span, 1.0),
            EdgeSide::Top => zn.top = target_norm.clamp(0.0, zn.bottom - min_span),
            EdgeSide::Bottom => zn.bottom = target_norm.clamp(zn.top + min_span, 1.0),
            _ => {}
        }
        zones[selected_idx] = zn;
        return;
    }

    let (old_val, min_lim, max_lim) = match side {
        EdgeSide::Left => {
            let neighbor_min = zones
                .iter()
                .enumerate()
                .filter(|(i, nz)| *i != selected_idx && !nz.is_floating && (nz.right - z.left).abs() < tol)
                .map(|(_, nz)| nz.left + min_span)
                .fold(0.0_f32, f32::max);
            (z.left, neighbor_min, z.right - min_span)
        }
        EdgeSide::Right => {
            let neighbor_max = zones
                .iter()
                .enumerate()
                .filter(|(i, nz)| *i != selected_idx && !nz.is_floating && (nz.left - z.right).abs() < tol)
                .map(|(_, nz)| nz.right - min_span)
                .fold(1.0_f32, f32::min);
            (z.right, z.left + min_span, neighbor_max)
        }
        EdgeSide::Top => {
            let neighbor_min = zones
                .iter()
                .enumerate()
                .filter(|(i, nz)| *i != selected_idx && !nz.is_floating && (nz.bottom - z.top).abs() < tol)
                .map(|(_, nz)| nz.top + min_span)
                .fold(0.0_f32, f32::max);
            (z.top, neighbor_min, z.bottom - min_span)
        }
        EdgeSide::Bottom => {
            let neighbor_max = zones
                .iter()
                .enumerate()
                .filter(|(i, nz)| *i != selected_idx && !nz.is_floating && (nz.top - z.bottom).abs() < tol)
                .map(|(_, nz)| nz.bottom - min_span)
                .fold(1.0_f32, f32::min);
            (z.bottom, z.top + min_span, neighbor_max)
        }
        _ => return,
    };

    let mut new_val = target_norm.clamp(min_lim, max_lim.max(min_lim));
    if min_lim <= 0.001 && new_val < 0.015 {
        new_val = 0.0;
    }
    if max_lim >= 0.999 && new_val > 0.985 {
        new_val = 1.0;
    }

    for (i, zone) in zones.iter_mut().enumerate() {
        match side {
            EdgeSide::Left | EdgeSide::Right => {
                if i == selected_idx {
                    if side == EdgeSide::Left {
                        zone.left = new_val;
                    } else {
                        zone.right = new_val;
                    }
                } else {
                    if (zone.right - old_val).abs() < tol && (new_val - zone.left) >= min_span {
                        zone.right = new_val;
                    }
                    if (zone.left - old_val).abs() < tol && (zone.right - new_val) >= min_span {
                        zone.left = new_val;
                    }
                }
            }
            EdgeSide::Top | EdgeSide::Bottom => {
                if i == selected_idx {
                    if side == EdgeSide::Top {
                        zone.top = new_val;
                    } else {
                        zone.bottom = new_val;
                    }
                } else {
                    if (zone.bottom - old_val).abs() < tol && (new_val - zone.top) >= min_span {
                        zone.bottom = new_val;
                    }
                    if (zone.top - old_val).abs() < tol && (zone.bottom - new_val) >= min_span {
                        zone.top = new_val;
                    }
                }
            }
            _ => {}
        }
    }
}

fn apply_zone_pixel_width(zones: &mut [ZoneNorm], idx: usize, target_px: i32, work: &RECT, spacing: i32) {
    let mon_w = (work.right - work.left).max(1) as f32;
    let z = &zones[idx];
    let left_gap = if z.left <= 0.001 { spacing } else { spacing / 2 };
    let right_gap = if z.right >= 0.999 { spacing } else { spacing / 2 };
    let desired_norm_w = (target_px + left_gap + right_gap) as f32 / mon_w;
    if z.right < 0.995 {
        adjust_zone_edge(zones, idx, EdgeSide::Right, z.left + desired_norm_w);
    } else if z.left > 0.005 {
        adjust_zone_edge(zones, idx, EdgeSide::Left, z.right - desired_norm_w);
    }
}

fn apply_zone_pixel_height(zones: &mut [ZoneNorm], idx: usize, target_px: i32, work: &RECT, spacing: i32) {
    let mon_h = (work.bottom - work.top).max(1) as f32;
    let z = &zones[idx];
    let top_gap = if z.top <= 0.001 { spacing } else { spacing / 2 };
    let bot_gap = if z.bottom >= 0.999 { spacing } else { spacing / 2 };
    let desired_norm_h = (target_px + top_gap + bot_gap) as f32 / mon_h;
    if z.bottom < 0.995 {
        adjust_zone_edge(zones, idx, EdgeSide::Bottom, z.top + desired_norm_h);
    } else if z.top > 0.005 {
        adjust_zone_edge(zones, idx, EdgeSide::Top, z.bottom - desired_norm_h);
    }
}

pub fn open_zone_editor(main_hwnd: HWND, config: &AppConfig) {
    EDITOR_STATE.with(|cell| {
        if let Some(st) = cell.borrow_mut().take() {
            unsafe {
                if !st.ident_hwnd.0.is_null() {
                    let _ = DestroyWindow(st.ident_hwnd);
                }
                let _ = DestroyWindow(st.hwnd);
            }
        }
    });

    let class_name = "RustPowerToys_FZEditor";
    let ident_class = "RustPowerToys_FZIdent";
    let _ = register_window_class(class_name, Some(fz_editor_wnd_proc), IDC_ARROW);
    let _ = register_window_class(ident_class, Some(overlay_wnd_proc), IDC_ARROW);

    let mon = primary_monitor_work_rect();
    let win_x = mon.left + (mon.right - mon.left - ED_W) / 2;
    let win_y = mon.top + (mon.bottom - mon.top - ED_H) / 2;

    let wide_class = to_wide(class_name);
    let wide_title = to_wide("FancyZones — Editor de zonas");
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

    let wide_ident = to_wide(ident_class);
    let wide_ident_title = to_wide("MonitorIdent");
    let ident_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT,
            PCWSTR(wide_ident.as_ptr()),
            PCWSTR(wide_ident_title.as_ptr()),
            WS_POPUP,
            0,
            0,
            IDENT_W,
            IDENT_H,
            HWND::default(),
            HMENU::default(),
            None,
            None,
        )
        .unwrap_or_default()
    };

    let mut monitors = get_all_monitors();
    if monitors.is_empty() {
        monitors.push(MonitorRects {
            key: "DEFAULT".to_string(),
            friendly_name: "Monitor Principal".to_string(),
            is_primary: true,
            bounds: mon,
            work: mon,
        });
    }

    let first_cfg = config.config_for_monitor(&monitors[0].key);
    let working_zones = first_cfg.active_zones();

    let presets = [
        (LayoutPreset::None, "Ninguna"),
        (LayoutPreset::Columns3, "3 Columnas"),
        (LayoutPreset::Rows2, "2 Filas"),
        (LayoutPreset::Grid2x2, "2 × 2"),
        (LayoutPreset::PriorityGrid, "Prioritario"),
        (LayoutPreset::LeftPlus2Right, "1 + 2"),
        (LayoutPreset::Custom, "Personalizado"),
    ];
    let mut preset_btns = Vec::new();
    for (i, (p, label)) in presets.into_iter().enumerate() {
        let bx = 24 + (i as i32) * 157;
        preset_btns.push((
            RECT { left: bx, top: 94, right: bx + 148, bottom: 130 },
            p,
            label,
        ));
    }

    EDITOR_STATE.with(|cell| {
        *cell.borrow_mut() = Some(EditorState {
            hwnd,
            ident_hwnd,
            main_hwnd,
            win_x,
            win_y,
            config: config.clone(),
            monitors,
            active_mon_idx: 0,
            mon_cfg: first_cfg,
            working_zones,
            selected_zone: Some(0),
            hovered: EdHit::None,
            pressed: EdHit::None,
            dragging_edge: None,
            dragging_floating: None,
            editing_dim: None,
            dim_buffer: String::new(),
            saved_ticks: 0,
            monitor_tab_rects: Vec::new(),
            preset_btns,
            preview_rect: RECT { left: 24, top: 146, right: ED_W - 24, bottom: ED_H - 180 },
            zone_preview_rects: Vec::new(),
            handle_rects: Vec::new(),
            close_rect: RECT { left: ED_W - 46, top: 10, right: ED_W - 10, bottom: 40 },
            spacing_minus_rect: RECT { left: 108, top: ED_H - 160, right: 138, bottom: ED_H - 126 },
            spacing_plus_rect: RECT { left: 196, top: ED_H - 160, right: 226, bottom: ED_H - 126 },
            dock_minus_rect: RECT { left: 320, top: ED_H - 160, right: 350, bottom: ED_H - 126 },
            dock_plus_rect: RECT { left: 408, top: ED_H - 160, right: 438, bottom: ED_H - 126 },
            width_minus_rect: RECT { left: 514, top: ED_H - 160, right: 544, bottom: ED_H - 126 },
            width_input_rect: RECT { left: 548, top: ED_H - 160, right: 632, bottom: ED_H - 126 },
            width_plus_rect: RECT { left: 636, top: ED_H - 160, right: 666, bottom: ED_H - 126 },
            height_minus_rect: RECT { left: 732, top: ED_H - 160, right: 762, bottom: ED_H - 126 },
            height_input_rect: RECT { left: 766, top: ED_H - 160, right: 850, bottom: ED_H - 126 },
            height_plus_rect: RECT { left: 854, top: ED_H - 160, right: 884, bottom: ED_H - 126 },
            split_h_rect: RECT { left: 24, top: ED_H - 110, right: 132, bottom: ED_H - 72 },
            split_v_rect: RECT { left: 142, top: ED_H - 110, right: 250, bottom: ED_H - 72 },
            delete_rect: RECT { left: 260, top: ED_H - 110, right: 368, bottom: ED_H - 72 },
            reset_rect: RECT { left: 378, top: ED_H - 110, right: 486, bottom: ED_H - 72 },
            drag_hotkey_rect: RECT { left: 498, top: ED_H - 110, right: 738, bottom: ED_H - 72 },
            add_floating_rect: RECT { left: 750, top: ED_H - 110, right: 904, bottom: ED_H - 72 },
            max_hover_rect: RECT { left: 916, top: ED_H - 110, right: 1116, bottom: ED_H - 72 },
            apply_rect: RECT { left: 916, top: ED_H - 58, right: 1116, bottom: ED_H - 20 },
        });
    });

    render_fz_editor();
    render_monitor_ident();
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

fn render_monitor_ident() {
    EDITOR_STATE.with(|cell| {
        let borrow = cell.borrow();
        let Some(st) = borrow.as_ref() else { return };
        if st.ident_hwnd.0.is_null() {
            return;
        }
        let mon = &st.monitors[st.active_mon_idx];
        let Some(mut surf) = AlphaSurface::new(IDENT_W, IDENT_H) else { return };
        surf.clear(0);
        surf.fill_rounded_rect(0, 0, IDENT_W, IDENT_H, 12, 240, 26, 28, 34);
        surf.draw_rounded_rect_outline(0, 0, IDENT_W, IDENT_H, 12, 220, 0, 145, 255);

        let font_big = create_ui_font(46, true, false);
        let font_name = create_ui_font(14, false, true);

        surf.draw_text(
            &format!("{}", st.active_mon_idx + 1),
            0,
            10,
            IDENT_W,
            64,
            font_big,
            255,
            255,
            255,
            (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
        );
        let sub = if mon.is_primary {
            format!("{} (Principal)", mon.friendly_name)
        } else {
            mon.friendly_name.clone()
        };
        surf.draw_text(
            &sub,
            12,
            78,
            IDENT_W - 24,
            34,
            font_name,
            205,
            222,
            245,
            (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
        );

        unsafe {
            let _ = DeleteObject(font_big);
            let _ = DeleteObject(font_name);
        }

        let x = mon.work.right - IDENT_W - 22;
        let y = mon.work.bottom - IDENT_H - 22;
        surf.present(st.ident_hwnd, x, y);
        unsafe {
            let _ = SetWindowPos(st.ident_hwnd, HWND_TOPMOST, x, y, IDENT_W, IDENT_H, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
    });
}

fn save_current_mon_to_config(st: &mut EditorState) {
    if st.mon_cfg.active_preset == LayoutPreset::Custom {
        st.mon_cfg.custom_zones = st.working_zones.clone();
    }
    let key = st.monitors[st.active_mon_idx].key.clone();
    st.config.set_monitor_config(key, st.mon_cfg.clone());
}

fn render_fz_editor() {
    EDITOR_STATE.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(st) = borrow.as_mut() else { return };
        let Some(mut surf) = AlphaSurface::new(ED_W, ED_H) else { return };

        surf.clear(0);
        surf.fill_rounded_rect(0, 0, ED_W, ED_H, 12, 246, 30, 30, 34);
        surf.fill_rounded_rect(1, 1, ED_W - 2, 78, 11, 255, 24, 24, 28);
        surf.fill_rect(1, 66, ED_W - 2, 14, 255, 24, 24, 28);
        surf.draw_rounded_rect_outline(0, 0, ED_W, ED_H, 12, 165, 95, 95, 105);

        let font_title = create_ui_font(18, true, false);
        let font_btn = create_ui_font(14, false, true);
        let font_sub = create_ui_font(14, false, false);
        let font_num = create_ui_font(24, true, false);

        surf.fill_rounded_rect(20, 14, 14, 14, 4, 255, 56, 178, 248);
        surf.draw_text(
            &format!("FancyZones — {}", drag_mods_label(st.config.fancyzones_drag_mods)),
            42,
            8,
            460,
            28,
            font_title,
            240,
            240,
            245,
            (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
        );

        let cr = st.close_rect;
        if st.hovered == EdHit::CloseBtn {
            surf.fill_rounded_rect(cr.left, cr.top, cr.right - cr.left, cr.bottom - cr.top, 6, 255, 196, 43, 43);
        }
        surf.draw_text(
            "✕",
            cr.left,
            cr.top,
            cr.right - cr.left,
            cr.bottom - cr.top,
            font_btn,
            245,
            245,
            245,
            (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
        );

        // Monitor tabs
        st.monitor_tab_rects.clear();
        for (i, m) in st.monitors.iter().enumerate() {
            let mw = m.bounds.right - m.bounds.left;
            let mh = m.bounds.bottom - m.bounds.top;
            let tx = 20 + (i as i32) * 204;
            let rc = RECT { left: tx, top: 46, right: tx + 196, bottom: 78 };
            let is_act = st.active_mon_idx == i;
            let is_hov = st.hovered == EdHit::MonitorTab(i);
            surf.fill_rounded_rect(
                rc.left,
                rc.top,
                rc.right - rc.left,
                rc.bottom - rc.top,
                7,
                255,
                if is_act { 0 } else if is_hov { 62 } else { 44 },
                if is_act { 120 } else if is_hov { 62 } else { 44 },
                if is_act { 212 } else if is_hov { 70 } else { 52 },
            );
            let lbl = if m.is_primary {
                format!("Mon {}* ({}×{})", i + 1, mw, mh)
            } else {
                format!("Mon {} ({}×{})", i + 1, mw, mh)
            };
            surf.draw_text(
                &lbl,
                rc.left + 6,
                rc.top,
                rc.right - rc.left - 12,
                rc.bottom - rc.top,
                font_sub,
                245,
                245,
                250,
                (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
            );
            st.monitor_tab_rects.push(rc);
        }

        // Preset buttons
        for (i, (rc, preset, label)) in st.preset_btns.iter().enumerate() {
            let is_act = st.mon_cfg.active_preset == *preset;
            let is_hov = st.hovered == EdHit::PresetBtn(i);
            surf.fill_rounded_rect(
                rc.left,
                rc.top,
                rc.right - rc.left,
                rc.bottom - rc.top,
                7,
                255,
                if is_act { 0 } else if is_hov { 64 } else { 46 },
                if is_act { 120 } else if is_hov { 64 } else { 46 },
                if is_act { 212 } else if is_hov { 74 } else { 54 },
            );
            surf.draw_text(
                label,
                rc.left,
                rc.top,
                rc.right - rc.left,
                rc.bottom - rc.top,
                font_btn,
                245,
                245,
                250,
                (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
            );
        }

        // Preview canvas (proportional to active monitor work area)
        let pr = st.preview_rect;
        surf.fill_rounded_rect(pr.left, pr.top, pr.right - pr.left, pr.bottom - pr.top, 8, 255, 18, 18, 22);
        surf.draw_rounded_rect_outline(pr.left, pr.top, pr.right - pr.left, pr.bottom - pr.top, 8, 130, 80, 80, 92);

        let mon_work = st.mon_cfg.effective_work(st.monitors[st.active_mon_idx].work);
        let mon_w = (mon_work.right - mon_work.left).max(1) as f32;
        let mon_h = (mon_work.bottom - mon_work.top).max(1) as f32;
        let box_w = (pr.right - pr.left - 16) as f32;
        let box_h = (pr.bottom - pr.top - 16) as f32;
        let scale = (box_w / mon_w).min(box_h / mon_h);
        let draw_w = (mon_w * scale).round() as i32;
        let draw_h = (mon_h * scale).round() as i32;
        let dx0 = pr.left + ((pr.right - pr.left) - draw_w) / 2;
        let dy0 = pr.top + ((pr.bottom - pr.top) - draw_h) / 2;
        let mon_canvas = RECT { left: dx0, top: dy0, right: dx0 + draw_w, bottom: dy0 + draw_h };
        surf.fill_rounded_rect(dx0, dy0, draw_w, draw_h, 6, 255, 26, 27, 32);

        let preview_gap = ((st.mon_cfg.zone_spacing as f32 * scale).round() as i32).max(2);
        st.zone_preview_rects = compute_zone_rects(&mon_canvas, &st.working_zones, preview_gap);
        let real_rects = compute_zone_rects(&mon_work, &st.working_zones, st.mon_cfg.zone_spacing);

        if st.working_zones.is_empty() {
            surf.draw_text(
                "Sin zonas en este monitor (opción 'Ninguna' activa)",
                dx0 + 16,
                dy0,
                draw_w - 32,
                draw_h,
                font_title,
                165,
                170,
                182,
                (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
            );
        }

        let draw_one_zone = |surf: &mut AlphaSurface, i: usize, zrc: &RECT| {
            let is_sel = st.selected_zone == Some(i);
            let is_hov = st.hovered == EdHit::Zone(i);
            let is_float = st.working_zones.get(i).is_some_and(|z| z.is_floating);
            let (zr, zg, zb) = if is_float {
                if is_sel { (112, 68, 198) } else if is_hov { (86, 62, 146) } else { (68, 52, 118) }
            } else if is_sel {
                (0, 102, 184)
            } else if is_hov {
                (64, 74, 92)
            } else {
                (48, 55, 68)
            };
            let za = if is_float && !is_sel { 225 } else { 255 };
            surf.fill_rounded_rect(zrc.left, zrc.top, zrc.right - zrc.left, zrc.bottom - zrc.top, 6, za, zr, zg, zb);
            surf.draw_rounded_rect_outline(
                zrc.left,
                zrc.top,
                zrc.right - zrc.left,
                zrc.bottom - zrc.top,
                6,
                if is_sel || is_float { 240 } else { 120 },
                if is_float { 195 } else if is_sel { 110 } else { 120 },
                if is_float { 155 } else if is_sel { 200 } else { 130 },
                255,
            );

            let rrc = real_rects[i];
            let rw = rrc.right - rrc.left;
            let rh = rrc.bottom - rrc.top;
            let mid_y = (zrc.top + zrc.bottom) / 2;
            let label = if is_float { format!("{} · Flotante", i + 1) } else { format!("{}", i + 1) };
            surf.draw_text(
                &label,
                zrc.left,
                mid_y - 20,
                zrc.right - zrc.left,
                24,
                font_num,
                255,
                255,
                255,
                (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
            );
            surf.draw_text(
                &format!("{} × {} px", rw, rh),
                zrc.left + 4,
                mid_y + 4,
                zrc.right - zrc.left - 8,
                18,
                font_sub,
                215,
                230,
                245,
                (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
            );
        };

        // Render tiled zones first, then floating zones on top
        for (i, zrc) in st.zone_preview_rects.iter().enumerate() {
            if !st.working_zones.get(i).is_some_and(|z| z.is_floating) {
                draw_one_zone(&mut surf, i, zrc);
            }
        }
        for (i, zrc) in st.zone_preview_rects.iter().enumerate() {
            if st.working_zones.get(i).is_some_and(|z| z.is_floating) {
                draw_one_zone(&mut surf, i, zrc);
            }
        }

        // Draw all 4 side arrow handles + 4 corner handles on the selected zone
        st.handle_rects.clear();
        if let Some(sel) = st.selected_zone {
            if let Some(zrc) = st.zone_preview_rects.get(sel) {
                let mid_x = (zrc.left + zrc.right) / 2;
                let mid_y = (zrc.top + zrc.bottom) / 2;
                let edges = [
                    (EdgeSide::Left, RECT { left: zrc.left - 13, top: mid_y - 13, right: zrc.left + 13, bottom: mid_y + 13 }, "◄►"),
                    (EdgeSide::Right, RECT { left: zrc.right - 13, top: mid_y - 13, right: zrc.right + 13, bottom: mid_y + 13 }, "◄►"),
                    (EdgeSide::Top, RECT { left: mid_x - 13, top: zrc.top - 13, right: mid_x + 13, bottom: zrc.top + 13 }, "▲▼"),
                    (EdgeSide::Bottom, RECT { left: mid_x - 13, top: zrc.bottom - 13, right: mid_x + 13, bottom: zrc.bottom + 13 }, "▲▼"),
                    (EdgeSide::TopLeft, RECT { left: zrc.left - 11, top: zrc.top - 11, right: zrc.left + 11, bottom: zrc.top + 11 }, "↖"),
                    (EdgeSide::TopRight, RECT { left: zrc.right - 11, top: zrc.top - 11, right: zrc.right + 11, bottom: zrc.top + 11 }, "↗"),
                    (EdgeSide::BottomLeft, RECT { left: zrc.left - 11, top: zrc.bottom - 11, right: zrc.left + 11, bottom: zrc.bottom + 11 }, "↙"),
                    (EdgeSide::BottomRight, RECT { left: zrc.right - 11, top: zrc.bottom - 11, right: zrc.right + 11, bottom: zrc.bottom + 11 }, "↘"),
                ];
                for (side, hrc, glyph) in edges {
                    let is_h = st.hovered == EdHit::EdgeHandle(side) || st.dragging_edge == Some(side);
                    surf.fill_rounded_rect(
                        hrc.left,
                        hrc.top,
                        hrc.right - hrc.left,
                        hrc.bottom - hrc.top,
                        6,
                        255,
                        if is_h { 0 } else { 42 },
                        if is_h { 150 } else { 48 },
                        if is_h { 255 } else { 60 },
                    );
                    surf.draw_rounded_rect_outline(hrc.left, hrc.top, hrc.right - hrc.left, hrc.bottom - hrc.top, 6, 225, 205, 228, 255);
                    surf.draw_text(
                        glyph,
                        hrc.left,
                        hrc.top,
                        hrc.right - hrc.left,
                        hrc.bottom - hrc.top,
                        font_sub,
                        255,
                        255,
                        255,
                        (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
                    );
                    st.handle_rects.push((side, hrc));
                }
            }
        }

        // Row: Spacing, Width (px), Height (px)
        let draw_btn = |surf: &mut AlphaSurface, rc: RECT, txt: &str, hov: bool, accent: Option<[u8; 3]>| {
            let (r, g, b) = if let Some(ac) = accent {
                if hov {
                    ((ac[0] as u16 + 22).min(255) as u8, (ac[1] as u16 + 22).min(255) as u8, (ac[2] as u16 + 22).min(255) as u8)
                } else {
                    (ac[0], ac[1], ac[2])
                }
            } else if hov {
                (68, 68, 78)
            } else {
                (48, 48, 56)
            };
            surf.fill_rounded_rect(rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, 6, 255, r, g, b);
            surf.draw_text(txt, rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, font_btn, 245, 245, 250, (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);
        };

        let ry_dim = ED_H - 160;
        surf.draw_text("Espacio:", 24, ry_dim, 80, 34, font_sub, 205, 210, 220, (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);
        draw_btn(&mut surf, st.spacing_minus_rect, "-", st.hovered == EdHit::SpacingMinus, None);
        surf.draw_text(&format!("{} px", st.mon_cfg.zone_spacing), 138, ry_dim, 58, 34, font_btn, 245, 245, 250, (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);
        draw_btn(&mut surf, st.spacing_plus_rect, "+", st.hovered == EdHit::SpacingPlus, None);

        surf.draw_text("Dock inf:", 244, ry_dim, 74, 34, font_sub, 205, 210, 220, (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);
        draw_btn(&mut surf, st.dock_minus_rect, "-", st.hovered == EdHit::DockMinus, None);
        surf.draw_text(&format!("{} px", st.mon_cfg.dock_margin_bottom), 350, ry_dim, 58, 34, font_btn, 245, 245, 250, (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);
        draw_btn(&mut surf, st.dock_plus_rect, "+", st.hovered == EdHit::DockPlus, None);

        let (sel_w_px, sel_h_px) = st
            .selected_zone
            .and_then(|i| real_rects.get(i))
            .map(|r| (r.right - r.left, r.bottom - r.top))
            .unwrap_or((0, 0));

        surf.draw_text("Ancho:", 456, ry_dim, 54, 34, font_sub, 205, 210, 220, (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);
        draw_btn(&mut surf, st.width_minus_rect, "-", st.hovered == EdHit::WidthMinus, None);
        let w_edit = st.editing_dim == Some(1);
        let w_txt = if w_edit { format!("{}|", st.dim_buffer) } else { format!("{} px", sel_w_px) };
        surf.fill_rounded_rect(st.width_input_rect.left, st.width_input_rect.top, 84, 34, 6, 255, if w_edit { 42 } else { 38 }, if w_edit { 58 } else { 38 }, if w_edit { 90 } else { 44 });
        surf.draw_rounded_rect_outline(st.width_input_rect.left, st.width_input_rect.top, 84, 34, 6, if w_edit || st.hovered == EdHit::WidthInput { 220 } else { 110 }, 80, 160, 245);
        surf.draw_text(&w_txt, st.width_input_rect.left, st.width_input_rect.top, 84, 34, font_btn, 248, 248, 252, (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);
        draw_btn(&mut surf, st.width_plus_rect, "+", st.hovered == EdHit::WidthPlus, None);

        surf.draw_text("Alto:", 684, ry_dim, 44, 34, font_sub, 205, 210, 220, (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);
        draw_btn(&mut surf, st.height_minus_rect, "-", st.hovered == EdHit::HeightMinus, None);
        let h_edit = st.editing_dim == Some(2);
        let h_txt = if h_edit { format!("{}|", st.dim_buffer) } else { format!("{} px", sel_h_px) };
        surf.fill_rounded_rect(st.height_input_rect.left, st.height_input_rect.top, 84, 34, 6, 255, if h_edit { 42 } else { 38 }, if h_edit { 58 } else { 38 }, if h_edit { 90 } else { 44 });
        surf.draw_rounded_rect_outline(st.height_input_rect.left, st.height_input_rect.top, 84, 34, 6, if h_edit || st.hovered == EdHit::HeightInput { 220 } else { 110 }, 80, 160, 245);
        surf.draw_text(&h_txt, st.height_input_rect.left, st.height_input_rect.top, 84, 34, font_btn, 248, 248, 252, (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);
        draw_btn(&mut surf, st.height_plus_rect, "+", st.hovered == EdHit::HeightPlus, None);

        // Action row
        draw_btn(&mut surf, st.split_h_rect, "Dividir H", st.hovered == EdHit::SplitH, None);
        draw_btn(&mut surf, st.split_v_rect, "Dividir V", st.hovered == EdHit::SplitV, None);
        draw_btn(&mut surf, st.delete_rect, "Eliminar", st.hovered == EdHit::DeleteZone, Some([150, 44, 44]));
        draw_btn(&mut surf, st.reset_rect, "Reiniciar", st.hovered == EdHit::ResetBtn, None);
        draw_btn(&mut surf, st.drag_hotkey_rect, &format!("Atajo: {}", drag_mods_label(st.config.fancyzones_drag_mods)), st.hovered == EdHit::DragHotkeyBtn, None);
        draw_btn(&mut surf, st.add_floating_rect, "+ Flotante", st.hovered == EdHit::AddFloating, Some([112, 68, 198]));
        let mh_on = st.config.fancyzones_max_hover;
        draw_btn(
            &mut surf,
            st.max_hover_rect,
            if mh_on { "Hover Max: ON" } else { "Hover Max: OFF" },
            st.hovered == EdHit::MaxHoverToggle,
            if mh_on { Some([34, 148, 86]) } else { None },
        );
        let apply_accent = if st.saved_ticks > 0 { [40, 165, 92] } else { [0, 120, 212] };
        let apply_label = if st.saved_ticks > 0 { "✓ Guardado" } else { "Aplicar y guardar" };
        draw_btn(&mut surf, st.apply_rect, apply_label, st.hovered == EdHit::ApplyBtn, Some(apply_accent));

        if st.saved_ticks > 0 {
            surf.fill_rounded_rect(ED_W - 456, ED_H - 54, 220, 36, 7, 255, 30, 72, 46);
            surf.draw_rounded_rect_outline(ED_W - 456, ED_H - 54, 220, 36, 7, 220, 75, 210, 128);
            surf.draw_text(
                "✓ Configuración guardada",
                ED_W - 456,
                ED_H - 54,
                220,
                36,
                font_btn,
                235,
                255,
                240,
                (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
            );
        }

        surf.draw_text(
            "Tip: Arrastra las flechas laterales (◄► ▲▼) o las esquinas (↖ ↗ ↙ ↘) para redimensionar",
            24,
            ED_H - 46,
            660,
            26,
            font_sub,
            195,
            200,
            212,
            (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
        );

        unsafe {
            let _ = DeleteObject(font_title);
            let _ = DeleteObject(font_btn);
            let _ = DeleteObject(font_sub);
            let _ = DeleteObject(font_num);
        }

        surf.present(st.hwnd, st.win_x, st.win_y);
    });
}

fn hit_test_editor(st: &EditorState, x: i32, y: i32) -> EdHit {
    let in_rc = |rc: &RECT| x >= rc.left && x <= rc.right && y >= rc.top && y <= rc.bottom;
    if in_rc(&st.close_rect) {
        return EdHit::CloseBtn;
    }
    for (side, rc) in &st.handle_rects {
        if in_rc(rc) {
            return EdHit::EdgeHandle(*side);
        }
    }
    for (i, rc) in st.monitor_tab_rects.iter().enumerate() {
        if in_rc(rc) {
            return EdHit::MonitorTab(i);
        }
    }
    for (i, (rc, _, _)) in st.preset_btns.iter().enumerate() {
        if in_rc(rc) {
            return EdHit::PresetBtn(i);
        }
    }
    if in_rc(&st.spacing_minus_rect) { return EdHit::SpacingMinus; }
    if in_rc(&st.spacing_plus_rect) { return EdHit::SpacingPlus; }
    if in_rc(&st.dock_minus_rect) { return EdHit::DockMinus; }
    if in_rc(&st.dock_plus_rect) { return EdHit::DockPlus; }
    if in_rc(&st.width_minus_rect) { return EdHit::WidthMinus; }
    if in_rc(&st.width_input_rect) { return EdHit::WidthInput; }
    if in_rc(&st.width_plus_rect) { return EdHit::WidthPlus; }
    if in_rc(&st.height_minus_rect) { return EdHit::HeightMinus; }
    if in_rc(&st.height_input_rect) { return EdHit::HeightInput; }
    if in_rc(&st.height_plus_rect) { return EdHit::HeightPlus; }
    if in_rc(&st.split_h_rect) { return EdHit::SplitH; }
    if in_rc(&st.split_v_rect) { return EdHit::SplitV; }
    if in_rc(&st.delete_rect) { return EdHit::DeleteZone; }
    if in_rc(&st.reset_rect) { return EdHit::ResetBtn; }
    if in_rc(&st.drag_hotkey_rect) { return EdHit::DragHotkeyBtn; }
    if in_rc(&st.add_floating_rect) { return EdHit::AddFloating; }
    if in_rc(&st.max_hover_rect) { return EdHit::MaxHoverToggle; }
    if in_rc(&st.apply_rect) { return EdHit::ApplyBtn; }
    // Hit-test floating zones on top first (reverse order)
    for (i, rc) in st.zone_preview_rects.iter().enumerate().rev() {
        if st.working_zones.get(i).is_some_and(|z| z.is_floating) && in_rc(rc) {
            return EdHit::Zone(i);
        }
    }
    for (i, rc) in st.zone_preview_rects.iter().enumerate().rev() {
        if in_rc(rc) {
            return EdHit::Zone(i);
        }
    }
    EdHit::None
}

fn commit_dim_edit(st: &mut EditorState) {
    let Some(which) = st.editing_dim.take() else { return };
    if let Ok(val) = st.dim_buffer.trim().parse::<i32>() {
        if let Some(idx) = st.selected_zone {
            if idx < st.working_zones.len() && val >= 80 {
                let work = st.mon_cfg.effective_work(st.monitors[st.active_mon_idx].work);
                if which == 1 {
                    apply_zone_pixel_width(&mut st.working_zones, idx, val, &work, st.mon_cfg.zone_spacing);
                } else {
                    apply_zone_pixel_height(&mut st.working_zones, idx, val, &work, st.mon_cfg.zone_spacing);
                }
                st.mon_cfg.active_preset = LayoutPreset::Custom;
            }
        }
    }
    st.dim_buffer.clear();
}

unsafe extern "system" fn fz_editor_wnd_proc(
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

                if let Some((idx, gx, gy)) = st.dragging_floating {
                    if idx < st.working_zones.len() {
                        let mon_work = st.mon_cfg.effective_work(st.monitors[st.active_mon_idx].work);
                        let pr = st.preview_rect;
                        let mon_w = (mon_work.right - mon_work.left).max(1) as f32;
                        let mon_h = (mon_work.bottom - mon_work.top).max(1) as f32;
                        let scale = ((pr.right - pr.left - 16) as f32 / mon_w).min((pr.bottom - pr.top - 16) as f32 / mon_h);
                        let draw_w = (mon_w * scale).round();
                        let draw_h = (mon_h * scale).round();
                        let dx0 = pr.left as f32 + ((pr.right - pr.left) as f32 - draw_w) * 0.5;
                        let dy0 = pr.top as f32 + ((pr.bottom - pr.top) as f32 - draw_h) * 0.5;
                        let nx = (x as f32 - dx0) / draw_w.max(1.0);
                        let ny = (y as f32 - dy0) / draw_h.max(1.0);
                        let z = &mut st.working_zones[idx];
                        let zw = z.right - z.left;
                        let zh = z.bottom - z.top;
                        let new_l = (nx - gx).clamp(0.0, (1.0 - zw).max(0.0));
                        let new_t = (ny - gy).clamp(0.0, (1.0 - zh).max(0.0));
                        z.left = new_l;
                        z.top = new_t;
                        z.right = new_l + zw;
                        z.bottom = new_t + zh;
                        st.mon_cfg.active_preset = LayoutPreset::Custom;
                        return true;
                    }
                }

                if let (Some(side), Some(sel)) = (st.dragging_edge, st.selected_zone) {
                    let mon_work = st.mon_cfg.effective_work(st.monitors[st.active_mon_idx].work);
                    let pr = st.preview_rect;
                    let mon_w = (mon_work.right - mon_work.left).max(1) as f32;
                    let mon_h = (mon_work.bottom - mon_work.top).max(1) as f32;
                    let scale = ((pr.right - pr.left - 16) as f32 / mon_w).min((pr.bottom - pr.top - 16) as f32 / mon_h);
                    let draw_w = (mon_w * scale).round();
                    let draw_h = (mon_h * scale).round();
                    let dx0 = pr.left as f32 + ((pr.right - pr.left) as f32 - draw_w) * 0.5;
                    let dy0 = pr.top as f32 + ((pr.bottom - pr.top) as f32 - draw_h) * 0.5;
                    let nx = (x as f32 - dx0) / draw_w.max(1.0);
                    let ny = (y as f32 - dy0) / draw_h.max(1.0);
                    match side {
                        EdgeSide::Left | EdgeSide::Right => adjust_zone_edge(&mut st.working_zones, sel, side, nx),
                        EdgeSide::Top | EdgeSide::Bottom => adjust_zone_edge(&mut st.working_zones, sel, side, ny),
                        EdgeSide::TopLeft => {
                            adjust_zone_edge(&mut st.working_zones, sel, EdgeSide::Left, nx);
                            adjust_zone_edge(&mut st.working_zones, sel, EdgeSide::Top, ny);
                        }
                        EdgeSide::TopRight => {
                            adjust_zone_edge(&mut st.working_zones, sel, EdgeSide::Right, nx);
                            adjust_zone_edge(&mut st.working_zones, sel, EdgeSide::Top, ny);
                        }
                        EdgeSide::BottomLeft => {
                            adjust_zone_edge(&mut st.working_zones, sel, EdgeSide::Left, nx);
                            adjust_zone_edge(&mut st.working_zones, sel, EdgeSide::Bottom, ny);
                        }
                        EdgeSide::BottomRight => {
                            adjust_zone_edge(&mut st.working_zones, sel, EdgeSide::Right, nx);
                            adjust_zone_edge(&mut st.working_zones, sel, EdgeSide::Bottom, ny);
                        }
                    }
                    st.mon_cfg.active_preset = LayoutPreset::Custom;
                    return true;
                }

                let hit = hit_test_editor(st, x, y);
                if st.hovered != hit {
                    st.hovered = hit;
                    true
                } else {
                    false
                }
            });
            if changed {
                render_fz_editor();
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let hit = EDITOR_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return EdHit::None };
                let h = hit_test_editor(st, x, y);
                st.pressed = h;
                if let EdHit::EdgeHandle(side) = h {
                    st.dragging_edge = Some(side);
                } else if let EdHit::Zone(idx) = h {
                    st.selected_zone = Some(idx);
                    if st.working_zones.get(idx).is_some_and(|z| z.is_floating) {
                        let mon_work = st.mon_cfg.effective_work(st.monitors[st.active_mon_idx].work);
                        let pr = st.preview_rect;
                        let mon_w = (mon_work.right - mon_work.left).max(1) as f32;
                        let mon_h = (mon_work.bottom - mon_work.top).max(1) as f32;
                        let scale = ((pr.right - pr.left - 16) as f32 / mon_w).min((pr.bottom - pr.top - 16) as f32 / mon_h);
                        let draw_w = (mon_w * scale).round();
                        let draw_h = (mon_h * scale).round();
                        let dx0 = pr.left as f32 + ((pr.right - pr.left) as f32 - draw_w) * 0.5;
                        let dy0 = pr.top as f32 + ((pr.bottom - pr.top) as f32 - draw_h) * 0.5;
                        let nx = (x as f32 - dx0) / draw_w.max(1.0);
                        let ny = (y as f32 - dy0) / draw_h.max(1.0);
                        let z = &st.working_zones[idx];
                        st.dragging_floating = Some((idx, nx - z.left, ny - z.top));
                    }
                }
                h
            });
            if hit == EdHit::None && y <= 40 {
                let _ = ReleaseCapture();
                SendMessageW(hwnd, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(0));
                let mut rc = RECT::default();
                if GetWindowRect(hwnd, &mut rc).is_ok() {
                    EDITOR_STATE.with(|cell| {
                        if let Some(st) = cell.borrow_mut().as_mut() {
                            st.win_x = rc.left;
                            st.win_y = rc.top;
                        }
                    });
                }
                return LRESULT(0);
            }
            render_fz_editor();
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut close_action: Option<(HWND, bool)> = None;

            EDITOR_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return };
                if st.dragging_edge.is_some() || st.dragging_floating.is_some() {
                    st.dragging_edge = None;
                    st.dragging_floating = None;
                    st.pressed = EdHit::None;
                    return;
                }
                let hit = hit_test_editor(st, x, y);
                let was = st.pressed;
                st.pressed = EdHit::None;
                if hit != was {
                    return;
                }
                if hit != EdHit::WidthInput && hit != EdHit::HeightInput {
                    commit_dim_edit(st);
                }

                match hit {
                    EdHit::CloseBtn => close_action = Some((st.main_hwnd, false)),
                    EdHit::MonitorTab(i) => {
                        if i < st.monitors.len() && i != st.active_mon_idx {
                            save_current_mon_to_config(st);
                            st.active_mon_idx = i;
                            st.mon_cfg = st.config.config_for_monitor(&st.monitors[i].key);
                            st.working_zones = st.mon_cfg.active_zones();
                            st.selected_zone = Some(0);
                        }
                    }
                    EdHit::PresetBtn(i) => {
                        if let Some((_, preset, _)) = st.preset_btns.get(i).cloned() {
                            st.mon_cfg.active_preset = preset.clone();
                            st.working_zones = if preset == LayoutPreset::Custom {
                                st.mon_cfg.custom_zones.clone()
                            } else {
                                preset_zones(&preset)
                            };
                            st.selected_zone = Some(0);
                        }
                    }
                    EdHit::Zone(i) => {
                        st.selected_zone = Some(i);
                    }
                    EdHit::SpacingMinus => {
                        st.mon_cfg.zone_spacing = (st.mon_cfg.zone_spacing - 4).max(0);
                    }
                    EdHit::SpacingPlus => {
                        st.mon_cfg.zone_spacing = (st.mon_cfg.zone_spacing + 4).min(48);
                    }
                    EdHit::DockMinus => {
                        st.mon_cfg.dock_margin_bottom = (st.mon_cfg.dock_margin_bottom - 8).max(0);
                    }
                    EdHit::DockPlus => {
                        st.mon_cfg.dock_margin_bottom = (st.mon_cfg.dock_margin_bottom + 8).min(240);
                    }
                    EdHit::WidthInput => {
                        st.editing_dim = Some(1);
                        st.dim_buffer.clear();
                    }
                    EdHit::HeightInput => {
                        st.editing_dim = Some(2);
                        st.dim_buffer.clear();
                    }
                    EdHit::WidthMinus | EdHit::WidthPlus => {
                        if let Some(idx) = st.selected_zone {
                            if idx < st.working_zones.len() {
                                let work = st.mon_cfg.effective_work(st.monitors[st.active_mon_idx].work);
                                let cur = compute_zone_rects(&work, &st.working_zones, st.mon_cfg.zone_spacing)[idx];
                                let delta = if hit == EdHit::WidthPlus { 24 } else { -24 };
                                apply_zone_pixel_width(&mut st.working_zones, idx, (cur.right - cur.left + delta).max(80), &work, st.mon_cfg.zone_spacing);
                                st.mon_cfg.active_preset = LayoutPreset::Custom;
                            }
                        }
                    }
                    EdHit::HeightMinus | EdHit::HeightPlus => {
                        if let Some(idx) = st.selected_zone {
                            if idx < st.working_zones.len() {
                                let work = st.mon_cfg.effective_work(st.monitors[st.active_mon_idx].work);
                                let cur = compute_zone_rects(&work, &st.working_zones, st.mon_cfg.zone_spacing)[idx];
                                let delta = if hit == EdHit::HeightPlus { 24 } else { -24 };
                                apply_zone_pixel_height(&mut st.working_zones, idx, (cur.bottom - cur.top + delta).max(80), &work, st.mon_cfg.zone_spacing);
                                st.mon_cfg.active_preset = LayoutPreset::Custom;
                            }
                        }
                    }
                    EdHit::SplitH => {
                        if let Some(idx) = st.selected_zone {
                            if idx < st.working_zones.len() && st.working_zones.len() < 12 {
                                let z = st.working_zones[idx].clone();
                                let mid = (z.top + z.bottom) * 0.5;
                                st.working_zones[idx] = ZoneNorm { bottom: mid, ..z };
                                st.working_zones.insert(idx + 1, ZoneNorm { top: mid, ..z });
                                st.mon_cfg.active_preset = LayoutPreset::Custom;
                            }
                        }
                    }
                    EdHit::SplitV => {
                        if let Some(idx) = st.selected_zone {
                            if idx < st.working_zones.len() && st.working_zones.len() < 12 {
                                let z = st.working_zones[idx].clone();
                                let mid = (z.left + z.right) * 0.5;
                                st.working_zones[idx] = ZoneNorm { right: mid, ..z };
                                st.working_zones.insert(idx + 1, ZoneNorm { left: mid, ..z });
                                st.mon_cfg.active_preset = LayoutPreset::Custom;
                            }
                        }
                    }
                    EdHit::DeleteZone => {
                        if let Some(idx) = st.selected_zone {
                            if st.working_zones.len() > 1 && idx < st.working_zones.len() {
                                st.working_zones.remove(idx);
                                st.selected_zone = Some(idx.min(st.working_zones.len() - 1));
                                st.mon_cfg.active_preset = LayoutPreset::Custom;
                            }
                        }
                    }
                    EdHit::ResetBtn => {
                        st.working_zones = preset_zones(&LayoutPreset::PriorityGrid);
                        st.mon_cfg.active_preset = LayoutPreset::PriorityGrid;
                        st.selected_zone = Some(0);
                    }
                    EdHit::DragHotkeyBtn => {
                        st.config.fancyzones_drag_mods = match st.config.fancyzones_drag_mods {
                            4 => 2, // Shift -> Ctrl
                            2 => 1, // Ctrl -> Alt
                            1 => 6, // Alt -> Ctrl+Shift
                            6 => 8, // Ctrl+Shift -> Win
                            8 => 0, // Win -> Siempre
                            _ => 4, // Siempre -> Shift
                        };
                    }
                    EdHit::AddFloating => {
                        if st.working_zones.len() < 16 {
                            let fcount = st.working_zones.iter().filter(|z| z.is_floating).count() as f32;
                            let off = (fcount * 0.04) % 0.20;
                            st.working_zones.push(ZoneNorm {
                                left: (0.25 + off).min(0.55),
                                top: (0.20 + off).min(0.45),
                                right: (0.75 + off).min(0.95),
                                bottom: (0.80 + off).min(0.95),
                                is_floating: true,
                            });
                            st.selected_zone = Some(st.working_zones.len() - 1);
                            st.mon_cfg.active_preset = LayoutPreset::Custom;
                        }
                    }
                    EdHit::MaxHoverToggle => {
                        st.config.fancyzones_max_hover = !st.config.fancyzones_max_hover;
                    }
                    EdHit::ApplyBtn => {
                        save_current_mon_to_config(st);
                        st.config.save();
                        update_fancyzones_config(st.config.clone());
                        st.saved_ticks = 24;
                        let _ = SetTimer(hwnd, TIMER_FZ_SAVED, 70, None);
                        let _ = PostMessageW(st.main_hwnd, WM_CONFIG_UPDATED, WPARAM(0), LPARAM(0));
                    }
                    EdHit::EdgeHandle(_) | EdHit::None => {}
                }
            });

            if let Some((main_hwnd, saved)) = close_action {
                EDITOR_STATE.with(|cell| {
                    if let Some(st) = cell.borrow_mut().take() {
                        if !st.ident_hwnd.0.is_null() {
                            let _ = DestroyWindow(st.ident_hwnd);
                        }
                        let _ = DestroyWindow(st.hwnd);
                    }
                });
                if saved {
                    let _ = PostMessageW(main_hwnd, WM_CONFIG_UPDATED, WPARAM(0), LPARAM(0));
                }
            } else {
                render_fz_editor();
                render_monitor_ident();
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_FZ_SAVED {
                let done = EDITOR_STATE.with(|cell| {
                    let mut borrow = cell.borrow_mut();
                    let Some(st) = borrow.as_mut() else { return true };
                    if st.saved_ticks > 0 {
                        st.saved_ticks -= 1;
                    }
                    if st.saved_ticks == 0 {
                        let _ = KillTimer(hwnd, TIMER_FZ_SAVED);
                    }
                    false
                });
                if !done {
                    render_fz_editor();
                }
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_CHAR => {
            let ch = wparam.0 as u16;
            let handled = EDITOR_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return false };
                if st.editing_dim.is_none() {
                    return false;
                }
                if (b'0' as u16..=b'9' as u16).contains(&ch) && st.dim_buffer.len() < 4 {
                    st.dim_buffer.push(ch as u8 as char);
                    return true;
                }
                false
            });
            if handled {
                render_fz_editor();
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            let mut close_now = false;
            let mut changed = false;

            EDITOR_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return };
                if st.editing_dim.is_some() {
                    if vk == VK_RETURN.0 {
                        commit_dim_edit(st);
                        changed = true;
                    } else if vk == VK_BACK.0 {
                        st.dim_buffer.pop();
                        changed = true;
                    } else if vk == VK_ESCAPE.0 {
                        st.editing_dim = None;
                        st.dim_buffer.clear();
                        changed = true;
                    }
                    return;
                }
                if vk == VK_DELETE.0 {
                    if let Some(idx) = st.selected_zone {
                        if st.working_zones.len() > 1 && idx < st.working_zones.len() {
                            st.working_zones.remove(idx);
                            st.selected_zone = Some(idx.min(st.working_zones.len() - 1));
                            st.mon_cfg.active_preset = LayoutPreset::Custom;
                            changed = true;
                        }
                    }
                } else if vk == VK_ESCAPE.0 {
                    close_now = true;
                }
            });

            if close_now {
                EDITOR_STATE.with(|cell| {
                    if let Some(st) = cell.borrow_mut().take() {
                        if !st.ident_hwnd.0.is_null() {
                            let _ = DestroyWindow(st.ident_hwnd);
                        }
                        let _ = DestroyWindow(st.hwnd);
                    }
                });
            } else if changed {
                render_fz_editor();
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
    fn test_compute_zone_rects() {
        let work = RECT { left: 0, top: 0, right: 1920, bottom: 1040 };
        let zones = preset_zones(&LayoutPreset::Columns3);
        let rects = compute_zone_rects(&work, &zones, 12);
        assert_eq!(rects.len(), 3);
        assert_eq!(rects[0].left, 12);
        assert_eq!(rects[2].right, 1908);
        assert!(rects[0].right < rects[1].left);
    }

    #[test]
    fn test_adjust_zone_edge_adapts_neighbor() {
        let mut zones = vec![
            ZoneNorm { left: 0.0, top: 0.0, right: 0.5, bottom: 1.0, is_floating: false },
            ZoneNorm { left: 0.5, top: 0.0, right: 1.0, bottom: 1.0, is_floating: false },
        ];
        adjust_zone_edge(&mut zones, 0, EdgeSide::Right, 0.3);
        assert!((zones[0].right - 0.3).abs() < 1e-4);
        assert!((zones[1].left - 0.3).abs() < 1e-4);
    }

    #[test]
    fn test_expand_into_empty_space_after_delete() {
        let mut zones = vec![
            ZoneNorm { left: 0.0, top: 0.0, right: 0.25, bottom: 1.0, is_floating: false },
            ZoneNorm { left: 0.25, top: 0.0, right: 0.75, bottom: 1.0, is_floating: false },
        ];
        adjust_zone_edge(&mut zones, 1, EdgeSide::Right, 0.99);
        assert!((zones[1].right - 1.0).abs() < 1e-4);
    }

    #[test]
    fn test_floating_zone_resizes_independently() {
        let mut zones = vec![
            ZoneNorm { left: 0.0, top: 0.0, right: 0.5, bottom: 1.0, is_floating: false },
            ZoneNorm { left: 0.5, top: 0.0, right: 1.0, bottom: 1.0, is_floating: false },
            ZoneNorm { left: 0.25, top: 0.2, right: 0.75, bottom: 0.8, is_floating: true },
        ];
        adjust_zone_edge(&mut zones, 2, EdgeSide::Left, 0.1);
        assert!((zones[2].left - 0.1).abs() < 1e-4);
        assert!((zones[0].right - 0.5).abs() < 1e-4);
        assert!((zones[1].left - 0.5).abs() < 1e-4);

        let work = RECT { left: 0, top: 0, right: 1000, bottom: 1000 };
        let rects = compute_zone_rects(&work, &zones, 16);
        assert_eq!(rects[2].left, 100);
        assert_eq!(rects[2].top, 200);
        assert_eq!(rects[2].right, 750);
        assert_eq!(rects[2].bottom, 800);
    }
}
