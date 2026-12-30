use std::cell::RefCell;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{DeleteObject, DT_CENTER, DT_LEFT, DT_SINGLELINE, DT_VCENTER};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowRect, IsWindowVisible, KillTimer,
    LoadCursorW, PostMessageW, SendMessageW, SetCursor, SetForegroundWindow, SetTimer, ShowWindow,
    HMENU, HTCAPTION, IDC_ARROW, IDC_HAND, IDC_SIZEALL, SW_HIDE, SW_SHOW, WA_INACTIVE,
    WM_ACTIVATE, WM_APP, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_NCLBUTTONDOWN, WM_SETCURSOR, WM_TIMER, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};

use crate::config::{default_quick_access_order, AppConfig};
use crate::win_utils::{
    create_ui_font, primary_monitor_work_rect, register_window_class, to_wide, AlphaSurface,
};

pub const WM_LAUNCH_COLOR_PICKER: u32 = WM_APP + 1;
pub const WM_LAUNCH_FANCYZONES: u32 = WM_APP + 2;
pub const WM_LAUNCH_SCREEN_RULER: u32 = WM_APP + 3;
pub const WM_APP_EXIT: u32 = WM_APP + 4;
pub const WM_LAUNCH_ALWAYS_ON_TOP: u32 = WM_APP + 5;
pub const WM_LAUNCH_KEYBOARD_MANAGER: u32 = WM_APP + 6;
pub const WM_LAUNCH_CAPS_INDICATOR: u32 = WM_APP + 7;

const QA_W: i32 = 492;
const QA_H: i32 = 426;
const TIMER_QA_ANIM: usize = 401;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QaHit {
    None,
    Tile(usize),
    HideBtn,
    ExitBtn,
}

struct QuickAccessState {
    hwnd: HWND,
    main_hwnd: HWND,
    win_x: i32,
    win_y: i32,
    order: Vec<String>,
    hovered: QaHit,
    pressed: QaHit,
    drag_idx: Option<usize>,
    drag_start: POINT,
    drag_cur: POINT,
    is_dragging: bool,
    tile_rects: [RECT; 6],
    tile_pos: [(f32, f32); 6],
    exit_rect: RECT,
    hide_rect: RECT,
    fade_alpha: u8,
    fade_dir: i8, // 1 = fade in, -1 = fade out, 0 = steady
}

thread_local! {
    static QA_STATE: RefCell<Option<QuickAccessState>> = const { RefCell::new(None) };
}

fn normalized_order(cfg: &AppConfig) -> Vec<String> {
    let defaults = default_quick_access_order();
    let mut out: Vec<String> = cfg
        .quick_access_order
        .iter()
        .filter(|id| defaults.contains(id))
        .cloned()
        .collect();
    for id in defaults {
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

fn tool_meta(id: &str) -> (&'static str, &'static str, [u8; 3], u32) {
    match id {
        "color_picker" => ("Selector de colores", "Ctrl+Shift+C", [34, 150, 243], WM_LAUNCH_COLOR_PICKER),
        "fancyzones" => ("FancyZones", "Ctrl+Shift+Z", [56, 178, 248], WM_LAUNCH_FANCYZONES),
        "screen_ruler" => ("Regla de pantalla", "Ctrl+Shift+M", [160, 170, 182], WM_LAUNCH_SCREEN_RULER),
        "always_on_top" => ("Always on Top", "Ctrl+Shift+T", [0, 168, 232], WM_LAUNCH_ALWAYS_ON_TOP),
        "caps_indicator" => ("CapsLock Ind.", "Ctrl+Shift+L", [40, 180, 99], WM_LAUNCH_CAPS_INDICATOR),
        _ => ("Admin. de teclado", "Ctrl+Shift+K", [124, 96, 230], WM_LAUNCH_KEYBOARD_MANAGER),
    }
}

fn start_qa_fade_out(hwnd: HWND) {
    let should_start = QA_STATE.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(st) = borrow.as_mut() else { return false };
        if st.fade_dir == -1 {
            return false;
        }
        st.fade_dir = -1;
        st.is_dragging = false;
        st.drag_idx = None;
        true
    });
    if should_start {
        unsafe {
            let _ = ReleaseCapture();
            let _ = SetTimer(hwnd, TIMER_QA_ANIM, 16, None);
        }
    }
}

