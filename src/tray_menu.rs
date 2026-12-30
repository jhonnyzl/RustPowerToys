use std::cell::RefCell;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    DeleteObject, DT_CENTER, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER,
};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, PostMessageW,
    SetForegroundWindow, ShowWindow, HMENU, IDC_ARROW, SW_SHOW, WA_INACTIVE, WM_ACTIVATE,
    WM_COMMAND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WS_EX_LAYERED,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::win_utils::{
    create_ui_font, primary_monitor_work_rect, register_window_class, to_wide, AlphaSurface,
};

const TM_W: i32 = 310;
const TM_H: i32 = 470;
const WM_TM_CLOSE: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 99;

struct TrayMenuState {
    hwnd: HWND,
    main_hwnd: HWND,
    win_x: i32,
    win_y: i32,
    autostart: bool,
    cmd_autostart: usize,
    hovered_idx: Option<usize>,
    row_rects: Vec<(RECT, usize)>, // (rect, cmd_id)
}

thread_local! {
    static TRAY_MENU: RefCell<Option<TrayMenuState>> = const { RefCell::new(None) };
}

pub fn show_fluent_tray_menu(
    main_hwnd: HWND,
    autostart: bool,
    cmd_quick_access: usize,
    cmd_color_picker: usize,
    cmd_fancyzones: usize,
    cmd_screen_ruler: usize,
    cmd_aot: usize,
    cmd_km: usize,
    cmd_caps: usize,
    cmd_update: usize,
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
        (RECT { left: 8, top: 362, right: TM_W - 8, bottom: 398 }, cmd_autostart),
        (RECT { left: 8, top: 400, right: TM_W - 8, bottom: 436 }, cmd_exit),
    ];

    TRAY_MENU.with(|c| {
        *c.borrow_mut() = Some(TrayMenuState {
            hwnd,
            main_hwnd,
            win_x,
            win_y,
            autostart,
            cmd_autostart,
            hovered_idx: None,
            row_rects,
        });
    });

    render_tray_menu();
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

fn close_tray_menu() {
    let old = TRAY_MENU.with(|c| c.try_borrow_mut().ok().and_then(|mut b| b.take()));
    if let Some(st) = old {
        unsafe {
            let _ = DestroyWindow(st.hwnd);
        }
    }
}

fn render_tray_menu() {
    TRAY_MENU.with(|c| {
        let b = c.borrow();
        let Some(st) = b.as_ref() else { return };
        let Some(mut surf) = AlphaSurface::new(TM_W, TM_H) else { return };

        surf.clear(0);
        surf.fill_rounded_rect(0, 0, TM_W, TM_H, 12, 248, 30, 30, 35);
        surf.fill_rounded_rect(1, 1, TM_W - 2, 44, 11, 255, 24, 24, 28);
        surf.fill_rect(1, 34, TM_W - 2, 12, 255, 24, 24, 28);
        surf.draw_rounded_rect_outline(0, 0, TM_W, TM_H, 12, 175, 92, 92, 102);

        let font_title = create_ui_font(15, true, false);
        let font_item = create_ui_font(14, false, true);
        let font_sub = create_ui_font(13, false, false);

        // Header + Version pill
        surf.fill_rounded_rect(16, 15, 12, 12, 3, 255, 0, 145, 255);
        surf.draw_text("RustPowerToys", 36, 8, 170, 28, font_title, 245, 245, 250, (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);
        let ver = format!("v{}", env!("CARGO_PKG_VERSION"));
        surf.fill_rounded_rect(TM_W - 74, 11, 60, 22, 6, 255, 46, 50, 60);
        surf.draw_text(&ver, TM_W - 74, 11, 60, 22, font_sub, 165, 210, 255, (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);

        // Separators
        surf.fill_rect(14, 90, TM_W - 28, 1, 90, 95, 95, 105);
        surf.fill_rect(14, 316, TM_W - 28, 1, 90, 95, 95, 105);

        let avail_ver = crate::updater::available_version();
        let update_label = avail_ver
            .as_ref()
            .map(|v| format!("¡Actualizar a {}!", v))
            .unwrap_or_else(|| "Buscar actualizaciones".to_string());
        let items: Vec<(&str, &str, Option<[u8; 3]>)> = vec![
            ("Acceso rápido", "Ctrl+Shift+Q", Some([0u8, 145, 255])),
            ("Selector de colores", "Ctrl+Shift+C", Some([34, 150, 243])),
            ("FancyZones Editor", "Ctrl+Shift+Z", Some([56, 178, 248])),
            ("Regla de pantalla", "Ctrl+Shift+M", Some([160, 170, 182])),
            ("Always on Top", "Ctrl+Shift+T", Some([0, 168, 232])),
            ("Admin. de teclado", "Ctrl+Shift+K", Some([124, 96, 230])),
            ("CapsLock Indicator", "Ctrl+Shift+L", Some([40, 180, 99])),
            (&update_label, "", Some(if avail_ver.is_some() { [40, 196, 110] } else { [110, 155, 210] })),
            ("Iniciar con Windows", "", None),
            ("Salir", "", None),
        ];

        for (i, (rc, _)) in st.row_rects.iter().enumerate() {
            let (label, hk, dot_col) = items[i];
            let hov = st.hovered_idx == Some(i);
            let is_exit = i == 9;
            let is_auto = i == 8;
            let is_upd_avail = i == 7 && avail_ver.is_some();

            if hov {
                let (r, g, b) = if is_exit {
                    (185, 42, 42)
                } else if is_upd_avail {
                    (36, 130, 74)
                } else {
                    (56, 58, 68)
                };
                surf.fill_rounded_rect(rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, 7, 255, r, g, b);
            }

            if let Some(col) = dot_col {
                surf.fill_rounded_rect(rc.left + 10, rc.top + 11, 10, 10, 3, 255, col[0], col[1], col[2]);
            } else if is_auto {
                let bx = rc.left + 8;
                let by = rc.top + 9;
                surf.fill_rounded_rect(
                    bx,
                    by,
                    16,
                    16,
                    4,
                    255,
                    if st.autostart { 0 } else { 58 },
                    if st.autostart { 120 } else { 58 },
                    if st.autostart { 212 } else { 66 },
                );
                if st.autostart {
                    surf.draw_text("✓", bx, by, 16, 16, font_sub, 255, 255, 255, (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);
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
                    245
                } else if is_upd_avail && !hov {
                    120
                } else {
                    245
                },
                if is_exit && !hov {
                    120
                } else if is_upd_avail && !hov {
                    235
                } else {
                    245
                },
                if is_exit && !hov {
                    120
                } else if is_upd_avail && !hov {
                    160
                } else {
                    250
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
                    175,
                    182,
                    195,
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
            145,
            150,
            162,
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
                        if is_autostart {
                            st.autostart = !st.autostart;
                        }
                        return Some((st.main_hwnd, *cmd_id, is_autostart));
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
        WM_KEYDOWN => {
            if wparam.0 as u16 == VK_ESCAPE.0 {
                close_tray_menu();
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
