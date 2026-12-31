use std::cell::RefCell;
use std::time::{Duration, Instant};
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, BOOL, COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_EXTENDED_FRAME_BOUNDS,
    DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWINDOWATTRIBUTE,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateBitmap, CreateDIBSection, DeleteObject, EndPaint, GetDC,
    InvalidateRect, MonitorFromPoint, MonitorFromWindow, ReleaseDC, UpdateWindow, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, DT_CENTER, DT_LEFT, DT_SINGLELINE, DT_VCENTER,
    MONITOR_DEFAULTTONEAREST, PAINTSTRUCT, SRCCOPY,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, SetCapture, VK_BACK, VK_CONTROL, VK_DELETE, VK_ESCAPE, VK_LWIN,
    VK_MENU, VK_RETURN, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow, EnumWindows,
    GetAncestor, GetClassNameW, GetCursorPos, GetForegroundWindow, GetWindow, GetWindowLongW,
    GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, IsZoomed,
    KillTimer, PostMessageW, SendMessageTimeoutW, SendMessageW, SetForegroundWindow, SetTimer,
    SetWindowPos, ShowWindow, WindowFromPoint, EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZESTART,
    GA_ROOT, GWL_EXSTYLE, GWL_STYLE, HICON, HMENU, HTMAXBUTTON, HWND_TOPMOST, ICONINFO, ICON_BIG, ICON_SMALL,
    IDC_ARROW, SMTO_ABORTIFHUNG, SMTO_BLOCK, SWP_NOACTIVATE, SWP_NOZORDER, SWP_NOMOVE, SWP_NOSIZE,
    SWP_SHOWWINDOW, SW_HIDE, SW_SHOW, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
    WM_APP, WM_CHAR, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCHITTEST,
    WM_SETICON,
    AdjustWindowRectEx, WM_CAPTURECHANGED, WM_CLOSE, WM_ERASEBKGND,
    WM_PAINT, WS_CAPTION, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU,
    WM_RBUTTONDOWN, WM_TIMER, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_MAXIMIZEBOX, WS_POPUP, WS_THICKFRAME, GW_OWNER,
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

const CTRL_W: i32 = 560;
const CTRL_H: i32 = 738;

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
    MonitorTab(usize),
    ModeGrid,
    ModeCanvas,
    TplCard(usize),
    ColsMinus,
    ColsPlus,
    RowsMinus,
    RowsPlus,
    SplitMinus,
    SplitPlus,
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
    AddFloating,
    ResetBtn,
    DragHotkeyBtn,
    ApplyBtn,
    Zone(usize),
    EdgeHandle(EdgeSide),
}