pub fn toggle_quick_access(main_hwnd: HWND) {
    let existing = QA_STATE.with(|cell| cell.borrow().as_ref().map(|s| (s.hwnd, s.fade_dir)));
    if let Some((hwnd, fade_dir)) = existing {
        unsafe {
            if IsWindowVisible(hwnd).as_bool() && fade_dir != -1 {
                start_qa_fade_out(hwnd);
            } else {
                QA_STATE.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        st.hovered = QaHit::None;
                        st.pressed = QaHit::None;
                        st.fade_alpha = 0;
                        st.fade_dir = 1;
                    }
                });
                render_quick_access();
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = SetForegroundWindow(hwnd);
                let _ = SetTimer(hwnd, TIMER_QA_ANIM, 16, None);
            }
        }
        return;
    }

    let class_name = "RustPowerToys_QuickAccess";
    let _ = register_window_class(class_name, Some(qa_wnd_proc), IDC_ARROW);

    let mon = primary_monitor_work_rect();
    let win_x = mon.right - QA_W - 16;
    let win_y = mon.bottom - QA_H - 16;

    let wide_class = to_wide(class_name);
    let wide_title = to_wide("Acceso rápido — RustPowerToys");
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            PCWSTR(wide_class.as_ptr()),
            PCWSTR(wide_title.as_ptr()),
            WS_POPUP,
            win_x,
            win_y,
            QA_W,
            QA_H,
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

    let tile_rects = [
        RECT { left: 20, top: 66, right: 166, bottom: 200 },
        RECT { left: 176, top: 66, right: 322, bottom: 200 },
        RECT { left: 332, top: 66, right: 478, bottom: 200 },
        RECT { left: 20, top: 212, right: 166, bottom: 346 },
        RECT { left: 176, top: 212, right: 322, bottom: 346 },
        RECT { left: 332, top: 212, right: 478, bottom: 346 },
    ];
    let tile_pos = tile_rects.map(|r| (r.left as f32, r.top as f32));

    let cfg = AppConfig::load();
    let order = normalized_order(&cfg);

    QA_STATE.with(|cell| {
        *cell.borrow_mut() = Some(QuickAccessState {
            hwnd,
            main_hwnd,
            win_x,
            win_y,
            order,
            hovered: QaHit::None,
            pressed: QaHit::None,
            drag_idx: None,
            drag_start: POINT::default(),
            drag_cur: POINT::default(),
            is_dragging: false,
            tile_rects,
            tile_pos,
            hide_rect: RECT { left: QA_W - 156, top: QA_H - 50, right: QA_W - 88, bottom: QA_H - 16 },
            exit_rect: RECT { left: QA_W - 80, top: QA_H - 50, right: QA_W - 18, bottom: QA_H - 16 },
            fade_alpha: 0,
            fade_dir: 1,
        });
    });

    render_quick_access();
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetTimer(hwnd, TIMER_QA_ANIM, 16, None);
    }
}

pub fn destroy_quick_access() {
    QA_STATE.with(|cell| {
        if let Some(st) = cell.borrow_mut().take() {
            unsafe {
                let _ = DestroyWindow(st.hwnd);
            }
        }
    });
}

