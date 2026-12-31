use std::cell::RefCell;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    DeleteObject, DT_CENTER, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_ESCAPE, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetWindowRect, KillTimer,
    PostMessageW, SetForegroundWindow, SetTimer, ShowWindow, HMENU, IDC_ARROW, SW_SHOW,
    WA_INACTIVE, WM_ACTIVATE, WM_COMMAND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_TIMER, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::win_utils::{
    create_ui_font, primary_monitor_work_rect, register_window_class, to_wide, AlphaSurface,
};

const TM_W: i32 = 310;
const TM_H: i32 = 508;
const WM_TM_CLOSE: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 99;
const TIMER_TM_OUTSIDE: usize = 1;

fn any_mouse_btn_down() -> bool {
    unsafe {
        (GetAsyncKeyState(VK_LBUTTON.0 as i32)
            | GetAsyncKeyState(VK_RBUTTON.0 as i32)
            | GetAsyncKeyState(VK_MBUTTON.0 as i32))
            < 0
    }
}

struct TrayMenuState {
    hwnd: HWND,
    main_hwnd: HWND,
    win_x: i32,
    win_y: i32,
    autostart: bool,
    use_accent: bool,
    cmd_autostart: usize,
    cmd_win_accent: usize,
    hovered_idx: Option<usize>,
    row_rects: Vec<(RECT, usize)>, // (rect, cmd_id)
    outside_btn_was_down: bool,
}

thread_local! {
    static TRAY_MENU: RefCell<Option<TrayMenuState>> = const { RefCell::new(None) };
}

pub fn show_fluent_tray_menu(
    main_hwnd: HWND,
    autostart: bool,
    use_accent: bool,
    cmd_quick_access: usize,
    cmd_color_picker: usize,
    cmd_fancyzones: usize,
    cmd_screen_ruler: usize,
    cmd_aot: usize,
    cmd_km: usize,
    cmd_caps: usize,
    cmd_update: usize,
    cmd_win_accent: usize,
    cmd_autostart: usize,
    cmd_exit: usize,
) {
    close_tray_menu();

    let class_name = "RustPowerToys_FluentTrayMenu";
    let _ = register_window_class(class_name, Some(tm_wnd_proc), IDC_ARROW);

    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    let mon = primary_monitor_work_rect();
    let win_x = (pt.x - TM_W / 2).clamp(mon.left + 8, mon.right - TM_W - 8);
    let win_y = (pt.y - TM_H - 10).clamp(mon.top + 8, mon.bottom - TM_H - 8);

    let wide_class = to_wide(class_name);
    let wide_title = to_wide("TrayMenu");
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            PCWSTR(wide_class.as_ptr()),
            PCWSTR(wide_title.as_ptr()),
            WS_POPUP,
            win_x,
            win_y,
            TM_W,
            TM_H,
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

    let row_rects = vec![
        (RECT { left: 8, top: 52, right: TM_W - 8, bottom: 86 }, cmd_quick_access),
        (RECT { left: 8, top: 96, right: TM_W - 8, bottom: 130 }, cmd_color_picker),
        (RECT { left: 8, top: 132, right: TM_W - 8, bottom: 166 }, cmd_fancyzones),
        (RECT { left: 8, top: 168, right: TM_W - 8, bottom: 202 }, cmd_screen_ruler),
        (RECT { left: 8, top: 204, right: TM_W - 8, bottom: 238 }, cmd_aot),
        (RECT { left: 8, top: 240, right: TM_W - 8, bottom: 274 }, cmd_km),
        (RECT { left: 8, top: 276, right: TM_W - 8, bottom: 310 }, cmd_caps),
        (RECT { left: 8, top: 322, right: TM_W - 8, bottom: 358 }, cmd_update),
        (RECT { left: 8, top: 360, right: TM_W - 8, bottom: 396 }, cmd_win_accent),
        (RECT { left: 8, top: 398, right: TM_W - 8, bottom: 434 }, cmd_autostart),
        (RECT { left: 8, top: 436, right: TM_W - 8, bottom: 472 }, cmd_exit),
    ];

    TRAY_MENU.with(|c| {
        *c.borrow_mut() = Some(TrayMenuState {
            hwnd,
            main_hwnd,
            win_x,
            win_y,
            autostart,
            use_accent,
            cmd_autostart,
            cmd_win_accent,
            hovered_idx: None,
            row_rects,
            outside_btn_was_down: any_mouse_btn_down(),
        });
    });

    render_tray_menu();
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetTimer(hwnd, TIMER_TM_OUTSIDE, 30, None);
    }
}

fn close_tray_menu() {
    let old = TRAY_MENU.with(|c| c.try_borrow_mut().ok().and_then(|mut b| b.take()));
    if let Some(st) = old {
        unsafe {
            let _ = KillTimer(st.hwnd, TIMER_TM_OUTSIDE);
            let _ = DestroyWindow(st.hwnd);
        }
    }
}

