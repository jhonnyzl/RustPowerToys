use std::cell::RefCell;
use std::time::Instant;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, GetMonitorInfoW,
    MonitorFromPoint, DT_CENTER, DT_SINGLELINE, DT_VCENTER, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    BeginDeferWindowPos, CallNextHookEx, CreateWindowExW, DefWindowProcW, DeferWindowPos,
    DestroyWindow, EndDeferWindowPos, GetCursorPos, PostMessageW, SetForegroundWindow,
    SetWindowsHookExW, ShowWindow, UnhookWindowsHookEx, HDWP, HHOOK, HMENU, HWND_TOPMOST,
    IDC_ARROW, KBDLLHOOKSTRUCT, MSLLHOOKSTRUCT, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SW_SHOW, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_APP, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONDOWN, WS_EX_LAYERED, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::win_utils::{
    capture_screen_bgra, copy_text_to_clipboard, create_ui_font, primary_monitor_work_rect,
    register_window_class, rgb_colorref, to_wide, AlphaSurface,
};

const WM_RULER_MOVE: u32 = WM_APP + 40;
const WM_RULER_DOWN: u32 = WM_APP + 41;
const WM_RULER_UP: u32 = WM_APP + 42;
const WM_RULER_CLOSE: u32 = WM_APP + 43;

const TB_W: i32 = 264;
const TB_H: i32 = 46;
const BADGE_W: i32 = 104;
const BADGE_H: i32 = 28;
const CAP_LEN: i32 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RulerMode {
    Bounds,
    Spacing,
    Horizontal,
    Vertical,
}

struct MonitorCapture {
    rect: RECT,
    bgra: Vec<u8>,
}

struct RulerState {
    toolbar_hwnd: HWND,
    /// 0: H/Top, 1: V/Left, 2: Bottom / Cap-L, 3: Right / Cap-R, 4: Cap-T, 5: Cap-B
    lines: [HWND; 6],
    line_visible: [bool; 6],
    badge_hwnd: HWND,
    badge_visible: bool,
    badge_text: String,
    badge_pos: POINT,
    mouse_hook: HHOOK,
    kbd_hook: HHOOK,
    captures: Vec<MonitorCapture>,
    active_cap: usize,
    tb_screen_rect: RECT,
    mode: RulerMode,
    cursor: POINT,
    drag_start: Option<POINT>,
    drag_end: Option<POINT>,
    hovered_btn: Option<usize>,
    btn_rects: [RECT; 5],
    edge_threshold: i32,
    pending_move: bool,
    last_update: Instant,
}

thread_local! {
    static RULER_STATE: RefCell<Option<RulerState>> = const { RefCell::new(None) };
}

fn monitor_bounds_at_cursor(pt: POINT) -> RECT {
    unsafe {
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut info).as_bool() {
            return info.rcMonitor;
        }
    }
    primary_monitor_work_rect()
}