fn render_quick_access() {
    QA_STATE.with(|cell| {
        let borrow = cell.borrow();
        let Some(st) = borrow.as_ref() else { return };
        let Some(mut surf) = AlphaSurface::new(QA_W, QA_H) else { return };

        surf.clear(0);
        surf.fill_rounded_rect(0, 0, QA_W, QA_H, 12, 245, 34, 31, 29);
        surf.fill_rounded_rect(1, QA_H - 58, QA_W - 2, 57, 11, 255, 26, 24, 22);
        surf.fill_rect(1, QA_H - 58, QA_W - 2, 12, 255, 26, 24, 22);
        surf.draw_rounded_rect_outline(0, 0, QA_W, QA_H, 12, 175, 92, 86, 82);

        let font_title = create_ui_font(20, true, false);
        let font_label = create_ui_font(15, false, true);
        let font_sub = create_ui_font(14, false, false);

        surf.draw_text(
            "Acceso rápido",
            22,
            16,
            220,
            34,
            font_title,
            248,
            248,
            250,
            (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
        );
        surf.draw_text(
            if st.is_dragging { "Suelta para fijar posición" } else { "Arrastra para reordenar" },
            240,
            18,
            QA_W - 262,
            30,
            font_sub,
            if st.is_dragging { 120 } else { 195 },
            if st.is_dragging { 205 } else { 200 },
            if st.is_dragging { 255 } else { 210 },
            (windows::Win32::Graphics::Gdi::DT_RIGHT | DT_VCENTER | DT_SINGLELINE).0,
        );

        // Draw target slot ghost when dragging
        if st.is_dragging {
            if let Some(d_idx) = st.drag_idx {
                let slot_rc = st.tile_rects[d_idx];
                surf.draw_rounded_rect_outline(
                    slot_rc.left,
                    slot_rc.top,
                    slot_rc.right - slot_rc.left,
                    slot_rc.bottom - slot_rc.top,
                    10,
                    130,
                    110,
                    180,
                    255,
                );
            }
        }

        let draw_tile = |surf: &mut AlphaSurface, i: usize, floating: bool| {
            let id = &st.order[i];
            let (name, hk, accent, _) = tool_meta(id);
            let base = st.tile_rects[i];
            let tw = base.right - base.left;
            let th = base.bottom - base.top;
            let (px, py) = st.tile_pos[i];
            let mut rc = RECT {
                left: px.round() as i32,
                top: py.round() as i32,
                right: px.round() as i32 + tw,
                bottom: py.round() as i32 + th,
            };

            let is_hov = !st.is_dragging && st.hovered == QaHit::Tile(i);
            let is_press = !st.is_dragging && st.pressed == QaHit::Tile(i);
            if is_press {
                rc.left += 2;
                rc.top += 2;
                rc.right -= 2;
                rc.bottom -= 2;
            }
            if floating {
                // Subtle drop shadow behind floating dragged tile
                surf.fill_rounded_rect(rc.left + 4, rc.top + 6, tw, th, 10, 120, 0, 0, 0);
            }
            let (tr, tg, tb) = if floating {
                (68, 63, 60)
            } else if is_press {
                (38, 35, 33)
            } else if is_hov {
                (62, 57, 53)
            } else {
                (45, 42, 39)
            };
            surf.fill_rounded_rect(
                rc.left,
                rc.top,
                rc.right - rc.left,
                rc.bottom - rc.top,
                10,
                if floating { 242 } else { 255 },
                tr,
                tg,
                tb,
            );
            surf.draw_rounded_rect_outline(
                rc.left,
                rc.top,
                rc.right - rc.left,
                rc.bottom - rc.top,
                10,
                if floating || is_hov { 230 } else { 90 },
                if floating || is_hov { accent[0] } else { 110 },
                if floating || is_hov { accent[1] } else { 105 },
                if floating || is_hov { accent[2] } else { 100 },
            );

            let cx = (rc.left + rc.right) / 2;
            let cy = rc.top + 38;
            surf.fill_rounded_rect(cx - 19, cy - 19, 38, 38, 8, 255, accent[0], accent[1], accent[2]);
            match id.as_str() {
                "color_picker" => {
                    surf.fill_circle(cx, cy, 7, 255, 255, 255, 255);
                }
                "fancyzones" => {
                    surf.fill_rect(cx - 1, cy - 19, 2, 38, 255, 20, 60, 110);
                    surf.fill_rect(cx + 1, cy - 1, 18, 2, 255, 20, 60, 110);
                }
                "screen_ruler" => {
                    for t in 0..4 {
                        let tx = (cx - 12) + t * 7;
                        surf.fill_rect(tx, cy - 19, 2, 10, 255, 40, 44, 50);
                    }
                }
                "always_on_top" => {
                    surf.fill_rounded_rect(cx - 10, cy - 10, 20, 14, 3, 255, 245, 250, 255);
                    surf.fill_rect(cx - 1, cy + 4, 2, 8, 255, 245, 250, 255);
                }
                "caps_indicator" => {
                    surf.fill_rounded_rect(cx - 11, cy - 11, 22, 22, 5, 255, 245, 250, 245);
                    surf.draw_text("A", cx - 11, cy - 11, 22, 22, font_label, 28, 128, 68, (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);
                }
                _ => {
                    surf.fill_rounded_rect(cx - 11, cy - 9, 22, 18, 4, 255, 245, 245, 255);
                    surf.fill_rect(cx - 6, cy + 2, 12, 3, 255, 90, 70, 180);
                }
            }

            surf.draw_text(
                name,
                rc.left + 4,
                rc.top + 68,
                rc.right - rc.left - 8,
                24,
                font_label,
                248,
                248,
                252,
                (DT_CENTER | DT_SINGLELINE).0,
            );
            surf.draw_text(
                hk,
                rc.left + 4,
                rc.top + 98,
                rc.right - rc.left - 8,
                22,
                font_sub,
                212,
                216,
                224,
                (DT_CENTER | DT_SINGLELINE).0,
            );
        };

        // Draw non-dragged tiles first, then dragged tile on top
        let dragged = if st.is_dragging { st.drag_idx } else { None };
        for i in 0..st.order.len().min(6) {
            if dragged != Some(i) {
                draw_tile(&mut surf, i, false);
            }
        }
        if let Some(d_idx) = dragged {
            if d_idx < st.order.len() {
                draw_tile(&mut surf, d_idx, true);
            }
        }

        surf.draw_text(
            "Shift+Arrastrar: acoplar  |  Ctrl+Shift+Q: menú",
            18,
            QA_H - 50,
            310,
            34,
            font_sub,
            205,
            208,
            216,
            (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
        );

        let hr = st.hide_rect;
        let hide_hov = st.hovered == QaHit::HideBtn;
        surf.fill_rounded_rect(
            hr.left,
            hr.top,
            hr.right - hr.left,
            hr.bottom - hr.top,
            6,
            255,
            if hide_hov { 68 } else { 48 },
            if hide_hov { 64 } else { 45 },
            if hide_hov { 60 } else { 42 },
        );
        surf.draw_text(
            "Ocultar",
            hr.left,
            hr.top,
            hr.right - hr.left,
            hr.bottom - hr.top,
            font_sub,
            235,
            235,
            240,
            (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
        );

        let er = st.exit_rect;
        let exit_hov = st.hovered == QaHit::ExitBtn;
        surf.fill_rounded_rect(
            er.left,
            er.top,
            er.right - er.left,
            er.bottom - er.top,
            6,
            255,
            if exit_hov { 196 } else { 150 },
            if exit_hov { 46 } else { 42 },
            if exit_hov { 46 } else { 42 },
        );
        surf.draw_text(
            "Salir",
            er.left,
            er.top,
            er.right - er.left,
            er.bottom - er.top,
            font_sub,
            255,
            255,
            255,
            (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
        );

        unsafe {
            let _ = DeleteObject(font_title);
            let _ = DeleteObject(font_label);
            let _ = DeleteObject(font_sub);
        }

        surf.present_alpha(st.hwnd, st.win_x, st.win_y, st.fade_alpha);
    });
}

fn hit_test_qa(st: &QuickAccessState, x: i32, y: i32) -> QaHit {
    let in_rc = |rc: &RECT| x >= rc.left && x <= rc.right && y >= rc.top && y <= rc.bottom;
    for (i, rc) in st.tile_rects.iter().enumerate() {
        if in_rc(rc) {
            return QaHit::Tile(i);
        }
    }
    if in_rc(&st.hide_rect) {
        return QaHit::HideBtn;
    }
    if in_rc(&st.exit_rect) {
        return QaHit::ExitBtn;
    }
    QaHit::None
}

unsafe extern "system" fn qa_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                start_qa_fade_out(hwnd);
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let (is_drag, is_tile) = QA_STATE.with(|cell| {
                let b = cell.borrow();
                let Some(st) = b.as_ref() else { return (false, false) };
                (st.is_dragging, matches!(st.hovered, QaHit::Tile(_)))
            });
            let cur_id = if is_drag {
                IDC_SIZEALL
            } else if is_tile {
                IDC_HAND
            } else {
                IDC_ARROW
            };
            if let Ok(cur) = LoadCursorW(None, cur_id) {
                SetCursor(cur);
                return LRESULT(1);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let need_render = QA_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return false };

                if let Some(d_idx) = st.drag_idx {
                    let dist = (x - st.drag_start.x).abs() + (y - st.drag_start.y).abs();
                    if !st.is_dragging && dist > 6 {
                        st.is_dragging = true;
                        let _ = SetTimer(hwnd, TIMER_QA_ANIM, 16, None);
                        if let Ok(cur) = LoadCursorW(None, IDC_SIZEALL) {
                            SetCursor(cur);
                        }
                    }
                    if st.is_dragging {
                        st.drag_cur = POINT { x, y };
                        let dx = (x - st.drag_start.x) as f32;
                        let dy = (y - st.drag_start.y) as f32;
                        let base = st.tile_rects[d_idx];
                        st.tile_pos[d_idx] = (
                            (base.left as f32 + dx).clamp(6.0, (QA_W - 146) as f32),
                            (base.top as f32 + dy).clamp(52.0, (QA_H - 188) as f32),
                        );

                        // Check center of dragged tile against all slots
                        let cx = (st.tile_pos[d_idx].0 as i32) + 70;
                        let cy = (st.tile_pos[d_idx].1 as i32) + 64;
                        if let QaHit::Tile(target_idx) = hit_test_qa(st, cx, cy) {
                            if target_idx != d_idx && target_idx < st.order.len() {
                                let item = st.order.remove(d_idx);
                                st.order.insert(target_idx, item);
                                // Shift tile_pos entries to match order so neighbors animate smoothly
                                let pos = st.tile_pos[d_idx];
                                if d_idx < target_idx {
                                    for k in d_idx..target_idx {
                                        st.tile_pos[k] = st.tile_pos[k + 1];
                                    }
                                } else {
                                    for k in (target_idx + 1..=d_idx).rev() {
                                        st.tile_pos[k] = st.tile_pos[k - 1];
                                    }
                                }
                                st.tile_pos[target_idx] = pos;
                                // Adjust drag_start so floating tile stays locked to cursor
                                let old_base = st.tile_rects[d_idx];
                                let new_base = st.tile_rects[target_idx];
                                st.drag_start.x += new_base.left - old_base.left;
                                st.drag_start.y += new_base.top - old_base.top;
                                st.drag_idx = Some(target_idx);
                            }
                        }
                        return true;
                    }
                }

                let hit = hit_test_qa(st, x, y);
                if st.hovered != hit {
                    st.hovered = hit;
                    true
                } else {
                    false
                }
            });
            if need_render {
                render_quick_access();
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let hit = QA_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return QaHit::None };
                let h = hit_test_qa(st, x, y);
                st.pressed = h;
                if let QaHit::Tile(i) = h {
                    st.drag_idx = Some(i);
                    st.drag_start = POINT { x, y };
                    st.drag_cur = POINT { x, y };
                    st.is_dragging = false;
                    SetCapture(hwnd);
                }
                h
            });
            if hit == QaHit::None && y <= 50 {
                let _ = ReleaseCapture();
                SendMessageW(hwnd, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(0));
                let mut rc = RECT::default();
                if GetWindowRect(hwnd, &mut rc).is_ok() {
                    QA_STATE.with(|cell| {
                        if let Some(st) = cell.borrow_mut().as_mut() {
                            st.win_x = rc.left;
                            st.win_y = rc.top;
                        }
                    });
                }
                return LRESULT(0);
            }
            render_quick_access();
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let _ = ReleaseCapture();
            let mut action: Option<(HWND, u32)> = None;
            let mut hide_only = false;

            QA_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return };
                let was_dragging = st.is_dragging;
                st.drag_idx = None;
                st.is_dragging = false;

                if was_dragging {
                    st.pressed = QaHit::None;
                    let mut cfg = AppConfig::load();
                    cfg.quick_access_order = st.order.clone();
                    cfg.save();
                    let _ = SetTimer(hwnd, TIMER_QA_ANIM, 16, None);
                    return;
                }

                let hit = hit_test_qa(st, x, y);
                let was_pressed = st.pressed;
                st.pressed = QaHit::None;
                if hit != was_pressed {
                    return;
                }
                match hit {
                    QaHit::Tile(i) => {
                        if let Some(id) = st.order.get(i) {
                            let (_, _, _, msg_id) = tool_meta(id);
                            action = Some((st.main_hwnd, msg_id));
                        }
                    }
                    QaHit::ExitBtn => action = Some((st.main_hwnd, WM_APP_EXIT)),
                    QaHit::HideBtn => hide_only = true,
                    QaHit::None => {}
                }
            });

            if hide_only {
                start_qa_fade_out(hwnd);
            } else if let Some((main_hwnd, msg_id)) = action {
                QA_STATE.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        st.fade_dir = 0;
                        st.fade_alpha = 255;
                    }
                });
                let _ = KillTimer(hwnd, TIMER_QA_ANIM);
                let _ = ShowWindow(hwnd, SW_HIDE);
                let _ = PostMessageW(main_hwnd, msg_id, WPARAM(0), LPARAM(0));
            } else {
                render_quick_access();
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_QA_ANIM {
                let (still_active, hide_now) = QA_STATE.with(|cell| {
                    let mut borrow = cell.borrow_mut();
                    let Some(st) = borrow.as_mut() else { return (false, false) };
                    let mut moving = false;
                    for i in 0..st.order.len().min(6) {
                        if st.is_dragging && st.drag_idx == Some(i) {
                            continue;
                        }
                        let tx = st.tile_rects[i].left as f32;
                        let ty = st.tile_rects[i].top as f32;
                        let dx = tx - st.tile_pos[i].0;
                        let dy = ty - st.tile_pos[i].1;
                        if dx.abs() > 0.6 || dy.abs() > 0.6 {
                            st.tile_pos[i].0 += dx * 0.28;
                            st.tile_pos[i].1 += dy * 0.28;
                            moving = true;
                        } else {
                            st.tile_pos[i] = (tx, ty);
                        }
                    }

                    let mut hide = false;
                    if st.fade_dir == 1 {
                        let next = st.fade_alpha.saturating_add(34);
                        st.fade_alpha = next;
                        if next >= 255 {
                            st.fade_dir = 0;
                        } else {
                            moving = true;
                        }
                    } else if st.fade_dir == -1 {
                        let next = st.fade_alpha.saturating_sub(38);
                        st.fade_alpha = next;
                        if next == 0 {
                            st.fade_dir = 0;
                            hide = true;
                        } else {
                            moving = true;
                        }
                    }

                    if (!moving && !st.is_dragging) || hide {
                        let _ = KillTimer(hwnd, TIMER_QA_ANIM);
                    }
                    (moving || st.is_dragging, hide)
                });
                if hide_now {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                } else {
                    render_quick_access();
                    let _ = still_active;
                }
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_KEYDOWN => {
            if wparam.0 as u16 == VK_ESCAPE.0 {
                start_qa_fade_out(hwnd);
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