fn render_tray_menu() {
    TRAY_MENU.with(|c| {
        let b = c.borrow();
        let Some(st) = b.as_ref() else { return };
        let Some(mut surf) = AlphaSurface::new(TM_W, TM_H) else { return };

        let t = crate::theme::current();
        let ac = t.accent;
        surf.clear(0);
        surf.fill_rounded_rect(0, 0, TM_W, TM_H, 12, 248, t.bg[0], t.bg[1], t.bg[2]);
        surf.fill_rounded_rect(1, 1, TM_W - 2, 44, 11, 255, t.header_bg[0], t.header_bg[1], t.header_bg[2]);
        surf.fill_rect(1, 34, TM_W - 2, 12, 255, t.header_bg[0], t.header_bg[1], t.header_bg[2]);
        surf.draw_rounded_rect_outline(0, 0, TM_W, TM_H, 12, 175, t.border[0], t.border[1], t.border[2]);

        let font_title = create_ui_font(15, true, false);
        let font_item = create_ui_font(14, false, true);
        let font_sub = create_ui_font(13, false, false);

        // Header + Version pill
        surf.fill_rounded_rect(16, 15, 12, 12, 3, 255, ac[0], ac[1], ac[2]);
        surf.draw_text("RustPowerToys", 36, 8, 170, 28, font_title, t.text[0], t.text[1], t.text[2], (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);
        let ver = format!("v{}", env!("CARGO_PKG_VERSION"));
        surf.fill_rounded_rect(TM_W - 74, 11, 60, 22, 6, 255, t.surface[0], t.surface[1], t.surface[2]);
        surf.draw_text(&ver, TM_W - 74, 11, 60, 22, font_sub, t.accent_border[0], t.accent_border[1], t.accent_border[2], (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);

        // Separators
        surf.fill_rect(14, 90, TM_W - 28, 1, 255, t.divider[0], t.divider[1], t.divider[2]);
        surf.fill_rect(14, 316, TM_W - 28, 1, 255, t.divider[0], t.divider[1], t.divider[2]);

        let avail_ver = crate::updater::available_version();
        let update_label = avail_ver
            .as_ref()
            .map(|v| format!("¡Actualizar a {}!", v))
            .unwrap_or_else(|| "Buscar actualizaciones".to_string());
        // Colores propios de cada app (estables, no dependen del acento de Windows)
        let items: Vec<(&str, &str, Option<[u8; 3]>)> = vec![
            ("Acceso rápido", "Ctrl+Shift+Q", Some([0, 120, 212])),
            ("Selector de colores", "Ctrl+Shift+C", Some([34, 150, 243])),
            ("FancyZones Editor", "Ctrl+Shift+Z", Some([56, 178, 248])),
            ("Regla de pantalla", "Ctrl+Shift+M", Some([160, 170, 182])),
            ("Always on Top", "Ctrl+Shift+T", Some([0, 168, 232])),
            ("Admin. de teclado", "Ctrl+Shift+K", Some([124, 96, 230])),
            ("CapsLock Indicator", "Ctrl+Shift+L", Some([40, 180, 99])),
            (&update_label, "", Some(if avail_ver.is_some() { [40, 196, 110] } else { [110, 155, 210] })),
            ("Acento de Windows", "", None),
            ("Iniciar con Windows", "", None),
            ("Salir", "", None),
        ];

        for (i, (rc, _)) in st.row_rects.iter().enumerate() {
            let (label, hk, dot_col) = items[i];
            let hov = st.hovered_idx == Some(i);
            let is_exit = i == 10;
            let is_auto = i == 9;
            let is_acc = i == 8;
            let is_upd_avail = i == 7 && avail_ver.is_some();

            if hov {
                let (r, g, b) = if is_exit {
                    (185, 42, 42)
                } else if is_upd_avail {
                    (36, 130, 74)
                } else {
                    (t.row_hover[0], t.row_hover[1], t.row_hover[2])
                };
                surf.fill_rounded_rect(rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, 7, 255, r, g, b);
            }

            if let Some(col) = dot_col {
                surf.fill_rounded_rect(rc.left + 10, rc.top + 11, 10, 10, 3, 255, col[0], col[1], col[2]);
            } else if is_acc || is_auto {
                let checked = if is_acc { st.use_accent } else { st.autostart };
                let bx = rc.left + 8;
                let by = rc.top + 9;
                surf.fill_rounded_rect(
                    bx,
                    by,
                    16,
                    16,
                    4,
                    255,
                    if checked { ac[0] } else { t.border[0] },
                    if checked { ac[1] } else { t.border[1] },
                    if checked { ac[2] } else { t.border[2] },
                );
                if checked {
                    surf.draw_text("✓", bx, by, 16, 16, font_sub, t.accent_text_on[0], t.accent_text_on[1], t.accent_text_on[2], (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);
                }
            } else if is_exit {
                surf.fill_rounded_rect(rc.left + 10, rc.top + 12, 10, 10, 3, 255, 220, 68, 68);
            }

            surf.draw_text(
                label,
                rc.left + 30,
                rc.top,
                200,
                rc.bottom - rc.top,
                font_item,
                if is_exit && !hov {
                    200
                } else if is_upd_avail && !hov {
                    120
                } else {
                    t.text[0]
                },
                if is_exit && !hov {
                    70
                } else if is_upd_avail && !hov {
                    235
                } else {
                    t.text[1]
                },
                if is_exit && !hov {
                    70
                } else if is_upd_avail && !hov {
                    160
                } else {
                    t.text[2]
                },
                (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
            );

            if !hk.is_empty() {
                surf.draw_text(
                    hk,
                    rc.right - 106,
                    rc.top,
                    96,
                    rc.bottom - rc.top,
                    font_sub,
                    t.text_muted[0],
                    t.text_muted[1],
                    t.text_muted[2],
                    (DT_RIGHT | DT_VCENTER | DT_SINGLELINE).0,
                );
            }
        }

        // Footer version note
        surf.draw_text(
            &format!("RustPowerToys {}  ·  Windows", ver),
            12,
            TM_H - 30,
            TM_W - 24,
            22,
            font_sub,
            t.text_muted[0],
            t.text_muted[1],
            t.text_muted[2],
            (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
        );

        unsafe {
            let _ = DeleteObject(font_title);
            let _ = DeleteObject(font_item);
            let _ = DeleteObject(font_sub);
        }

        surf.present(st.hwnd, st.win_x, st.win_y);
    });
}

unsafe extern "system" fn tm_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                let _ = PostMessageW(hwnd, WM_TM_CLOSE, WPARAM(0), LPARAM(0));
            }
            LRESULT(0)
        }
        WM_TM_CLOSE => {
            close_tray_menu();
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let changed = TRAY_MENU.with(|c| {
                let mut b = c.borrow_mut();
                let Some(st) = b.as_mut() else { return false };
                let mut hit = None;
                for (i, (rc, _)) in st.row_rects.iter().enumerate() {
                    if x >= rc.left && x <= rc.right && y >= rc.top && y <= rc.bottom {
                        hit = Some(i);
                        break;
                    }
                }
                if st.hovered_idx != hit {
                    st.hovered_idx = hit;
                    true
                } else {
                    false
                }
            });
            if changed {
                render_tray_menu();
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => LRESULT(0),
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let action = TRAY_MENU.with(|c| {
                let mut b = c.borrow_mut();
                let st = b.as_mut()?;
                for (rc, cmd_id) in &st.row_rects {
                    if x >= rc.left && x <= rc.right && y >= rc.top && y <= rc.bottom {
                        let is_autostart = *cmd_id == st.cmd_autostart;
                        let is_win_accent = *cmd_id == st.cmd_win_accent;
                        if is_autostart {
                            st.autostart = !st.autostart;
                        }
                        if is_win_accent {
                            st.use_accent = !st.use_accent;
                            crate::theme::set_use_windows_accent(st.use_accent);
                        }
                        return Some((st.main_hwnd, *cmd_id, is_autostart || is_win_accent));
                    }
                }
                None
            });
            if let Some((main_hwnd, cmd_id, keep_open)) = action {
                if keep_open {
                    render_tray_menu();
                } else {
                    close_tray_menu();
                }
                let _ = PostMessageW(main_hwnd, WM_COMMAND, WPARAM(cmd_id), LPARAM(0));
            } else {
                close_tray_menu();
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_TM_OUTSIDE {
                let down = any_mouse_btn_down();
                let should_close = TRAY_MENU.with(|c| {
                    let mut b = c.borrow_mut();
                    let Some(st) = b.as_mut() else { return false };
                    let fresh_press = down && !st.outside_btn_was_down;
                    st.outside_btn_was_down = down;
                    if !fresh_press {
                        return false;
                    }
                    let mut pt = POINT::default();
                    let mut rc = RECT::default();
                    if GetCursorPos(&mut pt).is_ok() && GetWindowRect(hwnd, &mut rc).is_ok() {
                        pt.x < rc.left || pt.x > rc.right || pt.y < rc.top || pt.y > rc.bottom
                    } else {
                        false
                    }
                });
                if should_close {
                    let _ = PostMessageW(hwnd, WM_TM_CLOSE, WPARAM(0), LPARAM(0));
                }
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_KEYDOWN => {
            if wparam.0 as u16 == VK_ESCAPE.0 {
                close_tray_menu();
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