pub fn start_screen_ruler() {
    stop_screen_ruler();

    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }

    let mon_rect = monitor_bounds_at_cursor(pt);
    let mw = mon_rect.right - mon_rect.left;
    let mh = mon_rect.bottom - mon_rect.top;
    let screen_bgra = capture_screen_bgra(mon_rect.left, mon_rect.top, mw, mh);
    let captures = vec![MonitorCapture { rect: mon_rect, bgra: screen_bgra }];

    let line_class = "RustPowerToys_RulerLine";
    let badge_class = "RustPowerToys_RulerBadge";
    let tb_class = "RustPowerToys_RulerToolbar";
    let _ = register_window_class(line_class, Some(line_wnd_proc), IDC_ARROW);
    let _ = register_window_class(badge_class, Some(badge_wnd_proc), IDC_ARROW);
    let _ = register_window_class(tb_class, Some(toolbar_wnd_proc), IDC_ARROW);

    let wide_line = to_wide(line_class);
    let wide_badge = to_wide(badge_class);
    let wide_empty = to_wide("");

    let create_line = || unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT,
            PCWSTR(wide_line.as_ptr()),
            PCWSTR(wide_empty.as_ptr()),
            WS_POPUP,
            0,
            0,
            2,
            2,
            HWND::default(),
            HMENU::default(),
            None,
            None,
        )
        .unwrap_or_default()
    };

    let lines = [
        create_line(),
        create_line(),
        create_line(),
        create_line(),
        create_line(),
        create_line(),
    ];

    let badge_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT,
            PCWSTR(wide_badge.as_ptr()),
            PCWSTR(wide_empty.as_ptr()),
            WS_POPUP,
            0,
            0,
            BADGE_W,
            BADGE_H,
            HWND::default(),
            HMENU::default(),
            None,
            None,
        )
        .unwrap_or_default()
    };

    let work = primary_monitor_work_rect();
    let tb_x = work.left + ((work.right - work.left) - TB_W) / 2;
    let tb_y = work.top + 14;
    let tb_screen_rect = RECT {
        left: tb_x,
        top: tb_y,
        right: tb_x + TB_W,
        bottom: tb_y + TB_H,
    };

    let wide_tb = to_wide(tb_class);
    let wide_tb_title = to_wide("RulerToolbar");
    let toolbar_hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            PCWSTR(wide_tb.as_ptr()),
            PCWSTR(wide_tb_title.as_ptr()),
            WS_POPUP,
            tb_x,
            tb_y,
            TB_W,
            TB_H,
            HWND::default(),
            HMENU::default(),
            None,
            None,
        )
        .unwrap_or_default()
    };

    if toolbar_hwnd.0.is_null() {
        for h in lines {
            unsafe { let _ = DestroyWindow(h); }
        }
        unsafe { let _ = DestroyWindow(badge_hwnd); }
        return;
    }

    let btn_rects = [
        RECT { left: 8, top: 6, right: 50, bottom: 40 },
        RECT { left: 54, top: 6, right: 96, bottom: 40 },
        RECT { left: 100, top: 6, right: 142, bottom: 40 },
        RECT { left: 146, top: 6, right: 188, bottom: 40 },
        RECT { left: 212, top: 6, right: 256, bottom: 40 },
    ];

    let mouse_hook = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(ruler_mouse_proc), None, 0) }
        .unwrap_or_default();
    let kbd_hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(ruler_kbd_proc), None, 0) }
        .unwrap_or_default();

    RULER_STATE.with(|cell| {
        *cell.borrow_mut() = Some(RulerState {
            toolbar_hwnd,
            lines,
            line_visible: [false; 6],
            badge_hwnd,
            badge_visible: false,
            badge_text: String::new(),
            badge_pos: POINT::default(),
            mouse_hook,
            kbd_hook,
            captures,
            active_cap: 0,
            tb_screen_rect,
            mode: RulerMode::Spacing,
            cursor: pt,
            drag_start: None,
            drag_end: None,
            hovered_btn: None,
            btn_rects,
            edge_threshold: 20,
            pending_move: false,
            last_update: Instant::now(),
        });
    });

    render_toolbar();
    unsafe {
        let _ = ShowWindow(toolbar_hwnd, SW_SHOW);
        let _ = SetForegroundWindow(toolbar_hwnd);
    }
    update_ruler_geometry();
}

fn stop_screen_ruler() {
    RULER_STATE.with(|cell| {
        if let Some(st) = cell.borrow_mut().take() {
            unsafe {
                if !st.mouse_hook.is_invalid() {
                    let _ = UnhookWindowsHookEx(st.mouse_hook);
                }
                if !st.kbd_hook.is_invalid() {
                    let _ = UnhookWindowsHookEx(st.kbd_hook);
                }
                let _ = DestroyWindow(st.toolbar_hwnd);
                let _ = DestroyWindow(st.badge_hwnd);
                for h in st.lines {
                    let _ = DestroyWindow(h);
                }
            }
        }
    });
}

#[inline]
fn is_edge_between(bgra: &[u8], idx_a: usize, idx_b: usize, thr: i32) -> bool {
    let db = (bgra[idx_a] as i32 - bgra[idx_b] as i32).abs();
    let dg = (bgra[idx_a + 1] as i32 - bgra[idx_b + 1] as i32).abs();
    let dr = (bgra[idx_a + 2] as i32 - bgra[idx_b + 2] as i32).abs();
    (dr + dg + db) >= thr || dr.max(dg).max(db) >= (thr / 2)
}