struct DragState {
    active_hwnd: Option<HWND>,
    overlay_hwnd: HWND,
    overlay_surface: Option<AlphaSurface>,
    last_hmon: isize,
    main_hwnd: HWND,
    hook: HWINEVENTHOOK,
    config: AppConfig,
    current_zones: Vec<RECT>,
    current_zone_floating: Vec<bool>,
    current_mon_work: RECT,
    current_spacing: i32,
    hovered_zones: Vec<usize>,
    hovered_rect: Option<RECT>,
    last_overlay_visible: bool,
    last_hovered: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditorMode {
    Grid,
    Canvas,
}

struct EditorState {
    canvas_hwnd: HWND,
    ctrl_hwnd: HWND,
    ctrl_icons: Vec<HICON>,
    main_hwnd: HWND,
    cv_x: i32,
    cv_y: i32,
    cv_w: i32,
    cv_h: i32,
    canvas_surface: Option<AlphaSurface>,
    canvas_rect: RECT,
    zone_rects: Vec<RECT>,
    ctrl_surface: Option<AlphaSurface>,
    config: AppConfig,
    monitors: Vec<MonitorRects>,
    active_mon_idx: usize,
    mon_cfg: MonitorZoneConfig,
    working_zones: Vec<ZoneNorm>,
    mode: EditorMode,
    tpl_kind: Option<TemplateKind>,
    tpl_cols: usize,
    tpl_rows: usize,
    tpl_split_pct: i32,
    selected_zone: Option<usize>,
    hover_zone: Option<usize>,
    hovered: EdHit,
    pressed: EdHit,
    dragging_edge: Option<EdgeSide>,
    dragging_zone: Option<(usize, f32, f32)>,
    drag_origin: (i32, i32),
    drag_moved: bool,
    last_click: Option<(usize, Instant)>,
    editing_dim: Option<u8>,
    dim_buffer: String,
    saved_ticks: u8,
    guide_x: Option<i32>,
    guide_y: Option<i32>,
    cursor: (i32, i32),
    monitor_tab_rects: Vec<RECT>,
    tpl_rects: Vec<(RECT, TemplateKind)>,
    mode_grid_rect: RECT,
    mode_canvas_rect: RECT,
    cols_minus_rect: RECT,
    cols_plus_rect: RECT,
    rows_minus_rect: RECT,
    rows_plus_rect: RECT,
    split_minus_rect: RECT,
    split_plus_rect: RECT,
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
    add_floating_rect: RECT,
    reset_rect: RECT,
    hotkey_rect: RECT,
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
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT,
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
            overlay_surface: None,
            last_hmon: 0,
            main_hwnd,
            hook,
            config,
            current_zones: Vec::new(),
            current_zone_floating: Vec::new(),
            current_mon_work: RECT::default(),
            current_spacing: 12,
            hovered_zones: Vec::new(),
            hovered_rect: None,
            last_overlay_visible: false,
            last_hovered: Vec::new(),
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
    restore_window_zones();
}

pub fn shutdown_fancyzones() {
    let drag_st = DRAG_STATE.with(|cell| cell.borrow_mut().take());
    if let Some(st) = drag_st {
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
    let fly_st = FLYOUT_STATE.with(|cell| cell.borrow_mut().take());
    if let Some(fs) = fly_st {
        unsafe {
            if !fs.hwnd.0.is_null() {
                let _ = DestroyWindow(fs.hwnd);
            }
        }
    }
}

pub fn update_fancyzones_config(config: AppConfig) {
    let want_hover = config.fancyzones_max_hover;
    let main_hwnd = DRAG_STATE.with(|cell| {
        if let Some(st) = cell.borrow_mut().as_mut() {
            st.config = config;
            st.last_hmon = 0;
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

/// Devuelve las zonas bajo el cursor. Si el cursor está cerca del borde compartido
/// con una zona vecina (dentro de `sticky` píxeles), incluye también esa vecina
/// para encajar la ventana en la unión de ambas zonas.
pub fn select_zones_at(
    rects: &[RECT],
    floating: &[bool],
    pt: POINT,
    spacing: i32,
    sticky: i32,
) -> Vec<usize> {
    let inside = |rc: &RECT| pt.x >= rc.left && pt.x <= rc.right && pt.y >= rc.top && pt.y <= rc.bottom;
    // Las zonas flotantes tienen prioridad y nunca se combinan
    for (i, rc) in rects.iter().enumerate().rev() {
        if floating.get(i).copied().unwrap_or(false) && inside(rc) {
            return vec![i];
        }
    }
    let mut primary = None;
    for (i, rc) in rects.iter().enumerate().rev() {
        if !floating.get(i).copied().unwrap_or(false) && inside(rc) {
            primary = Some(i);
            break;
        }
    }
    let Some(pi) = primary else { return Vec::new() };
    let p = rects[pi];
    let adj = spacing.max(0) + 2;
    let mut out = vec![pi];
    for (i, rc) in rects.iter().enumerate() {
        if i == pi || floating.get(i).copied().unwrap_or(false) {
            continue;
        }
        let v_overlap = rc.top < p.bottom && rc.bottom > p.top;
        let h_overlap = rc.left < p.right && rc.right > p.left;
        let near_left = v_overlap
            && (rc.right - p.left).abs() <= adj
            && pt.x - p.left <= sticky;
        let near_right = v_overlap
            && (p.right - rc.left).abs() <= adj
            && p.right - pt.x <= sticky;
        let near_top = h_overlap
            && (rc.bottom - p.top).abs() <= adj
            && pt.y - p.top <= sticky;
        let near_bottom = h_overlap
            && (p.bottom - rc.top).abs() <= adj
            && p.bottom - pt.y <= sticky;
        if near_left || near_right || near_top || near_bottom {
            out.push(i);
        }
    }
    out
}

/// Caja delimitadora de un conjunto de zonas.
pub fn bounding_rect(rects: &[RECT], indices: &[usize]) -> Option<RECT> {
    let mut bb: Option<RECT> = None;
    for &i in indices {
        let Some(rc) = rects.get(i) else { continue };
        bb = Some(match bb {
            None => *rc,
            Some(b) => RECT {
                left: b.left.min(rc.left),
                top: b.top.min(rc.top),
                right: b.right.max(rc.right),
                bottom: b.bottom.max(rc.bottom),
            },
        });
    }
    bb
}

/// Elimina una zona. Si es contigua y tiene una vecina con el mismo borde perpendicular,
/// la vecina se expande para ocupar el hueco (sin solapar otras zonas).
fn remove_zone_collapse(zones: &mut Vec<ZoneNorm>, idx: usize) -> bool {
    if idx >= zones.len() {
        return false;
    }
    let z = zones[idx].clone();
    if z.is_floating {
        zones.remove(idx);
        return true;
    }
    let tol = 0.015_f32;
    let mut best: Option<(usize, f32)> = None;
    for (i, n) in zones.iter().enumerate() {
        if i == idx || n.is_floating {
            continue;
        }
        // Solo vecinas que comparten un borde completo y el mismo rango perpendicular
        let same_v = (n.top - z.top).abs() < tol && (n.bottom - z.bottom).abs() < tol;
        let same_h = (n.left - z.left).abs() < tol && (n.right - z.right).abs() < tol;
        let share = if same_v {
            let left = (n.right - z.left).abs() < tol;
            let right = (n.left - z.right).abs() < tol;
            if left || right { Some(z.bottom - z.top) } else { None }
        } else if same_h {
            let top = (n.bottom - z.top).abs() < tol;
            let bottom = (n.top - z.bottom).abs() < tol;
            if top || bottom { Some(z.right - z.left) } else { None }
        } else {
            None
        };
        if let Some(shared) = share {
            if best.map_or(true, |b| shared > b.1) {
                best = Some((i, shared));
            }
        }
    }
    if let Some((ni, _)) = best {
        let n = zones[ni].clone();
        zones[ni] = ZoneNorm {
            left: n.left.min(z.left),
            top: n.top.min(z.top),
            right: n.right.max(z.right),
            bottom: n.bottom.max(z.bottom),
            is_floating: false,
        };
    }
    zones.remove(idx);
    true
}

/// Clave de identidad de una ventana: ruta del ejecutable en minúsculas.
pub fn app_key_for_window(hwnd: HWND) -> Option<String> {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        if h.0.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            h,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(h);
        if ok && len > 0 {
            Some(String::from_utf16_lossy(&buf[..len as usize]).to_lowercase())
        } else {
            None
        }
    }
}

fn is_restorable_app_window(hwnd: HWND) -> bool {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool()
            || IsIconic(hwnd).as_bool()
            || IsZoomed(hwnd).as_bool()
            || !GetWindow(hwnd, GW_OWNER).map(|h| h.0.is_null()).unwrap_or(true)
        {
            return false;
        }
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if (ex_style & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0 | WS_EX_TRANSPARENT.0)) != 0 {
            return false;
        }
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        (style & WS_THICKFRAME.0) != 0
    }
}

/// Restaura las ventanas visibles que tengan una zona asignada (al iniciar o al cambiar la pantalla).
pub fn restore_window_zones() {
    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> windows::Win32::Foundation::BOOL {
        let list = &mut *(lparam.0 as *mut Vec<HWND>);
        if is_restorable_app_window(hwnd) {
            list.push(hwnd);
        }
        true.into()
    }
    let mut windows: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(enum_cb), LPARAM(&mut windows as *mut _ as isize));
    }
    let own_pid = std::process::id();
    for hwnd in windows {
        unsafe {
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == own_pid {
                continue;
            }
        }
        let Some(key) = app_key_for_window(hwnd) else { continue };
        let target = DRAG_STATE.with(|cell| {
            let st = cell.borrow();
            let st = st.as_ref()?;
            let zn = st.config.zone_assignments.get(&key)?;
            let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
            let mon = monitor_info_from_hmonitor(hmon)?;
            let mc = st.config.config_for_monitor(&mon.key);
            let eff_work = mc.effective_work(mon.work);
            let rects = compute_zone_rects(&eff_work, std::slice::from_ref(zn), mc.zone_spacing);
            rects.first().copied()
        });
        if let Some(rc) = target {
            let mut cur = RECT::default();
            unsafe {
                if GetWindowRect(hwnd, &mut cur).is_err() {
                    continue;
                }
            }
            if (cur.left - rc.left).abs() > 2
                || (cur.top - rc.top).abs() > 2
                || (cur.right - rc.right).abs() > 2
                || (cur.bottom - rc.bottom).abs() > 2
            {
                snap_window_to_rect(hwnd, &rc);
            }
        }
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
        let mut cur_rc = RECT::default();
        if GetWindowRect(fg, &mut cur_rc).is_err() {
            return;
        }
        let hmon = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
        let Some(mon) = monitor_info_from_hmonitor(hmon) else { return };
        let area = |r: &RECT| {
            ((r.right - r.left).max(0) as i64) * ((r.bottom - r.top).max(0) as i64)
        };
        let target = DRAG_STATE.with(|cell| {
            let borrow = cell.borrow();
            let st = borrow.as_ref()?;
            let mc = st.config.config_for_monitor(&mon.key);
            let zones = mc.active_zones();
            let eff_work = mc.effective_work(mon.work);
            let rects = compute_zone_rects(&eff_work, &zones, mc.zone_spacing);
            if rects.is_empty() {
                return None;
            }
            // Zona actual: la de mayor solapamiento con la ventana (si cubre al menos la mitad)
            let win_area = area(&cur_rc).max(1);
            let mut best: Option<(usize, i64)> = None;
            for (i, r) in rects.iter().enumerate() {
                let inter = RECT {
                    left: r.left.max(cur_rc.left),
                    top: r.top.max(cur_rc.top),
                    right: r.right.min(cur_rc.right),
                    bottom: r.bottom.min(cur_rc.bottom),
                };
                let a = if inter.right > inter.left && inter.bottom > inter.top {
                    area(&inter)
                } else {
                    0
                };
                if a > 0 && best.map_or(true, |b| a > b.1) {
                    best = Some((i, a));
                }
            }
            let idx = match best {
                Some((i, a)) if a * 2 >= win_area => i,
                _ => if forward { rects.len() - 1 } else { 0 },
            };
            let next = if forward {
                (idx + 1) % rects.len()
            } else {
                (idx + rects.len() - 1) % rects.len()
            };
            Some(rects[next])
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
                st.hovered_zones.clear();
                st.hovered_rect = None;
                st.last_hovered.clear();
                st.last_overlay_visible = false;
                let _ = SetTimer(st.main_hwnd, TIMER_DRAG_POLL, 16, None);
            }
        });
    } else if event == EVENT_SYSTEM_MOVESIZEEND {
        // Recalcular con la posición real del cursor al soltar (no con el último tick)
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let snap_info = DRAG_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let st = borrow.as_mut()?;
            let _ = KillTimer(st.main_hwnd, TIMER_DRAG_POLL);
            let target_hwnd = st.active_hwnd.take();
            if st.last_overlay_visible {
                let _ = ShowWindow(st.overlay_hwnd, SW_HIDE);
                st.last_overlay_visible = false;
            }
            let mods_down = drag_mods_pressed(st.config.fancyzones_drag_mods);
            let mut target_rect = None;
            let mut saved_zone = None;
            if mods_down {
                let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
                if let Some(mon) = monitor_info_from_hmonitor(hmon) {
                    let mc = st.config.config_for_monitor(&mon.key);
                    let eff_work = mc.effective_work(mon.work);
                    let zones = mc.active_zones();
                    let rects = compute_zone_rects(&eff_work, &zones, mc.zone_spacing);
                    let floating: Vec<bool> = zones.iter().map(|z| z.is_floating).collect();
                    let sel = select_zones_at(&rects, &floating, pt, mc.zone_spacing, 12);
                    if let Some(bb) = bounding_rect(&rects, &sel) {
                        let w = (eff_work.right - eff_work.left).max(1) as f32;
                        let h = (eff_work.bottom - eff_work.top).max(1) as f32;
                        saved_zone = Some(ZoneNorm {
                            left: (bb.left - eff_work.left) as f32 / w,
                            top: (bb.top - eff_work.top) as f32 / h,
                            right: (bb.right - eff_work.left) as f32 / w,
                            bottom: (bb.bottom - eff_work.top) as f32 / h,
                            is_floating: false,
                        });
                        target_rect = Some(bb);
                    }
                }
            }
            st.hovered_zones.clear();
            st.hovered_rect = None;
            st.last_hovered.clear();
            match (target_hwnd, target_rect) {
                (Some(h), Some(r)) if h == hwnd => Some((h, r, saved_zone)),
                _ => None,
            }
        });
        if let Some((h, r, saved)) = snap_info {
            snap_window_to_rect(h, &r);
            if let Some(zn) = saved {
                if is_restorable_app_window(h) {
                    DRAG_STATE.with(|cell| {
                        if let Some(st) = cell.borrow_mut().as_mut() {
                            if let Some(key) = app_key_for_window(h) {
                                st.config.zone_assignments.insert(key, zn);
                                st.config.save();
                            }
                        }
                    });
                }
            }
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
                st.hovered_zones.clear();
                st.hovered_rect = None;
                if st.last_overlay_visible {
                    let _ = ShowWindow(st.overlay_hwnd, SW_HIDE);
                    st.last_overlay_visible = false;
                    st.last_hovered.clear();
                }
                return;
            }

            let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            let hmon_raw = hmon.0 as isize;
            let mut mon_changed = hmon_raw != st.last_hmon;
            if mon_changed || !st.last_overlay_visible {
                let Some(mon) = monitor_info_from_hmonitor(hmon) else { return };
                let mc = st.config.config_for_monitor(&mon.key);
                let eff_work = mc.effective_work(mon.work);
                mon_changed = mon_changed || st.current_mon_work != eff_work;
                st.last_hmon = hmon_raw;
                st.current_mon_work = eff_work;
                let zones = mc.active_zones();
                st.current_zone_floating = zones.iter().map(|z| z.is_floating).collect();
                st.current_zones = compute_zone_rects(&eff_work, &zones, mc.zone_spacing);
                st.current_spacing = mc.zone_spacing;
            }

            if st.current_zones.is_empty() {
                st.hovered_zones.clear();
                st.hovered_rect = None;
                if st.last_overlay_visible {
                    let _ = ShowWindow(st.overlay_hwnd, SW_HIDE);
                    st.last_overlay_visible = false;
                    st.last_hovered.clear();
                }
                return;
            }

            let hovered = select_zones_at(
                &st.current_zones,
                &st.current_zone_floating,
                pt,
                st.current_spacing,
                12,
            );
            st.hovered_rect = bounding_rect(&st.current_zones, &hovered);
            st.hovered_zones = hovered;

            if !st.last_overlay_visible
                || mon_changed
                || st.last_hovered != st.hovered_zones
            {
                st.last_hovered = st.hovered_zones.clone();
                st.last_overlay_visible = true;
                render_overlay(st);
                let w = st.current_mon_work.right - st.current_mon_work.left;
                let h = st.current_mon_work.bottom - st.current_mon_work.top;
                // El overlay queda justo debajo de la ventana arrastrada (sin WS_EX_TOPMOST)
                let insert_after = HWND(st.active_hwnd.map(|h| h.0).unwrap_or_default());
                let _ = SetWindowPos(
                    st.overlay_hwnd,
                    insert_after,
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

fn render_overlay(st: &mut DragState) {
    let mw = st.current_mon_work.right - st.current_mon_work.left;
    let mh = st.current_mon_work.bottom - st.current_mon_work.top;
    if mw <= 0 || mh <= 0 {
        return;
    }
    let need_alloc = st
        .overlay_surface
        .as_ref()
        .map_or(true, |s| s.width != mw || s.height != mh);
    if need_alloc {
        st.overlay_surface = AlphaSurface::new(mw, mh);
    }
    let Some(surf) = st.overlay_surface.as_mut() else { return };
    surf.clear(0);

    let ac = crate::theme::current();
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
            let is_hover = st.hovered_zones.contains(&i);

            if is_hover {
                surf.fill_rounded_rect(lx, ly, zw, zh, 10, 165, ac.accent[0], ac.accent[1], ac.accent[2]);
                surf.draw_rounded_rect_outline(lx, ly, zw, zh, 10, 255, ac.accent_hover[0], ac.accent_hover[1], ac.accent_hover[2]);
            } else if is_floating {
                surf.fill_rounded_rect(lx, ly, zw, zh, 10, 115, 44, 48, 58);
                surf.draw_rounded_rect_outline(lx, ly, zw, zh, 10, 190, 155, 162, 176);
            } else {
                surf.fill_rounded_rect(lx, ly, zw, zh, 10, 100, 30, 34, 42);
                surf.draw_rounded_rect_outline(lx, ly, zw, zh, 10, 170, 130, 138, 150);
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

    // Borde de la caja delimitadora cuando se combinan varias zonas
    if st.hovered_zones.len() > 1 {
        if let Some(bb) = st.hovered_rect {
            let lx = bb.left - st.current_mon_work.left;
            let ly = bb.top - st.current_mon_work.top;
            let bw = bb.right - bb.left;
            let bh = bb.bottom - bb.top;
            let th = 3;
            surf.fill_rect(lx, ly, bw, th, 255, ac.accent_hover[0], ac.accent_hover[1], ac.accent_hover[2]);
            surf.fill_rect(lx, ly + bh - th, bw, th, 255, ac.accent_hover[0], ac.accent_hover[1], ac.accent_hover[2]);
            surf.fill_rect(lx, ly, th, bh, 255, ac.accent_hover[0], ac.accent_hover[1], ac.accent_hover[2]);
            surf.fill_rect(lx + bw - th, ly, th, bh, 255, ac.accent_hover[0], ac.accent_hover[1], ac.accent_hover[2]);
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
    let hwnd_to_hide = FLYOUT_STATE.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let fs = borrow.as_mut()?;
        fs.hover_candidate = None;
        fs.hover_ticks = 0;
        fs.leave_ticks = 0;
        if fs.visible {
            fs.visible = false;
            fs.target_hwnd = None;
            fs.hovered_idx = None;
            Some(fs.hwnd)
        } else {
            None
        }
    });
    if let Some(hwnd) = hwnd_to_hide {
        if !hwnd.0.is_null() {
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }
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
        if IsZoomed(root).as_bool() || IsIconic(root).as_bool() {
            return false;
        }
        let w = ext_rc.right - ext_rc.left;
        let h = ext_rc.bottom - ext_rc.top;
        if w < 260 || h < 180 {
            return false;
        }
        // Botones de título estándar de Windows 10/11 arriba a la derecha: [min][max][cerrar]
        // Cerrar mide ~46 px a 96 ppp; Maximizar ~46 px justo a su izquierda. Se escala por DPI.
        let dpi = GetDpiForWindow(root);
        let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
        let max_left = ext_rc.right - (96.0 * scale).round() as i32;
        let max_right = ext_rc.right - (44.0 * scale).round() as i32;
        let max_top = ext_rc.top - (2.0 * scale).round() as i32;
        let max_bottom = ext_rc.top + (44.0 * scale).round() as i32;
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
        // Filtro geométrico instantáneo (0 ms, sin IPC): si el cursor no está en la esquina
        // superior derecha de la ventana, evitar completamente SendMessageTimeoutW.
        if !is_point_in_max_button_rect(root, pt) {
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
            20,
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
        if under != root {
            let mut child_res = 0usize;
            let ok_c = SendMessageTimeoutW(
                under,
                WM_NCHITTEST,
                WPARAM(0),
                LPARAM(lp as isize),
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                20,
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
        Some(root)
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

    let min_x = mon.work.left + 8;
    let max_x = (mon.work.right - FLYOUT_W - 8).max(min_x);
    let min_y = mon.work.top + 8;
    let max_y = (mon.work.bottom - FLYOUT_H - 8).max(min_y);
    let win_x = (pt.x - FLYOUT_W / 2 - 24).clamp(min_x, max_x);
    let win_y = (pt.y + 18).clamp(min_y, max_y);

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
                let ac = crate::theme::current();
                let (r, g, b_col) = if is_hov {
                    (ac.accent[0], ac.accent[1], ac.accent[2])
                } else if is_flt {
                    (66, 72, 86)
                } else {
                    (52, 58, 70)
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
                let (br, bg, bb) = if is_hov {
                    (ac.accent_hover[0], ac.accent_hover[1], ac.accent_hover[2])
                } else if is_flt {
                    (148, 156, 172)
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
// FancyZones Editor — lienzo a pantalla completa + ventana de controles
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
        let left_hi = (zn.right - min_span).max(0.0);
        let right_lo = (zn.left + min_span).min(1.0);
        let top_hi = (zn.bottom - min_span).max(0.0);
        let bottom_lo = (zn.top + min_span).min(1.0);
        match side {
            EdgeSide::Left => zn.left = target_norm.clamp(0.0, left_hi),
            EdgeSide::Right => zn.right = target_norm.clamp(right_lo, 1.0),
            EdgeSide::Top => zn.top = target_norm.clamp(0.0, top_hi),
            EdgeSide::Bottom => zn.bottom = target_norm.clamp(bottom_lo, 1.0),
            EdgeSide::TopLeft => {
                zn.left = target_norm.clamp(0.0, left_hi);
                zn.top = target_norm.clamp(0.0, top_hi);
            }
            EdgeSide::TopRight => {
                zn.right = target_norm.clamp(right_lo, 1.0);
                zn.top = target_norm.clamp(0.0, top_hi);
            }
            EdgeSide::BottomLeft => {
                zn.left = target_norm.clamp(0.0, left_hi);
                zn.bottom = target_norm.clamp(bottom_lo, 1.0);
            }
            EdgeSide::BottomRight => {
                zn.right = target_norm.clamp(right_lo, 1.0);
                zn.bottom = target_norm.clamp(bottom_lo, 1.0);
            }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TemplateKind {
    Columns,
    Rows,
    Grid,
    Primary,
}

/// Genera zonas normalizadas a partir de una plantilla paramétrica.
fn template_zones(kind: TemplateKind, cols: usize, rows: usize, split_pct: i32) -> Vec<ZoneNorm> {
    let cols = cols.clamp(1, 6);
    let rows = rows.clamp(1, 4);
    let mut out = Vec::new();
    match kind {
        TemplateKind::Columns => {
            for c in 0..cols {
                out.push(ZoneNorm {
                    left: c as f32 / cols as f32,
                    top: 0.0,
                    right: (c + 1) as f32 / cols as f32,
                    bottom: 1.0,
                    is_floating: false,
                });
            }
        }
        TemplateKind::Rows => {
            for r in 0..rows {
                out.push(ZoneNorm {
                    left: 0.0,
                    top: r as f32 / rows as f32,
                    right: 1.0,
                    bottom: (r + 1) as f32 / rows as f32,
                    is_floating: false,
                });
            }
        }
        TemplateKind::Grid => {
            for r in 0..rows {
                for c in 0..cols {
                    out.push(ZoneNorm {
                        left: c as f32 / cols as f32,
                        top: r as f32 / rows as f32,
                        right: (c + 1) as f32 / cols as f32,
                        bottom: (r + 1) as f32 / rows as f32,
                        is_floating: false,
                    });
                }
            }
        }
        TemplateKind::Primary => {
            let s = (split_pct.clamp(20, 80) as f32) / 100.0;
            out.push(ZoneNorm { left: 0.0, top: 0.0, right: s, bottom: 1.0, is_floating: false });
            for r in 0..rows {
                out.push(ZoneNorm {
                    left: s,
                    top: r as f32 / rows as f32,
                    right: 1.0,
                    bottom: (r + 1) as f32 / rows as f32,
                    is_floating: false,
                });
            }
        }
    }
    out
}

fn reapply_tpl(st: &mut EditorState) {
    if let Some(kind) = st.tpl_kind {
        st.working_zones = template_zones(kind, st.tpl_cols, st.tpl_rows, st.tpl_split_pct);
        st.mon_cfg.active_preset = LayoutPreset::Custom;
        st.selected_zone = if st.working_zones.is_empty() { None } else { Some(0) };
        st.hover_zone = None;
    }
}

/// Divide una zona en dos en el punto indicado (normalizado). El eje se elige por el lado
/// más largo en píxeles: las zonas anchas se dividen en vertical y las altas en horizontal.
fn divide_zone(zones: &mut Vec<ZoneNorm>, idx: usize, nx: f32, ny: f32, aspect: f32) -> bool {
    if idx >= zones.len() || zones.len() >= 24 {
        return false;
    }
    let z = zones[idx].clone();
    if z.is_floating {
        return false;
    }
    let min_span = 0.08_f32;
    let w = z.right - z.left;
    let h = z.bottom - z.top;

    let try_v = |zones: &mut Vec<ZoneNorm>, z: &ZoneNorm, nx: f32| -> bool {
        if w < 2.0 * min_span {
            return false;
        }
        let cut = nx.clamp(z.left + min_span, z.right - min_span);
        let b = ZoneNorm {
            left: cut,
            top: z.top,
            right: z.right,
            bottom: z.bottom,
            is_floating: false,
        };
        zones[idx] = ZoneNorm {
            left: z.left,
            top: z.top,
            right: cut,
            bottom: z.bottom,
            is_floating: false,
        };
        zones.insert(idx + 1, b);
        true
    };
    let try_h = |zones: &mut Vec<ZoneNorm>, z: &ZoneNorm, ny: f32| -> bool {
        if h < 2.0 * min_span {
            return false;
        }
        let cut = ny.clamp(z.top + min_span, z.bottom - min_span);
        let b = ZoneNorm {
            left: z.left,
            top: cut,
            right: z.right,
            bottom: z.bottom,
            is_floating: false,
        };
        zones[idx] = ZoneNorm {
            left: z.left,
            top: z.top,
            right: z.right,
            bottom: cut,
            is_floating: false,
        };
        zones.insert(idx + 1, b);
        true
    };

    if w * aspect >= h {
        try_v(zones, &z, nx) || try_h(zones, &z, ny)
    } else {
        try_h(zones, &z, ny) || try_v(zones, &z, nx)
    }
}

fn canvas_rect_for(st: &EditorState) -> RECT {
    let dock = st.mon_cfg.dock_margin_bottom.max(0);
    RECT {
        left: 0,
        top: 0,
        right: st.cv_w,
        bottom: (st.cv_h - dock).max(120),
    }
}

/// Líneas candidatas (bordes y centros de zonas, centro, tercios y bordes del lienzo) en píxeles.
fn guide_lines(st: &EditorState, skip: Option<usize>) -> (Vec<i32>, Vec<i32>) {
    let cr = canvas_rect_for(st);
    let w = (cr.right - cr.left).max(1);
    let h = (cr.bottom - cr.top).max(1);
    let mut vx = vec![cr.left, cr.right, cr.left + w / 2, cr.left + w / 3, cr.left + 2 * w / 3];
    let mut hy = vec![cr.top, cr.bottom, cr.top + h / 2, cr.top + h / 3, cr.top + 2 * h / 3];
    let wf = w as f32;
    let hf = h as f32;
    for (i, z) in st.working_zones.iter().enumerate() {
        if Some(i) == skip {
            continue;
        }
        if st.mode == EditorMode::Canvas && !z.is_floating {
            continue;
        }
        vx.push(cr.left + (z.left * wf).round() as i32);
        vx.push(cr.left + (z.right * wf).round() as i32);
        vx.push(cr.left + (((z.left + z.right) * 0.5) * wf).round() as i32);
        hy.push(cr.top + (z.top * hf).round() as i32);
        hy.push(cr.top + (z.bottom * hf).round() as i32);
        hy.push(cr.top + (((z.top + z.bottom) * 0.5) * hf).round() as i32);
    }
    (vx, hy)
}

fn snap_px(v: i32, lines: &[i32], tol: i32) -> (i32, Option<i32>) {
    let mut best: Option<(i32, i32)> = None;
    for &l in lines {
        let d = (v - l).abs();
        if d <= tol && best.map_or(true, |(bd, _)| d < bd) {
            best = Some((d, l));
        }
    }
    match best {
        Some((_, l)) => (l, Some(l)),
        None => (v, None),
    }
}

/// Busca el acercamiento mínimo de tres puntos (a, b, c) a alguna línea. Devuelve el
/// desplazamiento a aplicar y la línea magnética elegida.
fn snap_axis(a: f32, b: f32, c: f32, lines: &[i32], tol: f32) -> Option<(f32, i32)> {
    let mut best: Option<(f32, i32, f32)> = None;
    for &l in lines {
        let lf = l as f32;
        for &p in &[a, b, c] {
            let d = (p - lf).abs();
            if d <= tol && best.map_or(true, |(bd, _, _)| d < bd) {
                best = Some((d, l, lf - p));
            }
        }
    }
    best.map(|(_, l, delta)| (delta, l))
}

/// Una zona solo se puede seleccionar/editar si es fija en Grid o flotante (en ambos modos).
fn zone_is_interactive(st: &EditorState, i: usize) -> bool {
    st.mode == EditorMode::Grid || st.working_zones.get(i).is_some_and(|z| z.is_floating)
}

/// Orden de dibujado de atrás hacia delante: fijas, flotantes y por último la seleccionada,
/// que siempre queda superpuesta por encima del resto.
fn zone_z_order(st: &EditorState) -> Vec<usize> {
    let len = st.zone_rects.len();
    let sel = st
        .selected_zone
        .filter(|&i| i < len && zone_is_interactive(st, i));
    let mut order = Vec::with_capacity(len);
    for want_floating in [false, true] {
        for i in 0..len {
            if Some(i) == sel {
                continue;
            }
            let floating = st.working_zones.get(i).is_some_and(|z| z.is_floating);
            if floating == want_floating {
                order.push(i);
            }
        }
    }
    if let Some(s) = sel {
        order.push(s);
    }
    order
}

fn zone_at(st: &EditorState, x: i32, y: i32) -> Option<usize> {
    let in_rc = |rc: &RECT| x >= rc.left && x <= rc.right && y >= rc.top && y <= rc.bottom;
    for &i in zone_z_order(st).iter().rev() {
        if zone_is_interactive(st, i) && in_rc(&st.zone_rects[i]) {
            return Some(i);
        }
    }
    None
}

fn edge_at(st: &EditorState, idx: usize, x: i32, y: i32) -> Option<EdgeSide> {
    let zr = *st.zone_rects.get(idx)?;
    let tol = 8;
    if x < zr.left - tol || x > zr.right + tol || y < zr.top - tol || y > zr.bottom + tol {
        return None;
    }
    let near_l = (x - zr.left).abs() <= tol;
    let near_r = (x - zr.right).abs() <= tol;
    let near_t = (y - zr.top).abs() <= tol;
    let near_b = (y - zr.bottom).abs() <= tol;
    match (near_t, near_b, near_l, near_r) {
        (true, _, true, _) => Some(EdgeSide::TopLeft),
        (true, _, _, true) => Some(EdgeSide::TopRight),
        (_, true, true, _) => Some(EdgeSide::BottomLeft),
        (_, true, _, true) => Some(EdgeSide::BottomRight),
        (true, _, _, _) => Some(EdgeSide::Top),
        (_, true, _, _) => Some(EdgeSide::Bottom),
        (_, _, true, _) => Some(EdgeSide::Left),
        (_, _, _, true) => Some(EdgeSide::Right),
        _ => None,
    }
}

/// Devuelve (zona, lado de borde) bajo el cursor. Los bordes se pueden agarrar aunque el
/// cursor esté unos píxeles fuera de la zona. En modo Canvas solo cuentan las flotantes.
/// Se respeta el apilado: la zona seleccionada está encima y bloquea a las de debajo hasta
/// que se haga clic en otra zona para seleccionarla.
fn zone_or_edge_at(st: &EditorState, x: i32, y: i32) -> (Option<usize>, Option<EdgeSide>) {
    // Los tiradores de la zona seleccionada tienen prioridad, incluso en su mitad exterior
    // (donde el cursor ya puede estar sobre otra zona).
    if let Some(sel) = st
        .selected_zone
        .filter(|&i| i < st.zone_rects.len() && zone_is_interactive(st, i))
    {
        if let Some(s) = edge_at(st, sel, x, y) {
            return (Some(sel), Some(s));
        }
    }
    if let Some(i) = zone_at(st, x, y) {
        if let Some(s) = edge_at(st, i, x, y) {
            return (Some(i), Some(s));
        }
        return (Some(i), None);
    }
    for &i in zone_z_order(st).iter().rev() {
        if !zone_is_interactive(st, i) {
            continue;
        }
        if let Some(s) = edge_at(st, i, x, y) {
            return (Some(i), Some(s));
        }
    }
    (None, None)
}

fn draw_stepper(
    surf: &mut AlphaSurface,
    ac: &crate::theme::ThemeColors,
    font_label: windows::Win32::Graphics::Gdi::HFONT,
    font_val: windows::Win32::Graphics::Gdi::HFONT,
    gx: i32,
    y: i32,
    label: &str,
    value: &str,
    minus_hov: bool,
    plus_hov: bool,
) -> (RECT, RECT) {
    let minus = RECT { left: gx + 352, top: y + 2, right: gx + 382, bottom: y + 30 };
    let plus = RECT { left: gx + 470, top: y + 2, right: gx + 500, bottom: y + 30 };
    surf.draw_text(
        label,
        gx + 14,
        y + 2,
        320,
        28,
        font_label,
        ac.text_secondary[0],
        ac.text_secondary[1],
        ac.text_secondary[2],
        (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
    );
    for (rc, glyph, hov) in [(minus, "-", minus_hov), (plus, "+", plus_hov)] {
        let (r, g, b) = if hov {
            (ac.surface_hover[0], ac.surface_hover[1], ac.surface_hover[2])
        } else {
            (ac.surface[0], ac.surface[1], ac.surface[2])
        };
        surf.fill_rounded_rect(rc.left, rc.top, 30, 28, 6, 255, r, g, b);
        surf.draw_rounded_rect_outline(rc.left, rc.top, 30, 28, 6, 140, ac.border[0], ac.border[1], ac.border[2]);
        surf.draw_text(
            glyph,
            rc.left,
            rc.top,
            30,
            28,
            font_val,
            ac.text[0],
            ac.text[1],
            ac.text[2],
            (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
        );
    }
    surf.draw_text(
        value,
        gx + 386,
        y + 2,
        80,
        28,
        font_val,
        ac.text[0],
        ac.text[1],
        ac.text[2],
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
    );
    (minus, plus)
}

fn close_editor_window() {
    let st = EDITOR_STATE.with(|cell| cell.borrow_mut().take());
    if let Some(st) = st {
        unsafe {
            if !st.canvas_hwnd.0.is_null() {
                let _ = DestroyWindow(st.canvas_hwnd);
            }
            if !st.ctrl_hwnd.0.is_null() {
                let _ = DestroyWindow(st.ctrl_hwnd);
            }
            for icon in st.ctrl_icons {
                let _ = DestroyIcon(icon);
            }
        }
    }
}

/// Crea el icono de FancyZones (cuadrado azul con división de zonas) como HICON nativo.
fn create_fz_icon(size: i32) -> Option<HICON> {
    let mut surf = AlphaSurface::new(size, size)?;
    surf.clear(0);
    let radius = if size >= 32 { 6 } else { 3 };
    surf.fill_rounded_rect(0, 0, size, size, radius, 255, 56, 178, 248);
    let lw = if size >= 32 { 2 } else { 1 };
    let lx = (size - lw) / 2;
    let ly = (size - lw) / 2;
    surf.fill_rect(lx, 0, lw, size, 255, 20, 60, 110);
    surf.fill_rect(lx + lw, ly, size - (lx + lw), lw, 255, 20, 60, 110);
    unsafe {
        let screen = GetDC(HWND::default());
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(screen, &bmi, DIB_RGB_COLORS, &mut bits, None, 0);
        let _ = ReleaseDC(HWND::default(), screen);
        let hbm_color = dib.ok()?;
        std::ptr::copy_nonoverlapping(surf.pixels, bits as *mut u32, (size * size) as usize);
        let hbm_mask = CreateBitmap(size, size, 1, 1, None);
        let info = ICONINFO {
            fIcon: BOOL(1),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: hbm_mask,
            hbmColor: hbm_color,
        };
        let hicon = CreateIconIndirect(&info).ok();
        let _ = DeleteObject(hbm_color);
        let _ = DeleteObject(hbm_mask);
        hicon
    }
}

/// Aplica el tema oscuro/claro del editor a la barra de título nativa de la ventana de controles.
fn apply_editor_titlebar_theme(hwnd: HWND) {
    if hwnd.0.is_null() {
        return;
    }
    let ac = crate::theme::current();
    let dark = ac.bg[0] < 128;
    let use_dark = BOOL(if dark { 1 } else { 0 });
    let caption = COLORREF(
        ac.header_bg[0] as u32 | ((ac.header_bg[1] as u32) << 8) | ((ac.header_bg[2] as u32) << 16),
    );
    let text = COLORREF(
        ac.text[0] as u32 | ((ac.text[1] as u32) << 8) | ((ac.text[2] as u32) << 16),
    );
    unsafe {
        if DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &use_dark as *const BOOL as *const _,
            std::mem::size_of::<BOOL>() as u32,
        )
        .is_err()
        {
            // Windows 10 anterior a 20H1 usaba el atributo 19.
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWINDOWATTRIBUTE(19),
                &use_dark as *const BOOL as *const _,
                std::mem::size_of::<BOOL>() as u32,
            );
        }
        // Windows 11: iguala el color de la barra de título con el encabezado de la app.
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR,
            &caption as *const COLORREF as *const _,
            std::mem::size_of::<COLORREF>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TEXT_COLOR,
            &text as *const COLORREF as *const _,
            std::mem::size_of::<COLORREF>() as u32,
        );
    }
}

/// Recoloca el lienzo a pantalla completa en el monitor activo. Si la ventana de controles
/// no está minimizada, también la mueve al mismo monitor.
fn reposition_canvas(st: &mut EditorState) {
    let work = st.monitors[st.active_mon_idx].work;
    st.cv_x = work.left;
    st.cv_y = work.top;
    st.cv_w = (work.right - work.left).max(640);
    st.cv_h = (work.bottom - work.top).max(480);
    st.canvas_surface = None;
    unsafe {
        let _ = SetWindowPos(
            st.canvas_hwnd,
            HWND_TOPMOST,
            st.cv_x,
            st.cv_y,
            st.cv_w,
            st.cv_h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        if !st.ctrl_hwnd.0.is_null() && !IsIconic(st.ctrl_hwnd).as_bool() {
            let mut rc = RECT { left: 0, top: 0, right: CTRL_W, bottom: CTRL_H };
            let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
            let _ = AdjustWindowRectEx(&mut rc, style, false, WS_EX_TOPMOST);
            let ww = rc.right - rc.left;
            let wh = rc.bottom - rc.top;
            let cx = (work.left + 24).min((work.right - ww).max(work.left));
            let cy = (work.top + 24).min((work.bottom - wh).max(work.top));
            let _ = SetWindowPos(st.ctrl_hwnd, HWND_TOPMOST, cx, cy, ww, wh, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            let _ = SetForegroundWindow(st.ctrl_hwnd);
        }
    }
}

pub fn open_zone_editor(main_hwnd: HWND, config: &AppConfig) {
    close_editor_window();

    let canvas_class = "RustPowerToys_FZEditor";
    let ctrl_class = "RustPowerToys_FZControls";
    let _ = register_window_class(canvas_class, Some(fz_editor_wnd_proc), IDC_ARROW);
    let _ = register_window_class(ctrl_class, Some(fz_controls_wnd_proc), IDC_ARROW);

    let mut monitors = get_all_monitors();
    if monitors.is_empty() {
        let mon = primary_monitor_work_rect();
        monitors.push(MonitorRects {
            key: "DEFAULT".to_string(),
            friendly_name: "Monitor Principal".to_string(),
            is_primary: true,
            bounds: mon,
            work: mon,
        });
    }
    let active_mon_idx = monitors.iter().position(|m| m.is_primary).unwrap_or(0);
    let mon_work = monitors[active_mon_idx].work;
    let cv_x = mon_work.left;
    let cv_y = mon_work.top;
    let cv_w = (mon_work.right - mon_work.left).max(640);
    let cv_h = (mon_work.bottom - mon_work.top).max(480);

    // Ventana 1: lienzo a pantalla completa, sin controles
    let wide_canvas_class = to_wide(canvas_class);
    let wide_canvas_title = to_wide("FancyZones — Lienzo");
    let canvas_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            PCWSTR(wide_canvas_class.as_ptr()),
            PCWSTR(wide_canvas_title.as_ptr()),
            WS_POPUP,
            cv_x,
            cv_y,
            cv_w,
            cv_h,
            HWND::default(),
            HMENU::default(),
            None,
            None,
        )
        .unwrap_or_default()
    };
    if canvas_hwnd.0.is_null() {
        return;
    }

    // Ventana 2: controles, con marco nativo, minimizable e independiente
    let ctrl_style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
    let mut wrc = RECT { left: 0, top: 0, right: CTRL_W, bottom: CTRL_H };
    unsafe {
        let _ = AdjustWindowRectEx(&mut wrc, ctrl_style, false, WS_EX_TOPMOST);
    }
    let ctrl_ww = wrc.right - wrc.left;
    let ctrl_wh = wrc.bottom - wrc.top;
    let ctrl_x = (mon_work.left + 24).min((mon_work.right - ctrl_ww).max(mon_work.left));
    let ctrl_y = (mon_work.top + 24).min((mon_work.bottom - ctrl_wh).max(mon_work.top));
    let wide_ctrl_class = to_wide(ctrl_class);
    let wide_ctrl_title = to_wide("FancyZones — Controles");
    let ctrl_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST,
            PCWSTR(wide_ctrl_class.as_ptr()),
            PCWSTR(wide_ctrl_title.as_ptr()),
            ctrl_style,
            ctrl_x,
            ctrl_y,
            ctrl_ww,
            ctrl_wh,
            HWND::default(),
            HMENU::default(),
            None,
            None,
        )
        .unwrap_or_default()
    };
    if ctrl_hwnd.0.is_null() {
        unsafe {
            let _ = DestroyWindow(canvas_hwnd);
        }
        return;
    }
    apply_editor_titlebar_theme(ctrl_hwnd);
    let mut ctrl_icons = Vec::new();
    for (which, size) in [(ICON_BIG, 32), (ICON_SMALL, 16)] {
        if let Some(hicon) = create_fz_icon(size) {
            unsafe {
                SendMessageW(
                    ctrl_hwnd,
                    WM_SETICON,
                    WPARAM(which as usize),
                    LPARAM(hicon.0 as isize),
                );
            }
            ctrl_icons.push(hicon);
        }
    }

    let first_cfg = config.config_for_monitor(&monitors[active_mon_idx].key);
    let working_zones = first_cfg.active_zones();
    let tpl_kind = match first_cfg.active_preset {
        LayoutPreset::Columns3 => Some(TemplateKind::Columns),
        LayoutPreset::Rows2 => Some(TemplateKind::Rows),
        LayoutPreset::Grid2x2 => Some(TemplateKind::Grid),
        LayoutPreset::LeftPlus2Right => Some(TemplateKind::Primary),
        _ => None,
    };
    let mut tpl_cols = 3usize;
    let mut tpl_rows = 2usize;
    let mut tpl_split_pct = 55i32;
    match tpl_kind {
        Some(TemplateKind::Columns) => tpl_cols = working_zones.len().clamp(1, 6),
        Some(TemplateKind::Rows) => tpl_rows = working_zones.len().clamp(1, 4),
        Some(TemplateKind::Primary) => {
            if let Some(z) = working_zones.first() {
                tpl_split_pct = ((z.right * 100.0).round() as i32).clamp(20, 80);
            }
            let right_count = working_zones.len().saturating_sub(1).max(1);
            tpl_rows = right_count.clamp(1, 4);
        }
        _ => {}
    }
    let selected_zone = if working_zones.is_empty() { None } else { Some(0) };

    EDITOR_STATE.with(|cell| {
        *cell.borrow_mut() = Some(EditorState {
            canvas_hwnd,
            ctrl_hwnd,
            ctrl_icons,
            main_hwnd,
            cv_x,
            cv_y,
            cv_w,
            cv_h,
            canvas_surface: None,
            canvas_rect: RECT::default(),
            zone_rects: Vec::new(),
            ctrl_surface: None,
            config: config.clone(),
            monitors,
            active_mon_idx,
            mon_cfg: first_cfg,
            working_zones,
            mode: EditorMode::Grid,
            tpl_kind,
            tpl_cols,
            tpl_rows,
            tpl_split_pct,
            selected_zone,
            hover_zone: None,
            hovered: EdHit::None,
            pressed: EdHit::None,
            dragging_edge: None,
            dragging_zone: None,
            drag_origin: (0, 0),
            drag_moved: false,
            last_click: None,
            editing_dim: None,
            dim_buffer: String::new(),
            saved_ticks: 0,
            guide_x: None,
            guide_y: None,
            cursor: (0, 0),
            monitor_tab_rects: Vec::new(),
            tpl_rects: Vec::new(),
            mode_grid_rect: RECT::default(),
            mode_canvas_rect: RECT::default(),
            cols_minus_rect: RECT::default(),
            cols_plus_rect: RECT::default(),
            rows_minus_rect: RECT::default(),
            rows_plus_rect: RECT::default(),
            split_minus_rect: RECT::default(),
            split_plus_rect: RECT::default(),
            spacing_minus_rect: RECT::default(),
            spacing_plus_rect: RECT::default(),
            dock_minus_rect: RECT::default(),
            dock_plus_rect: RECT::default(),
            width_minus_rect: RECT::default(),
            width_input_rect: RECT::default(),
            width_plus_rect: RECT::default(),
            height_minus_rect: RECT::default(),
            height_input_rect: RECT::default(),
            height_plus_rect: RECT::default(),
            add_floating_rect: RECT::default(),
            reset_rect: RECT::default(),
            hotkey_rect: RECT::default(),
            apply_rect: RECT::default(),
        });
    });

    render_editor();
    unsafe {
        let _ = ShowWindow(canvas_hwnd, SW_SHOW);
        let _ = ShowWindow(ctrl_hwnd, SW_SHOW);
        let _ = SetForegroundWindow(ctrl_hwnd);
    }
}

fn save_current_mon_to_config(st: &mut EditorState) {
    if st.mon_cfg.active_preset == LayoutPreset::Custom {
        st.mon_cfg.custom_zones = st.working_zones.clone();
    }
    let key = st.monitors[st.active_mon_idx].key.clone();
    st.config.set_monitor_config(key, st.mon_cfg.clone());
}

fn render_editor() {
    render_canvas();
    render_controls();
}

fn raise_editor_controls() {
    let ctrl_hwnd = EDITOR_STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|st| st.ctrl_hwnd)
            .unwrap_or_default()
    });
    if !ctrl_hwnd.0.is_null() {
        unsafe {
            let _ = SetWindowPos(
                ctrl_hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
}

// ----------------------------------------------------------------------------
// Lienzo a pantalla completa (solo zonas, guías, tiradores y medidas)
// ----------------------------------------------------------------------------

fn render_canvas() {
    EDITOR_STATE.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(st) = borrow.as_mut() else { return };
        let mut surf = match st.canvas_surface.take() {
            Some(s) if s.width == st.cv_w && s.height == st.cv_h => s,
            _ => match AlphaSurface::new(st.cv_w, st.cv_h) {
                Some(s) => s,
                None => return,
            },
        };
        let ac = crate::theme::current();
        let accent = ac.accent;
        let accent_br = ac.accent_border;
        let w = st.cv_w;
        let h = st.cv_h;

        surf.clear(0);
        surf.fill_rect(0, 0, w, h, 165, ac.bg[0], ac.bg[1], ac.bg[2]);

        let dock = st.mon_cfg.dock_margin_bottom.max(0);
        let canvas = RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: (h - dock).max(120),
        };
        st.canvas_rect = canvas;
        st.zone_rects = compute_zone_rects(&canvas, &st.working_zones, st.mon_cfg.zone_spacing);
        if dock > 0 {
            surf.fill_rect(0, canvas.bottom, w, (h - canvas.bottom).max(0), 150, 10, 10, 12);
        }

        let font_sub = create_ui_font(13, false, false);
        let font_small = create_ui_font(12, false, false);
        let font_num = create_ui_font(22, true, false);

        let grid_mode = st.mode == EditorMode::Grid;
        let canvas_mode = st.mode == EditorMode::Canvas;

        let draw_zone = |surf: &mut AlphaSurface, st: &EditorState, i: usize, ghost: bool| {
            let Some(zr) = st.zone_rects.get(i).copied() else { return };
            let floating = st.working_zones.get(i).is_some_and(|z| z.is_floating);
            let is_sel = st.selected_zone == Some(i);
            let is_hov = st.hover_zone == Some(i);
            let zw = zr.right - zr.left;
            let zh = zr.bottom - zr.top;
            if ghost {
                surf.fill_rounded_rect(zr.left, zr.top, zw, zh, 8, 60, 235, 240, 250);
                surf.draw_rounded_rect_outline(zr.left, zr.top, zw, zh, 8, 80, 220, 228, 240);
                return;
            }
            let (fr, fg, fb, fa, orr, og, ob, oa): (u8, u8, u8, u8, u8, u8, u8, u8) = if floating {
                if is_sel {
                    (accent[0], accent[1], accent[2], 236, 255, 255, 255, 235)
                } else if is_hov {
                    (
                        accent[1],
                        accent[0].saturating_add(24),
                        accent[2],
                        226,
                        accent_br[0],
                        accent_br[1],
                        accent_br[2],
                        235,
                    )
                } else {
                    (112, 68, 198, 216, 172, 138, 236, 220)
                }
            } else if is_sel {
                (accent[0], accent[1], accent[2], 222, 255, 255, 255, 230)
            } else if is_hov {
                (
                    accent[0].saturating_add(30),
                    accent[1].saturating_add(30),
                    accent[2].saturating_add(30),
                    214,
                    accent_br[0],
                    accent_br[1],
                    accent_br[2],
                    230,
                )
            } else {
                (44, 52, 68, 196, 150, 164, 190, 140)
            };
            surf.fill_rounded_rect(zr.left, zr.top, zw, zh, 8, fa, fr, fg, fb);
            surf.draw_rounded_rect_outline(zr.left, zr.top, zw, zh, 8, oa, orr, og, ob);
            let cy = zr.top + zh / 2;
            let label = if floating {
                format!("{} · Flotante", i + 1)
            } else {
                format!("{}", i + 1)
            };
            if zh >= 76 && zw >= 100 {
                surf.draw_text(
                    &label,
                    zr.left + 4,
                    cy - 34,
                    zw - 8,
                    28,
                    font_num,
                    255,
                    255,
                    255,
                    (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
                );
                surf.draw_text(
                    &format!("{} × {} px", zw, zh),
                    zr.left + 4,
                    cy + 2,
                    zw - 8,
                    20,
                    font_sub,
                    235,
                    240,
                    250,
                    (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
                );
            } else if zw >= 36 && zh >= 22 {
                surf.draw_text(
                    &format!("{}×{}", zw, zh),
                    zr.left,
                    zr.top + (zh - 18) / 2,
                    zw,
                    18,
                    font_small,
                    255,
                    255,
                    255,
                    (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
                );
            }
        };

        for i in zone_z_order(st) {
            let is_floating = st.working_zones.get(i).is_some_and(|z| z.is_floating);
            draw_zone(&mut surf, st, i, canvas_mode && !is_floating);
        }

        // Guías magnéticas
        if let Some(gx) = st.guide_x {
            if gx >= 0 && gx <= w {
                surf.blend_rect(gx - 1, 0, 2, canvas.bottom, 235, accent_br[0], accent_br[1], accent_br[2]);
                let lx = (gx + 8).min(w - 70);
                surf.fill_rounded_rect(lx, 10, 64, 22, 5, 235, 22, 24, 30);
                surf.draw_text(
                    &format!("x {}", gx),
                    lx,
                    10,
                    64,
                    22,
                    font_small,
                    240,
                    245,
                    255,
                    (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
                );
            }
        }
        if let Some(gy) = st.guide_y {
            if gy >= 0 && gy <= canvas.bottom {
                surf.blend_rect(0, gy - 1, w, 2, 235, accent_br[0], accent_br[1], accent_br[2]);
                let ly = (gy - 30).max(6);
                surf.fill_rounded_rect(8, ly, 64, 22, 5, 235, 22, 24, 30);
                surf.draw_text(
                    &format!("y {}", gy),
                    8,
                    ly,
                    64,
                    22,
                    font_small,
                    240,
                    245,
                    255,
                    (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
                );
            }
        }

        // Tiradores de borde siempre en la zona seleccionada
        let handle_zone = st.selected_zone;
        if let Some(hz) = handle_zone {
            if let Some(zr) = st.zone_rects.get(hz).copied() {
                let interactiva = grid_mode
                    || st.working_zones.get(hz).is_some_and(|z| z.is_floating);
                if interactiva {
                    let mx = (zr.left + zr.right) / 2;
                    let my = (zr.top + zr.bottom) / 2;
                    let handles = [
                        RECT { left: zr.left - 5, top: zr.top - 5, right: zr.left + 5, bottom: zr.top + 5 },
                        RECT { left: zr.right - 5, top: zr.top - 5, right: zr.right + 5, bottom: zr.top + 5 },
                        RECT { left: zr.left - 5, top: zr.bottom - 5, right: zr.left + 5, bottom: zr.bottom + 5 },
                        RECT { left: zr.right - 5, top: zr.bottom - 5, right: zr.right + 5, bottom: zr.bottom + 5 },
                        RECT { left: zr.left - 4, top: my - 4, right: zr.left + 4, bottom: my + 4 },
                        RECT { left: zr.right - 4, top: my - 4, right: zr.right + 4, bottom: my + 4 },
                        RECT { left: mx - 4, top: zr.top - 4, right: mx + 4, bottom: zr.top + 4 },
                        RECT { left: mx - 4, top: zr.bottom - 4, right: mx + 4, bottom: zr.bottom + 4 },
                    ];
                    for hr in handles {
                        surf.fill_rounded_rect(hr.left, hr.top, 10, 10, 3, 255, 245, 248, 255);
                        surf.draw_rounded_rect_outline(
                            hr.left,
                            hr.top,
                            10,
                            10,
                            3,
                            235,
                            accent_br[0],
                            accent_br[1],
                            accent_br[2],
                        );
                    }
                }
            }
        }

        // Medida en vivo junto al cursor al arrastrar
        if st.dragging_edge.is_some() || st.dragging_zone.is_some() {
            if let Some(zr) = st.selected_zone.and_then(|i| st.zone_rects.get(i).copied()) {
                let bw = 150;
                let bh = 30;
                let bx = (st.cursor.0 + 18).clamp(8, (w - bw - 8).max(8));
                let by = (st.cursor.1 + 18).clamp(8, (canvas.bottom - bh - 8).max(8));
                surf.fill_rounded_rect(bx, by, bw, bh, 7, 242, 24, 26, 34);
                surf.draw_rounded_rect_outline(bx, by, bw, bh, 7, 220, accent_br[0], accent_br[1], accent_br[2]);
                surf.draw_text(
                    &format!("{} × {} px", zr.right - zr.left, zr.bottom - zr.top),
                    bx,
                    by,
                    bw,
                    bh,
                    font_sub,
                    245,
                    248,
                    255,
                    (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
                );
            }
        }

        unsafe {
            let _ = DeleteObject(font_sub);
            let _ = DeleteObject(font_small);
            let _ = DeleteObject(font_num);
        }
        surf.present(st.canvas_hwnd, st.cv_x, st.cv_y);
        st.canvas_surface = Some(surf);
    });
}

// ----------------------------------------------------------------------------
// Ventana independiente de controles (marco nativo, minimizable)
// ----------------------------------------------------------------------------

fn paint_controls() {
    EDITOR_STATE.with(|cell| {
        let borrow = cell.borrow();
        let Some(st) = borrow.as_ref() else { return };
        let Some(surf) = st.ctrl_surface.as_ref() else { return };
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(st.ctrl_hwnd, &mut ps);
            if !hdc.0.is_null() {
                let _ = BitBlt(hdc, 0, 0, surf.width, surf.height, surf.hdc, 0, 0, SRCCOPY);
            }
            let _ = EndPaint(st.ctrl_hwnd, &ps);
        }
    });
}

fn hit_test_controls(st: &EditorState, x: i32, y: i32) -> EdHit {
    let in_rc = |rc: &RECT| {
        rc.right > rc.left && rc.bottom > rc.top && x >= rc.left && x <= rc.right && y >= rc.top && y <= rc.bottom
    };
    for (i, rc) in st.monitor_tab_rects.iter().enumerate() {
        if in_rc(rc) {
            return EdHit::MonitorTab(i);
        }
    }
    if in_rc(&st.mode_grid_rect) {
        return EdHit::ModeGrid;
    }
    if in_rc(&st.mode_canvas_rect) {
        return EdHit::ModeCanvas;
    }
    for (i, (rc, _)) in st.tpl_rects.iter().enumerate() {
        if in_rc(rc) {
            return EdHit::TplCard(i);
        }
    }
    if in_rc(&st.cols_minus_rect) {
        return EdHit::ColsMinus;
    }
    if in_rc(&st.cols_plus_rect) {
        return EdHit::ColsPlus;
    }
    if in_rc(&st.rows_minus_rect) {
        return EdHit::RowsMinus;
    }
    if in_rc(&st.rows_plus_rect) {
        return EdHit::RowsPlus;
    }
    if in_rc(&st.split_minus_rect) {
        return EdHit::SplitMinus;
    }
    if in_rc(&st.split_plus_rect) {
        return EdHit::SplitPlus;
    }
    if in_rc(&st.spacing_minus_rect) {
        return EdHit::SpacingMinus;
    }
    if in_rc(&st.spacing_plus_rect) {
        return EdHit::SpacingPlus;
    }
    if in_rc(&st.dock_minus_rect) {
        return EdHit::DockMinus;
    }
    if in_rc(&st.dock_plus_rect) {
        return EdHit::DockPlus;
    }
    if in_rc(&st.width_minus_rect) {
        return EdHit::WidthMinus;
    }
    if in_rc(&st.width_input_rect) {
        return EdHit::WidthInput;
    }
    if in_rc(&st.width_plus_rect) {
        return EdHit::WidthPlus;
    }
    if in_rc(&st.height_minus_rect) {
        return EdHit::HeightMinus;
    }
    if in_rc(&st.height_input_rect) {
        return EdHit::HeightInput;
    }
    if in_rc(&st.height_plus_rect) {
        return EdHit::HeightPlus;
    }
    if in_rc(&st.add_floating_rect) {
        return EdHit::AddFloating;
    }
    if in_rc(&st.reset_rect) {
        return EdHit::ResetBtn;
    }
    if in_rc(&st.hotkey_rect) {
        return EdHit::DragHotkeyBtn;
    }
    if in_rc(&st.apply_rect) {
        return EdHit::ApplyBtn;
    }
    EdHit::None
}

fn render_controls() {
    let mut ctrl_hwnd = HWND::default();
    let ok = EDITOR_STATE.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(st) = borrow.as_mut() else { return false };
        ctrl_hwnd = st.ctrl_hwnd;
        let mut surf = match st.ctrl_surface.take() {
            Some(s) if s.width == CTRL_W && s.height == CTRL_H => s,
            _ => match AlphaSurface::new(CTRL_W, CTRL_H) {
                Some(s) => s,
                None => return false,
            },
        };
        let ac = crate::theme::current();
        let accent = ac.accent;
        let accent_br = ac.accent_border;
        let gx = 16i32;

        surf.clear(0);
        surf.fill_rect(0, 0, CTRL_W, CTRL_H, 255, ac.bg[0], ac.bg[1], ac.bg[2]);

        let font_title = create_ui_font(16, true, false);
        let font_btn = create_ui_font(14, false, true);
        let font_sub = create_ui_font(13, false, false);
        let font_small = create_ui_font(12, false, false);
        let font_dims = create_ui_font(19, true, false);

        st.tpl_rects.clear();
        st.monitor_tab_rects.clear();
        st.mode_grid_rect = RECT::default();
        st.mode_canvas_rect = RECT::default();
        st.cols_minus_rect = RECT::default();
        st.cols_plus_rect = RECT::default();
        st.rows_minus_rect = RECT::default();
        st.rows_plus_rect = RECT::default();
        st.split_minus_rect = RECT::default();
        st.split_plus_rect = RECT::default();
        st.spacing_minus_rect = RECT::default();
        st.spacing_plus_rect = RECT::default();
        st.dock_minus_rect = RECT::default();
        st.dock_plus_rect = RECT::default();
        st.add_floating_rect = RECT::default();

        // ----- Pestañas de monitor -----
        let n = st.monitors.len().max(1) as i32;
        let tab_w = ((528 - 6 * (n - 1)) / n).clamp(80, 180);
        let tab_h = 30;
        let mut tx = gx;
        for (i, m) in st.monitors.iter().enumerate() {
            let rc = RECT { left: tx, top: 14, right: tx + tab_w, bottom: 14 + tab_h };
            let is_act = st.active_mon_idx == i;
            let is_hov = st.hovered == EdHit::MonitorTab(i);
            let (r, g, b) = if is_act {
                (accent[0], accent[1], accent[2])
            } else if is_hov {
                (ac.surface_hover[0], ac.surface_hover[1], ac.surface_hover[2])
            } else {
                (ac.surface[0], ac.surface[1], ac.surface[2])
            };
            surf.fill_rounded_rect(rc.left, rc.top, tab_w, tab_h, 7, 255, r, g, b);
            let fg = if is_act { crate::theme::contrast_text(accent) } else { ac.text };
            let lbl = format!("Monitor {}{}", i + 1, if m.is_primary { " *" } else { "" });
            surf.draw_text(
                &lbl,
                rc.left + 4,
                rc.top,
                tab_w - 8,
                tab_h,
                font_sub,
                fg[0],
                fg[1],
                fg[2],
                (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
            );
            st.monitor_tab_rects.push(rc);
            tx += tab_w + 6;
        }

        // ----- Modo -----
        surf.draw_text(
            "Modo",
            gx + 14,
            54,
            54,
            30,
            font_sub,
            ac.text_secondary[0],
            ac.text_secondary[1],
            ac.text_secondary[2],
            (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
        );
        st.mode_grid_rect = RECT { left: gx + 72, top: 54, right: gx + 202, bottom: 84 };
        st.mode_canvas_rect = RECT { left: gx + 208, top: 54, right: gx + 338, bottom: 84 };
        for (rc, label, active, hit_sel) in [
            (st.mode_grid_rect, "Grid", st.mode == EditorMode::Grid, EdHit::ModeGrid),
            (st.mode_canvas_rect, "Canvas", st.mode == EditorMode::Canvas, EdHit::ModeCanvas),
        ] {
            let is_hov = st.hovered == hit_sel;
            let (r, g, b) = if active {
                (accent[0], accent[1], accent[2])
            } else if is_hov {
                (ac.surface_hover[0], ac.surface_hover[1], ac.surface_hover[2])
            } else {
                (ac.surface[0], ac.surface[1], ac.surface[2])
            };
            surf.fill_rounded_rect(rc.left, rc.top, rc.right - rc.left, 30, 7, 255, r, g, b);
            let fg = if active { crate::theme::contrast_text(accent) } else { ac.text };
            surf.draw_text(
                label,
                rc.left,
                rc.top,
                rc.right - rc.left,
                30,
                font_btn,
                fg[0],
                fg[1],
                fg[2],
                (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
            );
        }

        surf.fill_rect(gx, 94, 528, 1, 255, ac.divider[0], ac.divider[1], ac.divider[2]);

        // ----- Galería de plantillas paramétricas -----
        surf.draw_text(
            "Plantillas",
            gx + 2,
            100,
            200,
            20,
            font_title,
            ac.text[0],
            ac.text[1],
            ac.text[2],
            (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
        );
        let cards_top = 126i32;
        let kinds = [
            (TemplateKind::Columns, "Columnas"),
            (TemplateKind::Rows, "Filas"),
            (TemplateKind::Grid, "Cuadrícula"),
            (TemplateKind::Primary, "Principal"),
        ];
        for (ci, (kind, label)) in kinds.into_iter().enumerate() {
            let col = ci % 2;
            let row = ci / 2;
            let cw_card = 260;
            let ch_card = 84;
            let cx0 = gx + col as i32 * (cw_card + 8);
            let cy0 = cards_top + row as i32 * (ch_card + 8);
            let rc = RECT { left: cx0, top: cy0, right: cx0 + cw_card, bottom: cy0 + ch_card };
            st.tpl_rects.push((rc, kind));
            let is_act = st.tpl_kind == Some(kind);
            let is_hov = st.hovered == EdHit::TplCard(ci);
            let (r, g, b) = if is_act {
                (accent[0], accent[1], accent[2])
            } else if is_hov {
                (ac.surface_hover[0], ac.surface_hover[1], ac.surface_hover[2])
            } else {
                (ac.surface[0], ac.surface[1], ac.surface[2])
            };
            surf.fill_rounded_rect(rc.left, rc.top, cw_card, ch_card, 8, 255, r, g, b);
            if is_act {
                surf.draw_rounded_rect_outline(rc.left, rc.top, cw_card, ch_card, 8, 240, accent_br[0], accent_br[1], accent_br[2]);
            }
            let px0 = rc.left + 8;
            let py0 = rc.top + 8;
            let pw = (cw_card - 16) as f32;
            let ph = 44.0_f32;
            let pz = template_zones(kind, st.tpl_cols.min(4), st.tpl_rows.min(3), st.tpl_split_pct);
            let q = if is_act { crate::theme::contrast_text(accent) } else { accent };
            for z in pz {
                let l = px0 + (z.left * pw).round() as i32;
                let t = py0 + (z.top * ph).round() as i32;
                let r2 = px0 + (z.right * pw).round() as i32;
                let b2 = py0 + (z.bottom * ph).round() as i32;
                surf.fill_rounded_rect(l + 1, t + 1, (r2 - l - 2).max(2), (b2 - t - 2).max(2), 2, 235, q[0], q[1], q[2]);
            }
            let tfg = if is_act { crate::theme::contrast_text(accent) } else { ac.text };
            surf.draw_text(
                label,
                rc.left,
                rc.top + 56,
                cw_card,
                20,
                font_sub,
                tfg[0],
                tfg[1],
                tfg[2],
                (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
            );
        }

        // ----- Parámetros -----
        let row_h = 32;
        let mut sy = 312i32;
        let (mn, pl) = draw_stepper(
            &mut surf,
            &ac,
            font_sub,
            font_btn,
            gx,
            sy,
            "Columnas",
            &format!("{}", st.tpl_cols),
            st.hovered == EdHit::ColsMinus,
            st.hovered == EdHit::ColsPlus,
        );
        st.cols_minus_rect = mn;
        st.cols_plus_rect = pl;
        sy += row_h;
        let (mn, pl) = draw_stepper(
            &mut surf,
            &ac,
            font_sub,
            font_btn,
            gx,
            sy,
            "Filas",
            &format!("{}", st.tpl_rows),
            st.hovered == EdHit::RowsMinus,
            st.hovered == EdHit::RowsPlus,
        );
        st.rows_minus_rect = mn;
        st.rows_plus_rect = pl;
        sy += row_h;
        let (mn, pl) = draw_stepper(
            &mut surf,
            &ac,
            font_sub,
            font_btn,
            gx,
            sy,
            "Reparto",
            &format!("{} %", st.tpl_split_pct),
            st.hovered == EdHit::SplitMinus,
            st.hovered == EdHit::SplitPlus,
        );
        st.split_minus_rect = mn;
        st.split_plus_rect = pl;
        sy += row_h;
        let (mn, pl) = draw_stepper(
            &mut surf,
            &ac,
            font_sub,
            font_btn,
            gx,
            sy,
            "Espacio entre zonas",
            &format!("{} px", st.mon_cfg.zone_spacing),
            st.hovered == EdHit::SpacingMinus,
            st.hovered == EdHit::SpacingPlus,
        );
        st.spacing_minus_rect = mn;
        st.spacing_plus_rect = pl;
        sy += row_h;
        let (mn, pl) = draw_stepper(
            &mut surf,
            &ac,
            font_sub,
            font_btn,
            gx,
            sy,
            "Margen inferior (dock)",
            &format!("{} px", st.mon_cfg.dock_margin_bottom),
            st.hovered == EdHit::DockMinus,
            st.hovered == EdHit::DockPlus,
        );
        st.dock_minus_rect = mn;
        st.dock_plus_rect = pl;

        surf.fill_rect(gx, 480, 528, 1, 255, ac.divider[0], ac.divider[1], ac.divider[2]);

        // ----- Zona seleccionada -----
        let sel_info = st
            .selected_zone
            .and_then(|i| st.zone_rects.get(i).copied().map(|r| (i, r)));
        let sel_title = match sel_info {
            Some((i, _)) => {
                let floating = st.working_zones.get(i).is_some_and(|z| z.is_floating);
                format!("Zona seleccionada: {} · {}", i + 1, if floating { "Flotante" } else { "Fija" })
            }
            None => "Sin zona seleccionada".to_string(),
        };
        surf.draw_text(
            &sel_title,
            gx + 2,
            488,
            520,
            20,
            font_sub,
            ac.text_secondary[0],
            ac.text_secondary[1],
            ac.text_secondary[2],
            (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
        );
        let (sel_w_px, sel_h_px) = sel_info
            .map(|(_, r)| ((r.right - r.left).max(0), (r.bottom - r.top).max(0)))
            .unwrap_or((0, 0));
        let dims_txt = match sel_info {
            Some(_) => format!("{} × {} px", sel_w_px, sel_h_px),
            None => "—".to_string(),
        };
        surf.draw_text(
            &dims_txt,
            gx + 2,
            510,
            220,
            28,
            font_dims,
            ac.text[0],
            ac.text[1],
            ac.text[2],
            (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
        );
        if let Some((_, r)) = sel_info {
            surf.draw_text(
                &format!("X:{} · Y:{}", r.left, r.top),
                gx + 250,
                510,
                220,
                28,
                font_small,
                ac.text_secondary[0],
                ac.text_secondary[1],
                ac.text_secondary[2],
                (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
            );
        }
        let wy = 544i32;
        let hy0 = 578i32;
        st.width_minus_rect = RECT { left: gx + 352, top: wy, right: gx + 382, bottom: wy + 28 };
        st.width_input_rect = RECT { left: gx + 386, top: wy, right: gx + 466, bottom: wy + 28 };
        st.width_plus_rect = RECT { left: gx + 470, top: wy, right: gx + 500, bottom: wy + 28 };
        st.height_minus_rect = RECT { left: gx + 352, top: hy0, right: gx + 382, bottom: hy0 + 28 };
        st.height_input_rect = RECT { left: gx + 386, top: hy0, right: gx + 466, bottom: hy0 + 28 };
        st.height_plus_rect = RECT { left: gx + 470, top: hy0, right: gx + 500, bottom: hy0 + 28 };
        surf.draw_text(
            "Ancho",
            gx + 14,
            wy,
            200,
            28,
            font_sub,
            ac.text_secondary[0],
            ac.text_secondary[1],
            ac.text_secondary[2],
            (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
        );
        surf.draw_text(
            "Alto",
            gx + 14,
            hy0,
            200,
            28,
            font_sub,
            ac.text_secondary[0],
            ac.text_secondary[1],
            ac.text_secondary[2],
            (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
        );
        for (rc, glyph, hov) in [
            (st.width_minus_rect, "-", st.hovered == EdHit::WidthMinus),
            (st.width_plus_rect, "+", st.hovered == EdHit::WidthPlus),
            (st.height_minus_rect, "-", st.hovered == EdHit::HeightMinus),
            (st.height_plus_rect, "+", st.hovered == EdHit::HeightPlus),
        ] {
            let (r, g, b) = if hov {
                (ac.surface_hover[0], ac.surface_hover[1], ac.surface_hover[2])
            } else {
                (ac.surface[0], ac.surface[1], ac.surface[2])
            };
            surf.fill_rounded_rect(rc.left, rc.top, 30, 28, 6, 255, r, g, b);
            surf.draw_rounded_rect_outline(rc.left, rc.top, 30, 28, 6, 140, ac.border[0], ac.border[1], ac.border[2]);
            surf.draw_text(
                glyph,
                rc.left,
                rc.top,
                30,
                28,
                font_btn,
                ac.text[0],
                ac.text[1],
                ac.text[2],
                (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
            );
        }
        let w_edit = st.editing_dim == Some(1);
        let w_txt = if w_edit { format!("{}|", st.dim_buffer) } else { format!("{} px", sel_w_px) };
        for (rc, hov, editing, txt) in [
            (st.width_input_rect, st.hovered == EdHit::WidthInput, w_edit, w_txt),
            (
                st.height_input_rect,
                st.hovered == EdHit::HeightInput,
                st.editing_dim == Some(2),
                if st.editing_dim == Some(2) {
                    format!("{}|", st.dim_buffer)
                } else {
                    format!("{} px", sel_h_px)
                },
            ),
        ] {
            surf.fill_rounded_rect(
                rc.left,
                rc.top,
                80,
                28,
                6,
                255,
                if editing { 42 } else { 38 },
                if editing { 58 } else { 38 },
                if editing { 90 } else { 44 },
            );
            surf.draw_rounded_rect_outline(
                rc.left,
                rc.top,
                80,
                28,
                6,
                if editing || hov { 220 } else { 110 },
                80,
                160,
                245,
            );
            surf.draw_text(
                &txt,
                rc.left,
                rc.top,
                80,
                28,
                font_btn,
                248,
                248,
                252,
                (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
            );
        }

        st.add_floating_rect = RECT { left: gx, top: 614, right: gx + 528, bottom: 644 };
        {
            let rc = st.add_floating_rect;
            let hov = st.hovered == EdHit::AddFloating;
            let (r, g, b) = if hov { (130, 88, 216) } else { (112, 68, 198) };
            surf.fill_rounded_rect(rc.left, rc.top, rc.right - rc.left, 30, 7, 255, r, g, b);
            let fg = crate::theme::contrast_text([r, g, b]);
            surf.draw_text(
                "+ Añadir zona flotante",
                rc.left,
                rc.top,
                rc.right - rc.left,
                30,
                font_btn,
                fg[0],
                fg[1],
                fg[2],
                (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
            );
        }

        // ----- Acciones -----
        st.hotkey_rect = RECT { left: gx, top: 660, right: gx + 240, bottom: 694 };
        st.reset_rect = RECT { left: gx + 250, top: 660, right: gx + 352, bottom: 694 };
        st.apply_rect = RECT { left: gx + 362, top: 660, right: gx + 528, bottom: 694 };
        let draw_btn = |surf: &mut AlphaSurface, rc: RECT, txt: &str, hov: bool, accent_bg: Option<[u8; 3]>| {
            let (r, g, b) = if let Some(a) = accent_bg {
                if hov {
                    (
                        (a[0] as u16 + 22).min(255) as u8,
                        (a[1] as u16 + 22).min(255) as u8,
                        (a[2] as u16 + 22).min(255) as u8,
                    )
                } else {
                    (a[0], a[1], a[2])
                }
            } else if hov {
                (ac.surface_hover[0], ac.surface_hover[1], ac.surface_hover[2])
            } else {
                (ac.surface[0], ac.surface[1], ac.surface[2])
            };
            surf.fill_rounded_rect(rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, 7, 255, r, g, b);
            let fg = if accent_bg.is_some() {
                crate::theme::contrast_text([r, g, b])
            } else {
                ac.text
            };
            surf.draw_text(
                txt,
                rc.left,
                rc.top,
                rc.right - rc.left,
                rc.bottom - rc.top,
                font_btn,
                fg[0],
                fg[1],
                fg[2],
                (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
            );
        };
        draw_btn(
            &mut surf,
            st.hotkey_rect,
            &format!("Atajo: {}", drag_mods_label(st.config.fancyzones_drag_mods)),
            st.hovered == EdHit::DragHotkeyBtn,
            None,
        );
        draw_btn(&mut surf, st.reset_rect, "Reiniciar", st.hovered == EdHit::ResetBtn, None);
        let apply_accent = if st.saved_ticks > 0 { [40, 165, 92] } else { accent };
        let apply_label = if st.saved_ticks > 0 { "✓ Guardado" } else { "Aplicar y guardar" };
        draw_btn(
            &mut surf,
            st.apply_rect,
            apply_label,
            st.hovered == EdHit::ApplyBtn,
            Some(apply_accent),
        );

        let hint = if st.mode == EditorMode::Grid {
            "Arrastra para mover · doble clic divide · clic derecho borra · bordes ajustan"
        } else {
            "Lienzo: arrastra flotantes para mover · bordes para ajustar · clic derecho borra"
        };
        surf.draw_text(
            hint,
            gx,
            702,
            528,
            20,
            font_small,
            ac.text_secondary[0],
            ac.text_secondary[1],
            ac.text_secondary[2],
            (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
        );

        unsafe {
            let _ = DeleteObject(font_title);
            let _ = DeleteObject(font_btn);
            let _ = DeleteObject(font_sub);
            let _ = DeleteObject(font_small);
            let _ = DeleteObject(font_dims);
        }

        st.ctrl_surface = Some(surf);
        true
    });
    if ok && !ctrl_hwnd.0.is_null() {
        unsafe {
            let _ = InvalidateRect(ctrl_hwnd, None, false);
            let _ = UpdateWindow(ctrl_hwnd);
        }
    }
}

fn commit_dim_edit(st: &mut EditorState) {
    let Some(which) = st.editing_dim.take() else { return };
    if let Ok(val) = st.dim_buffer.trim().parse::<i32>() {
        if let Some(idx) = st.selected_zone {
            if idx < st.working_zones.len() && val >= 80 {
                let work = canvas_rect_for(st);
                if which == 1 {
                    apply_zone_pixel_width(&mut st.working_zones, idx, val, &work, st.mon_cfg.zone_spacing);
                } else {
                    apply_zone_pixel_height(&mut st.working_zones, idx, val, &work, st.mon_cfg.zone_spacing);
                }
                st.mon_cfg.active_preset = LayoutPreset::Custom;
                st.tpl_kind = None;
            }
        }
    }
    st.dim_buffer.clear();
}

/// Procesa una tecla en el editor. Devuelve (cambió_estado, cerrar_editor).
fn editor_key_down(st: &mut EditorState, vk: u16) -> (bool, bool) {
    if st.editing_dim.is_some() {
        if vk == VK_RETURN.0 {
            commit_dim_edit(st);
            return (true, false);
        }
        if vk == VK_BACK.0 {
            st.dim_buffer.pop();
            return (true, false);
        }
        if vk == VK_ESCAPE.0 {
            st.editing_dim = None;
            st.dim_buffer.clear();
            return (true, false);
        }
        return (false, false);
    }
    if vk == VK_DELETE.0 {
        st.last_click = None;
        if let Some(idx) = st.selected_zone {
            if idx < st.working_zones.len() {
                let floating = st.working_zones[idx].is_floating;
                if st.mode == EditorMode::Canvas && floating {
                    st.working_zones.remove(idx);
                    st.mon_cfg.active_preset = LayoutPreset::Custom;
                    st.tpl_kind = None;
                    st.selected_zone = if st.working_zones.is_empty() {
                        None
                    } else {
                        Some(idx.min(st.working_zones.len() - 1))
                    };
                    st.hover_zone = None;
                    return (true, false);
                } else if st.working_zones.len() > 1 {
                    remove_zone_collapse(&mut st.working_zones, idx);
                    st.selected_zone = Some(idx.min(st.working_zones.len() - 1));
                    st.mon_cfg.active_preset = LayoutPreset::Custom;
                    st.tpl_kind = None;
                    st.hover_zone = None;
                    return (true, false);
                }
            }
        }
        return (false, false);
    }
    if vk == VK_ESCAPE.0 {
        return (false, true);
    }
    (false, false)
}

/// Ejecuta la acción de un clic en la ventana de controles.
fn apply_control_action(st: &mut EditorState, hwnd: HWND, hit: EdHit) {
    match hit {
        EdHit::MonitorTab(i) => {
            if i < st.monitors.len() && i != st.active_mon_idx {
                save_current_mon_to_config(st);
                st.active_mon_idx = i;
                st.mon_cfg = st.config.config_for_monitor(&st.monitors[i].key);
                st.working_zones = st.mon_cfg.active_zones();
                st.selected_zone = if st.working_zones.is_empty() { None } else { Some(0) };
                st.hover_zone = None;
                st.hovered = EdHit::None;
                st.guide_x = None;
                st.guide_y = None;
                st.tpl_kind = None;
                reposition_canvas(st);
            }
        }
        EdHit::ModeGrid => {
            st.mode = EditorMode::Grid;
            st.hover_zone = None;
            st.guide_x = None;
            st.guide_y = None;
        }
        EdHit::ModeCanvas => {
            st.mode = EditorMode::Canvas;
            st.hover_zone = None;
            st.guide_x = None;
            st.guide_y = None;
            if st.selected_zone.is_some_and(|i| i >= st.working_zones.len()) {
                st.selected_zone = None;
            }
        }
        EdHit::TplCard(i) => {
            if let Some((_, kind)) = st.tpl_rects.get(i).copied() {
                st.tpl_kind = Some(kind);
                st.working_zones = template_zones(kind, st.tpl_cols, st.tpl_rows, st.tpl_split_pct);
                st.mon_cfg.active_preset = LayoutPreset::Custom;
                st.mode = EditorMode::Grid;
                st.selected_zone = if st.working_zones.is_empty() { None } else { Some(0) };
                st.hover_zone = None;
                st.guide_x = None;
                st.guide_y = None;
            }
        }
        EdHit::ColsMinus => {
            st.tpl_cols = st.tpl_cols.saturating_sub(1).max(1);
            reapply_tpl(st);
        }
        EdHit::ColsPlus => {
            st.tpl_cols = (st.tpl_cols + 1).min(6);
            reapply_tpl(st);
        }
        EdHit::RowsMinus => {
            st.tpl_rows = st.tpl_rows.saturating_sub(1).max(1);
            reapply_tpl(st);
        }
        EdHit::RowsPlus => {
            st.tpl_rows = (st.tpl_rows + 1).min(4);
            reapply_tpl(st);
        }
        EdHit::SplitMinus => {
            st.tpl_split_pct = (st.tpl_split_pct - 5).max(20);
            reapply_tpl(st);
        }
        EdHit::SplitPlus => {
            st.tpl_split_pct = (st.tpl_split_pct + 5).min(80);
            reapply_tpl(st);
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
                    let work = canvas_rect_for(st);
                    let cur = compute_zone_rects(&work, &st.working_zones, st.mon_cfg.zone_spacing)[idx];
                    let delta = if hit == EdHit::WidthPlus { 24 } else { -24 };
                    apply_zone_pixel_width(
                        &mut st.working_zones,
                        idx,
                        (cur.right - cur.left + delta).max(80),
                        &work,
                        st.mon_cfg.zone_spacing,
                    );
                    st.mon_cfg.active_preset = LayoutPreset::Custom;
                    st.tpl_kind = None;
                }
            }
        }
        EdHit::HeightMinus | EdHit::HeightPlus => {
            if let Some(idx) = st.selected_zone {
                if idx < st.working_zones.len() {
                    let work = canvas_rect_for(st);
                    let cur = compute_zone_rects(&work, &st.working_zones, st.mon_cfg.zone_spacing)[idx];
                    let delta = if hit == EdHit::HeightPlus { 24 } else { -24 };
                    apply_zone_pixel_height(
                        &mut st.working_zones,
                        idx,
                        (cur.bottom - cur.top + delta).max(80),
                        &work,
                        st.mon_cfg.zone_spacing,
                    );
                    st.mon_cfg.active_preset = LayoutPreset::Custom;
                    st.tpl_kind = None;
                }
            }
        }
        EdHit::AddFloating => {
            if st.working_zones.len() < 24 {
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
                st.tpl_kind = None;
                st.mode = EditorMode::Canvas;
                st.hover_zone = None;
            }
        }
        EdHit::ResetBtn => {
            st.working_zones = preset_zones(&LayoutPreset::PriorityGrid);
            st.mon_cfg.active_preset = LayoutPreset::PriorityGrid;
            st.tpl_kind = None;
            st.selected_zone = Some(0);
            st.hover_zone = None;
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
        EdHit::ApplyBtn => {
            save_current_mon_to_config(st);
            // Conservar las zonas asignadas por aplicación guardadas en disco
            if let Ok(disk) = std::fs::read_to_string(
                std::env::var_os("APPDATA")
                    .map(|p| std::path::PathBuf::from(p).join("RustPowerToys").join("config.json"))
                    .unwrap_or_default(),
            ) {
                if let Ok(disk_cfg) = serde_json::from_str::<AppConfig>(&disk) {
                    st.config.zone_assignments = disk_cfg.zone_assignments;
                }
            }
            st.config.save();
            update_fancyzones_config(st.config.clone());
            st.saved_ticks = 24;
            unsafe {
                let _ = SetTimer(hwnd, TIMER_FZ_SAVED, 70, None);
                let _ = PostMessageW(st.main_hwnd, WM_CONFIG_UPDATED, WPARAM(0), LPARAM(0));
            }
        }
        _ => {}
    }
}

// ----------------------------------------------------------------------------
// Ventana del lienzo (solo interacción con zonas)
// ----------------------------------------------------------------------------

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
                st.cursor = (x, y);
                if st.dragging_zone.is_some() || st.dragging_edge.is_some() {
                    if (x - st.drag_origin.0).abs() > 3 || (y - st.drag_origin.1).abs() > 3 {
                        st.drag_moved = true;
                    }
                }
                if (st.dragging_zone.is_some() || st.dragging_edge.is_some()) && !st.drag_moved {
                    return false;
                }
                if let Some((idx, gx, gy)) = st.dragging_zone {
                    if idx >= st.working_zones.len() {
                        return false;
                    }
                    let cr = canvas_rect_for(st);
                    let cw = (cr.right - cr.left).max(1) as f32;
                    let ch = (cr.bottom - cr.top).max(1) as f32;
                    let zw = st.working_zones[idx].right - st.working_zones[idx].left;
                    let zh = st.working_zones[idx].bottom - st.working_zones[idx].top;
                    let nx = (x - cr.left) as f32 / cw - gx;
                    let ny = (y - cr.top) as f32 / ch - gy;
                    let mut nl = nx.clamp(0.0, (1.0 - zw).max(0.0));
                    let mut nt = ny.clamp(0.0, (1.0 - zh).max(0.0));
                    let (vx, hy) = guide_lines(st, Some(idx));
                    // Ajuste magnético horizontal
                    let left_px = cr.left as f32 + nl * cw;
                    let right_px = left_px + zw * cw;
                    let cx_px = (left_px + right_px) * 0.5;
                    if let Some((delta, line)) = snap_axis(left_px, right_px, cx_px, &vx, 12.0) {
                        nl = ((left_px + delta - cr.left as f32) / cw).clamp(0.0, (1.0 - zw).max(0.0));
                        st.guide_x = Some(line);
                    } else {
                        st.guide_x = None;
                    }
                    // Ajuste magnético vertical
                    let top_px = cr.top as f32 + nt * ch;
                    let bot_px = top_px + zh * ch;
                    let cy_px = (top_px + bot_px) * 0.5;
                    if let Some((delta, line)) = snap_axis(top_px, bot_px, cy_px, &hy, 12.0) {
                        nt = ((top_px + delta - cr.top as f32) / ch).clamp(0.0, (1.0 - zh).max(0.0));
                        st.guide_y = Some(line);
                    } else {
                        st.guide_y = None;
                    }
                    let z = &mut st.working_zones[idx];
                    z.left = nl;
                    z.top = nt;
                    z.right = nl + zw;
                    z.bottom = nt + zh;
                    st.hover_zone = Some(idx);
                    st.selected_zone = Some(idx);
                    st.mon_cfg.active_preset = LayoutPreset::Custom;
                    st.tpl_kind = None;
                    return true;
                }
                if let (Some(side), Some(sel)) = (st.dragging_edge, st.selected_zone) {
                    if sel >= st.working_zones.len() {
                        return false;
                    }
                    let cr = canvas_rect_for(st);
                    let cw = (cr.right - cr.left).max(1) as f32;
                    let ch = (cr.bottom - cr.top).max(1) as f32;
                    let (vx, hy) = guide_lines(st, Some(sel));
                    let (sx, gx) = snap_px(x, &vx, 10);
                    let (sy, gy) = snap_px(y, &hy, 10);
                    let nx = (sx - cr.left) as f32 / cw;
                    let ny = (sy - cr.top) as f32 / ch;
                    st.guide_x = gx;
                    st.guide_y = gy;
                    match side {
                        EdgeSide::Left | EdgeSide::Right => {
                            adjust_zone_edge(&mut st.working_zones, sel, side, nx)
                        }
                        EdgeSide::Top | EdgeSide::Bottom => {
                            adjust_zone_edge(&mut st.working_zones, sel, side, ny)
                        }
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
                    st.tpl_kind = None;
                    return true;
                }

                let (zone, edge) = zone_or_edge_at(st, x, y);
                let hit = if edge.is_some() {
                    EdHit::EdgeHandle(edge.unwrap_or(EdgeSide::Left))
                } else if let Some(i) = zone {
                    EdHit::Zone(i)
                } else {
                    EdHit::None
                };
                let new_hover_zone = if edge.is_some() { zone } else { zone };
                let ngx = None;
                let ngy = None;
                let changed = st.hovered != hit
                    || st.hover_zone != new_hover_zone
                    || st.guide_x != ngx
                    || st.guide_y != ngy;
                if changed {
                    st.hovered = hit;
                    st.hover_zone = new_hover_zone;
                    st.guide_x = ngx;
                    st.guide_y = ngy;
                }
                changed
            });
            if changed {
                render_canvas();
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut capture = false;
            EDITOR_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return };
                st.cursor = (x, y);
                st.drag_origin = (x, y);
                st.drag_moved = false;
                let (zone, edge) = zone_or_edge_at(st, x, y);
                if let Some(i) = zone {
                    st.selected_zone = Some(i);
                    st.hover_zone = Some(i);
                }
                if let Some(side) = edge {
                    st.pressed = EdHit::EdgeHandle(side);
                    st.dragging_edge = Some(side);
                    capture = true;
                } else if let Some(i) = zone {
                    st.pressed = EdHit::Zone(i);
                    if i < st.working_zones.len() {
                        let cr = canvas_rect_for(st);
                        let cw = (cr.right - cr.left).max(1) as f32;
                        let ch = (cr.bottom - cr.top).max(1) as f32;
                        let nx = (x - cr.left) as f32 / cw;
                        let ny = (y - cr.top) as f32 / ch;
                        let z = &st.working_zones[i];
                        st.dragging_zone = Some((i, nx - z.left, ny - z.top));
                        capture = true;
                    }
                } else {
                    st.pressed = EdHit::None;
                }
            });
            if capture {
                unsafe {
                    SetCapture(hwnd);
                }
            }
            raise_editor_controls();
            render_canvas();
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut release_capture = false;
            EDITOR_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return };
                st.cursor = (x, y);
                let was_dragging = st.dragging_edge.is_some() || st.dragging_zone.is_some();
                let moved = st.drag_moved;
                if was_dragging {
                    st.dragging_edge = None;
                    st.dragging_zone = None;
                    st.guide_x = None;
                    st.guide_y = None;
                    release_capture = true;
                    if moved {
                        st.pressed = EdHit::None;
                        st.last_click = None;
                        return;
                    }
                }
                let was = st.pressed;
                st.pressed = EdHit::None;
                let (zone, edge) = zone_or_edge_at(st, x, y);
                if edge.is_some() || zone.is_none() || moved {
                    st.last_click = None;
                    return;
                }
                let i = zone.unwrap_or(0);
                let hit = EdHit::Zone(i);
                if hit != was {
                    st.last_click = None;
                    return;
                }
                if st.mode == EditorMode::Grid {
                    let now = Instant::now();
                    let is_double = st.last_click.is_some_and(|(idx, t)| {
                        idx == i && now.duration_since(t) <= Duration::from_millis(450)
                    });
                    if is_double {
                        st.last_click = None;
                        let cr = canvas_rect_for(st);
                        let cw = (cr.right - cr.left).max(1) as f32;
                        let ch = (cr.bottom - cr.top).max(1) as f32;
                        let nx = ((x - cr.left) as f32 / cw).clamp(0.0, 1.0);
                        let ny = ((y - cr.top) as f32 / ch).clamp(0.0, 1.0);
                        let aspect = cw / ch;
                        if divide_zone(&mut st.working_zones, i, nx, ny, aspect) {
                            st.mon_cfg.active_preset = LayoutPreset::Custom;
                            st.tpl_kind = None;
                            st.selected_zone = Some(i);
                            st.hover_zone = Some(i);
                        }
                    } else {
                        st.last_click = Some((i, now));
                        st.selected_zone = Some(i);
                    }
                    st.guide_x = None;
                    st.guide_y = None;
                } else {
                    st.last_click = None;
                    st.selected_zone = Some(i);
                    st.guide_x = None;
                    st.guide_y = None;
                }
            });
            if release_capture {
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            render_editor();
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            if lparam.0 as isize == hwnd.0 as isize {
                return LRESULT(0);
            }
            let changed = EDITOR_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return false };
                if st.dragging_edge.is_some() || st.dragging_zone.is_some() {
                    st.dragging_edge = None;
                    st.dragging_zone = None;
                    st.pressed = EdHit::None;
                    st.guide_x = None;
                    st.guide_y = None;
                    return true;
                }
                false
            });
            if changed {
                render_canvas();
            }
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            EDITOR_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return };
                st.last_click = None;
                let (zone, _) = zone_or_edge_at(st, x, y);
                let Some(i) = zone else { return };
                if i >= st.working_zones.len() {
                    return;
                }
                let floating = st.working_zones[i].is_floating;
                if st.mode == EditorMode::Canvas {
                    if floating {
                        st.working_zones.remove(i);
                        st.mon_cfg.active_preset = LayoutPreset::Custom;
                        st.tpl_kind = None;
                        st.selected_zone = if st.working_zones.is_empty() {
                            None
                        } else {
                            Some(i.min(st.working_zones.len() - 1))
                        };
                        st.hover_zone = None;
                    }
                } else if st.working_zones.len() > 1 {
                    remove_zone_collapse(&mut st.working_zones, i);
                    st.mon_cfg.active_preset = LayoutPreset::Custom;
                    st.tpl_kind = None;
                    st.selected_zone = if st.working_zones.is_empty() {
                        None
                    } else {
                        Some(i.min(st.working_zones.len() - 1))
                    };
                    st.hover_zone = None;
                }
                st.guide_x = None;
                st.guide_y = None;
            });
            raise_editor_controls();
            render_editor();
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            let (changed, close_now) = EDITOR_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return (false, false) };
                editor_key_down(st, vk)
            });
            if close_now {
                close_editor_window();
            } else if changed {
                render_editor();
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

// ----------------------------------------------------------------------------
// Ventana de controles (marco nativo, botones y opciones)
// ----------------------------------------------------------------------------

unsafe extern "system" fn fz_controls_wnd_proc(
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
                let hit = hit_test_controls(st, x, y);
                if st.hovered != hit {
                    st.hovered = hit;
                    true
                } else {
                    false
                }
            });
            if changed {
                render_controls();
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            EDITOR_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return };
                st.pressed = hit_test_controls(st, x, y);
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut rerender = false;
            EDITOR_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return };
                let hit = hit_test_controls(st, x, y);
                let was = st.pressed;
                st.pressed = EdHit::None;
                if hit != was {
                    return;
                }
                if hit != EdHit::WidthInput && hit != EdHit::HeightInput {
                    commit_dim_edit(st);
                }
                apply_control_action(st, hwnd, hit);
                rerender = true;
            });
            if rerender {
                render_editor();
            }
            LRESULT(0)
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
                render_controls();
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            let (changed, close_now) = EDITOR_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return (false, false) };
                editor_key_down(st, vk)
            });
            if close_now {
                close_editor_window();
            } else if changed {
                render_editor();
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_FZ_SAVED {
                let mut ok = false;
                EDITOR_STATE.with(|cell| {
                    let mut borrow = cell.borrow_mut();
                    let Some(st) = borrow.as_mut() else { return };
                    if st.saved_ticks > 0 {
                        st.saved_ticks -= 1;
                    }
                    if st.saved_ticks == 0 {
                        let _ = KillTimer(hwnd, TIMER_FZ_SAVED);
                    }
                    ok = true;
                });
                if ok {
                    render_controls();
                }
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_PAINT => {
            paint_controls();
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_CLOSE => {
            close_editor_window();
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
    fn test_template_zones_parametricas() {
        let cols = template_zones(TemplateKind::Columns, 4, 2, 55);
        assert_eq!(cols.len(), 4);
        assert!((cols[0].right - 0.25).abs() < 1e-4);
        assert!((cols[3].right - 1.0).abs() < 1e-4);

        let grid = template_zones(TemplateKind::Grid, 3, 2, 55);
        assert_eq!(grid.len(), 6);

        let prim = template_zones(TemplateKind::Primary, 2, 3, 40);
        assert_eq!(prim.len(), 4);
        assert!((prim[0].right - 0.40).abs() < 1e-4);
        assert!((prim[1].left - 0.40).abs() < 1e-4);
    }

    #[test]
    fn test_adjust_narrow_floating_zone_does_not_panic() {
        let mut zones = vec![ZoneNorm {
            left: 0.0,
            top: 0.0,
            right: 0.01,
            bottom: 0.01,
            is_floating: true,
        }];
        adjust_zone_edge(&mut zones, 0, EdgeSide::Left, 0.5);
        adjust_zone_edge(&mut zones, 0, EdgeSide::Right, 0.5);
        adjust_zone_edge(&mut zones, 0, EdgeSide::Top, 0.5);
        adjust_zone_edge(&mut zones, 0, EdgeSide::Bottom, 0.5);
        assert!(zones[0].left <= zones[0].right);
        assert!(zones[0].top <= zones[0].bottom);
    }

    #[test]
    fn test_divide_zone_grid() {
        let mut zones = template_zones(TemplateKind::Columns, 1, 1, 55);
        let aspect = 1920.0_f32 / 1080.0;
        assert!(divide_zone(&mut zones, 0, 0.3, 0.5, aspect));
        assert_eq!(zones.len(), 2);
        assert!((zones[0].right - 0.3).abs() < 1e-4);
        assert!((zones[1].left - 0.3).abs() < 1e-4);
        assert!((zones[1].right - 1.0).abs() < 1e-4);
        // Las zonas flotantes no se dividen
        let mut fl = vec![ZoneNorm { left: 0.2, top: 0.2, right: 0.8, bottom: 0.8, is_floating: true }];
        assert!(!divide_zone(&mut fl, 0, 0.5, 0.5, aspect));
        assert_eq!(fl.len(), 1);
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