fn find_edges_in_buf(bgra: &[u8], w: i32, h: i32, lx: i32, ly: i32, thr: i32) -> (i32, i32, i32, i32) {
    let x = lx.clamp(0, w - 1);
    let y = ly.clamp(0, h - 1);

    // Local gradient edge detection: ignores smooth gradients, catches sharp & anti-aliased edges
    let mut left = x;
    while left > 0 {
        let cur = ((y * w + left) * 4) as usize;
        let prev1 = ((y * w + (left - 1)) * 4) as usize;
        if is_edge_between(bgra, cur, prev1, thr) {
            break;
        }
        left -= 1;
    }

    let mut right = x;
    while right < w - 1 {
        let cur = ((y * w + right) * 4) as usize;
        let next1 = ((y * w + (right + 1)) * 4) as usize;
        if is_edge_between(bgra, cur, next1, thr) {
            break;
        }
        right += 1;
    }

    let mut top = y;
    while top > 0 {
        let cur = ((top * w + x) * 4) as usize;
        let prev1 = (((top - 1) * w + x) * 4) as usize;
        if is_edge_between(bgra, cur, prev1, thr) {
            break;
        }
        top -= 1;
    }

    let mut bottom = y;
    while bottom < h - 1 {
        let cur = ((bottom * w + x) * 4) as usize;
        let next1 = (((bottom + 1) * w + x) * 4) as usize;
        if is_edge_between(bgra, cur, next1, thr) {
            break;
        }
        bottom += 1;
    }

    (left, top, right, bottom)
}

fn ensure_active_monitor(state: &mut RulerState) {
    let pt = state.cursor;
    let cur_rc = state.captures[state.active_cap].rect;
    if pt.x >= cur_rc.left && pt.x < cur_rc.right && pt.y >= cur_rc.top && pt.y < cur_rc.bottom {
        return;
    }
    if let Some(idx) = state.captures.iter().position(|c| {
        pt.x >= c.rect.left && pt.x < c.rect.right && pt.y >= c.rect.top && pt.y < c.rect.bottom
    }) {
        state.active_cap = idx;
        return;
    }
    let mon_rect = monitor_bounds_at_cursor(pt);
    let mw = mon_rect.right - mon_rect.left;
    let mh = mon_rect.bottom - mon_rect.top;
    let bgra = capture_screen_bgra(mon_rect.left, mon_rect.top, mw, mh);
    state.captures.push(MonitorCapture { rect: mon_rect, bgra });
    state.active_cap = state.captures.len() - 1;
}

fn find_edges(state: &RulerState, lx: i32, ly: i32) -> (i32, i32, i32, i32) {
    let cap = &state.captures[state.active_cap];
    let w = cap.rect.right - cap.rect.left;
    let h = cap.rect.bottom - cap.rect.top;
    find_edges_in_buf(&cap.bgra, w, h, lx, ly, state.edge_threshold)
}

fn defer_place(
    hdwp: &mut HDWP,
    hwnd: HWND,
    was_visible: &mut bool,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    show: bool,
) {
    unsafe {
        if show && w > 0 && h > 0 {
            let (insert_after, flags) = if *was_visible {
                (HWND::default(), SWP_NOACTIVATE | SWP_NOZORDER)
            } else {
                *was_visible = true;
                (HWND_TOPMOST, SWP_NOACTIVATE | SWP_SHOWWINDOW)
            };
            if let Ok(next) = DeferWindowPos(*hdwp, hwnd, insert_after, x, y, w, h, flags) {
                *hdwp = next;
            }
        } else if *was_visible {
            *was_visible = false;
            if let Ok(next) = DeferWindowPos(
                *hdwp,
                hwnd,
                HWND::default(),
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_HIDEWINDOW,
            ) {
                *hdwp = next;
            }
        }
    }
}

fn render_badge(hwnd: HWND, text: &str, x: i32, y: i32) {
    let Some(mut surf) = AlphaSurface::new(BADGE_W, BADGE_H) else { return };
    surf.clear(0);
    surf.fill_rounded_rect(0, 0, BADGE_W, BADGE_H, 7, 235, 38, 36, 35);
    surf.draw_rounded_rect_outline(0, 0, BADGE_W, BADGE_H, 7, 170, 105, 100, 98);
    let font = create_ui_font(14, false, true);
    surf.draw_text(
        text,
        0,
        0,
        BADGE_W,
        BADGE_H,
        font,
        245,
        245,
        245,
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
    );
    unsafe {
        let _ = DeleteObject(font);
    }
    surf.present(hwnd, x, y);
}

fn update_ruler_geometry() {
    RULER_STATE.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(st) = borrow.as_mut() else { return };

        let over_tb = st.cursor.x >= st.tb_screen_rect.left
            && st.cursor.x <= st.tb_screen_rect.right
            && st.cursor.y >= st.tb_screen_rect.top
            && st.cursor.y <= st.tb_screen_rect.bottom;

        let Ok(mut hdwp) = (unsafe { BeginDeferWindowPos(7) }) else { return };

        if over_tb {
            for i in 0..6 {
                defer_place(&mut hdwp, st.lines[i], &mut st.line_visible[i], 0, 0, 0, 0, false);
            }
            defer_place(&mut hdwp, st.badge_hwnd, &mut st.badge_visible, 0, 0, 0, 0, false);
            unsafe { let _ = EndDeferWindowPos(hdwp); }
            return;
        }

        ensure_active_monitor(st);
        let active_rect = st.captures[st.active_cap].rect;
        let ox = active_rect.left;
        let oy = active_rect.top;
        let mw = active_rect.right - active_rect.left;
        let mh = active_rect.bottom - active_rect.top;
        let lx = st.cursor.x - ox;
        let ly = st.cursor.y - oy;

        let mut new_badge_text = String::new();
        let mut bx = 0;
        let mut by = 0;

        match st.mode {
            RulerMode::Bounds => {
                let (l, t, r, b) = if let (Some(p0), Some(p1)) = (st.drag_start, st.drag_end) {
                    (
                        (p0.x - ox).min(p1.x - ox),
                        (p0.y - oy).min(p1.y - oy),
                        (p0.x - ox).max(p1.x - ox),
                        (p0.y - oy).max(p1.y - oy),
                    )
                } else {
                    find_edges(st, lx, ly)
                };
                let bw = (r - l + 1).max(2);
                let bh = (b - t + 1).max(2);
                defer_place(&mut hdwp, st.lines[0], &mut st.line_visible[0], ox + l, oy + t, bw, 2, true);
                defer_place(&mut hdwp, st.lines[1], &mut st.line_visible[1], ox + l, oy + t, 2, bh, true);
                defer_place(&mut hdwp, st.lines[2], &mut st.line_visible[2], ox + l, oy + b - 1, bw, 2, true);
                defer_place(&mut hdwp, st.lines[3], &mut st.line_visible[3], ox + r - 1, oy + t, 2, bh, true);
                defer_place(&mut hdwp, st.lines[4], &mut st.line_visible[4], 0, 0, 0, 0, false);
                defer_place(&mut hdwp, st.lines[5], &mut st.line_visible[5], 0, 0, 0, 0, false);

                new_badge_text = format!("{} × {} px", bw, bh);
                bx = (ox + (l + r) / 2 - BADGE_W / 2).clamp(ox + 4, ox + mw - BADGE_W - 4);
                by = (oy + t - BADGE_H - 8).clamp(oy + 4, oy + mh - BADGE_H - 4);
            }
            RulerMode::Spacing => {
                let (l, t, r, b) = find_edges(st, lx, ly);
                let w_px = (r - l + 1).max(1);
                let h_px = (b - t + 1).max(1);
                // Main H & V lines
                defer_place(&mut hdwp, st.lines[0], &mut st.line_visible[0], ox + l, oy + ly - 1, w_px, 2, true);
                defer_place(&mut hdwp, st.lines[1], &mut st.line_visible[1], ox + lx - 1, oy + t, 2, h_px, true);
                // 4 perpendicular end-caps (├ ┤ ┬ ┴)
                defer_place(&mut hdwp, st.lines[2], &mut st.line_visible[2], ox + l, oy + ly - CAP_LEN / 2, 2, CAP_LEN, true);
                defer_place(&mut hdwp, st.lines[3], &mut st.line_visible[3], ox + r - 1, oy + ly - CAP_LEN / 2, 2, CAP_LEN, true);
                defer_place(&mut hdwp, st.lines[4], &mut st.line_visible[4], ox + lx - CAP_LEN / 2, oy + t, CAP_LEN, 2, true);
                defer_place(&mut hdwp, st.lines[5], &mut st.line_visible[5], ox + lx - CAP_LEN / 2, oy + b - 1, CAP_LEN, 2, true);

                new_badge_text = format!("{} × {} px", w_px, h_px);
                bx = (st.cursor.x - BADGE_W - 14).clamp(ox + 4, ox + mw - BADGE_W - 4);
                by = (st.cursor.y + 14).clamp(oy + 4, oy + mh - BADGE_H - 4);
            }
            RulerMode::Horizontal => {
                let (l, _t, r, _b) = find_edges(st, lx, ly);
                let w_px = (r - l + 1).max(1);
                defer_place(&mut hdwp, st.lines[0], &mut st.line_visible[0], ox + l, oy + ly - 1, w_px, 2, true);
                defer_place(&mut hdwp, st.lines[1], &mut st.line_visible[1], 0, 0, 0, 0, false);
                defer_place(&mut hdwp, st.lines[2], &mut st.line_visible[2], ox + l, oy + ly - CAP_LEN / 2, 2, CAP_LEN, true);
                defer_place(&mut hdwp, st.lines[3], &mut st.line_visible[3], ox + r - 1, oy + ly - CAP_LEN / 2, 2, CAP_LEN, true);
                defer_place(&mut hdwp, st.lines[4], &mut st.line_visible[4], 0, 0, 0, 0, false);
                defer_place(&mut hdwp, st.lines[5], &mut st.line_visible[5], 0, 0, 0, 0, false);

                new_badge_text = format!("{} px", w_px);
                bx = (ox + (l + r) / 2 - BADGE_W / 2).clamp(ox + 4, ox + mw - BADGE_W - 4);
                by = (st.cursor.y + 14).clamp(oy + 4, oy + mh - BADGE_H - 4);
            }
            RulerMode::Vertical => {
                let (_l, t, _r, b) = find_edges(st, lx, ly);
                let h_px = (b - t + 1).max(1);
                defer_place(&mut hdwp, st.lines[0], &mut st.line_visible[0], 0, 0, 0, 0, false);
                defer_place(&mut hdwp, st.lines[1], &mut st.line_visible[1], ox + lx - 1, oy + t, 2, h_px, true);
                defer_place(&mut hdwp, st.lines[2], &mut st.line_visible[2], 0, 0, 0, 0, false);
                defer_place(&mut hdwp, st.lines[3], &mut st.line_visible[3], 0, 0, 0, 0, false);
                defer_place(&mut hdwp, st.lines[4], &mut st.line_visible[4], ox + lx - CAP_LEN / 2, oy + t, CAP_LEN, 2, true);
                defer_place(&mut hdwp, st.lines[5], &mut st.line_visible[5], ox + lx - CAP_LEN / 2, oy + b - 1, CAP_LEN, 2, true);

                new_badge_text = format!("{} px", h_px);
                bx = (st.cursor.x + 14).clamp(ox + 4, ox + mw - BADGE_W - 4);
                by = (oy + (t + b) / 2 - BADGE_H / 2).clamp(oy + 4, oy + mh - BADGE_H - 4);
            }
        }

        let text_changed = st.badge_text != new_badge_text;
        let was_hidden = !st.badge_visible;
        st.badge_text = new_badge_text;
        st.badge_pos = POINT { x: bx, y: by };

        defer_place(&mut hdwp, st.badge_hwnd, &mut st.badge_visible, bx, by, BADGE_W, BADGE_H, true);
        unsafe { let _ = EndDeferWindowPos(hdwp); }

        if text_changed || was_hidden {
            render_badge(st.badge_hwnd, &st.badge_text, bx, by);
        }
    });
}

fn render_toolbar() {
    RULER_STATE.with(|cell| {
        let borrow = cell.borrow();
        let Some(st) = borrow.as_ref() else { return };
        let Some(mut surf) = AlphaSurface::new(TB_W, TB_H) else { return };

        let t = crate::theme::current();
        surf.clear(0);
        surf.fill_rounded_rect(0, 0, TB_W, TB_H, 10, 245, t.bg[0], t.bg[1], t.bg[2]);
        surf.draw_rounded_rect_outline(0, 0, TB_W, TB_H, 10, 180, t.border[0], t.border[1], t.border[2]);

        let icons = ["[+]", "┼", "├──┤", "I", "✕"];
        let font = create_ui_font(16, true, false);
        let font_sm = create_ui_font(13, true, false);

        for (i, rc) in st.btn_rects.iter().enumerate() {
            let is_active = match i {
                0 => st.mode == RulerMode::Bounds,
                1 => st.mode == RulerMode::Spacing,
                2 => st.mode == RulerMode::Horizontal,
                3 => st.mode == RulerMode::Vertical,
                _ => false,
            };
            let is_hov = st.hovered_btn == Some(i);
            let is_close = i == 4;

            if is_active || is_hov {
                let ac = t.accent;
                let (r, g, b) = if is_close && is_hov {
                    (196, 43, 43)
                } else if is_active {
                    (ac[0], ac[1], ac[2])
                } else {
                    (t.surface_hover[0], t.surface_hover[1], t.surface_hover[2])
                };
                surf.fill_rounded_rect(
                    rc.left,
                    rc.top,
                    rc.right - rc.left,
                    rc.bottom - rc.top,
                    7,
                    255,
                    r,
                    g,
                    b,
                );
            }

            let (tr, tg, tb) = if is_close && !is_hov {
                (235, 72, 72)
            } else if is_active && !(is_close && is_hov) {
                (t.accent_text_on[0], t.accent_text_on[1], t.accent_text_on[2])
            } else {
                (t.text[0], t.text[1], t.text[2])
            };
            surf.draw_text(
                icons[i],
                rc.left,
                rc.top,
                rc.right - rc.left,
                rc.bottom - rc.top,
                if i == 2 { font_sm } else { font },
                tr,
                tg,
                tb,
                (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
            );
        }

        surf.fill_rect(199, 10, 1, TB_H - 20, 120, t.divider[0], t.divider[1], t.divider[2]);

        unsafe {
            let _ = DeleteObject(font);
            let _ = DeleteObject(font_sm);
        }

        surf.present(st.toolbar_hwnd, st.tb_screen_rect.left, st.tb_screen_rect.top);
    });
}

unsafe extern "system" fn ruler_mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let info = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        let msg = wparam.0 as u32;
        if msg == WM_MOUSEMOVE {
            let now = Instant::now();
            let post_target = RULER_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let st = borrow.as_mut()?;
                if st.cursor.x == info.pt.x && st.cursor.y == info.pt.y {
                    return None;
                }
                st.cursor = info.pt;
                if st.pending_move || now.duration_since(st.last_update).as_millis() < 16 {
                    return None;
                }
                st.pending_move = true;
                st.last_update = now;
                Some(st.toolbar_hwnd)
            });
            if let Some(hwnd) = post_target {
                let _ = PostMessageW(hwnd, WM_RULER_MOVE, WPARAM(0), LPARAM(0));
            }
        } else if msg == WM_LBUTTONDOWN {
            let over_tb = RULER_STATE.with(|cell| {
                let borrow = cell.borrow();
                let Some(st) = borrow.as_ref() else { return false };
                info.pt.x >= st.tb_screen_rect.left
                    && info.pt.x <= st.tb_screen_rect.right
                    && info.pt.y >= st.tb_screen_rect.top
                    && info.pt.y <= st.tb_screen_rect.bottom
            });
            if !over_tb {
                let tb = RULER_STATE.with(|c| c.borrow().as_ref().map(|s| s.toolbar_hwnd));
                if let Some(hwnd) = tb {
                    let _ = PostMessageW(hwnd, WM_RULER_DOWN, WPARAM(0), LPARAM(0));
                }
                return LRESULT(1);
            }
        } else if msg == WM_LBUTTONUP {
            let tb = RULER_STATE.with(|c| {
                c.borrow()
                    .as_ref()
                    .filter(|s| s.drag_start.is_some())
                    .map(|s| s.toolbar_hwnd)
            });
            if let Some(hwnd) = tb {
                let _ = PostMessageW(hwnd, WM_RULER_UP, WPARAM(0), LPARAM(0));
                return LRESULT(1);
            }
        } else if msg == WM_RBUTTONDOWN {
            let tb = RULER_STATE.with(|c| c.borrow().as_ref().map(|s| s.toolbar_hwnd));
            if let Some(hwnd) = tb {
                let _ = PostMessageW(hwnd, WM_RULER_CLOSE, WPARAM(0), LPARAM(0));
            }
            return LRESULT(1);
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

unsafe extern "system" fn ruler_kbd_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let info = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        if info.vkCode == VK_ESCAPE.0 as u32 {
            let tb = RULER_STATE.with(|c| c.borrow().as_ref().map(|s| s.toolbar_hwnd));
            if let Some(hwnd) = tb {
                let _ = PostMessageW(hwnd, WM_RULER_CLOSE, WPARAM(0), LPARAM(0));
            }
            return LRESULT(1);
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

unsafe extern "system" fn line_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_PAINT {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        let red = CreateSolidBrush(rgb_colorref(255, 68, 38));
        FillRect(hdc, &ps.rcPaint, red);
        let _ = DeleteObject(red);
        let _ = EndPaint(hwnd, &ps);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn badge_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn toolbar_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_RULER_MOVE => {
            RULER_STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.pending_move = false;
                    if st.drag_start.is_some() {
                        st.drag_end = Some(st.cursor);
                    }
                }
            });
            update_ruler_geometry();
            LRESULT(0)
        }
        WM_RULER_DOWN => {
            RULER_STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    if st.mode == RulerMode::Bounds {
                        st.drag_start = Some(st.cursor);
                        st.drag_end = Some(st.cursor);
                    } else {
                        ensure_active_monitor(st);
                        let active_rect = st.captures[st.active_cap].rect;
                        let lx = st.cursor.x - active_rect.left;
                        let ly = st.cursor.y - active_rect.top;
                        let (l, t, r, b) = find_edges(st, lx, ly);
                        let txt = match st.mode {
                            RulerMode::Horizontal => format!("{}", r - l + 1),
                            RulerMode::Vertical => format!("{}", b - t + 1),
                            RulerMode::Spacing | RulerMode::Bounds => {
                                format!("{}x{}", r - l + 1, b - t + 1)
                            }
                        };
                        copy_text_to_clipboard(&txt);
                    }
                }
            });
            update_ruler_geometry();
            LRESULT(0)
        }
        WM_RULER_UP => {
            RULER_STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    if let (Some(p0), Some(p1)) = (st.drag_start, st.drag_end) {
                        let w = (p1.x - p0.x).abs();
                        let h = (p1.y - p0.y).abs();
                        if w > 2 || h > 2 {
                            copy_text_to_clipboard(&format!("{}x{}", w, h));
                        }
                    }
                    st.drag_start = None;
                    st.drag_end = None;
                }
            });
            update_ruler_geometry();
            LRESULT(0)
        }
        WM_RULER_CLOSE => {
            stop_screen_ruler();
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let changed = RULER_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return false };
                let mut new_hov = None;
                for (i, rc) in st.btn_rects.iter().enumerate() {
                    if x >= rc.left && x <= rc.right && y >= rc.top && y <= rc.bottom {
                        new_hov = Some(i);
                        break;
                    }
                }
                if st.hovered_btn != new_hov {
                    st.hovered_btn = new_hov;
                    true
                } else {
                    false
                }
            });
            if changed {
                render_toolbar();
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut close_now = false;
            let mut changed = false;

            RULER_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return };
                for (i, rc) in st.btn_rects.iter().enumerate() {
                    if x >= rc.left && x <= rc.right && y >= rc.top && y <= rc.bottom {
                        match i {
                            0 => st.mode = RulerMode::Bounds,
                            1 => st.mode = RulerMode::Spacing,
                            2 => st.mode = RulerMode::Horizontal,
                            3 => st.mode = RulerMode::Vertical,
                            _ => close_now = true,
                        }
                        st.drag_start = None;
                        st.drag_end = None;
                        changed = true;
                        break;
                    }
                }
            });

            if close_now {
                stop_screen_ruler();
            } else if changed {
                render_toolbar();
                update_ruler_geometry();
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wparam.0 as u16 == VK_ESCAPE.0 {
                stop_screen_ruler();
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
    fn test_local_gradient_ignores_smooth_ramp_and_catches_step() {
        // 100x10 row: smooth gradient 0..50 on left, sharp jump +30 at x=60
        let w = 100;
        let h = 10;
        let mut buf = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let v: u8 = if x <= 60 { (x / 2) as u8 } else { 80 };
                let idx = ((y * w + x) * 4) as usize;
                buf[idx] = v;
                buf[idx + 1] = v;
                buf[idx + 2] = v;
                buf[idx + 3] = 255;
            }
        }
        let (l, _t, r, _b) = find_edges_in_buf(&buf, w, h, 30, 5, 20);
        assert_eq!(l, 0);
        assert_eq!(r, 60);
    }
}
