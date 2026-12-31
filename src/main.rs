#![windows_subsystem = "windows"]

mod always_on_top;
mod caps_indicator;
mod color_picker;
mod config;
mod fancyzones;
mod keyboard_manager;
mod quick_access;
mod screen_ruler;
mod theme;
mod tray_menu;
mod updater;
mod win_utils;

use std::cell::RefCell;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT,
    VK_LEFT, VK_OEM_MINUS, VK_OEM_PLUS, VK_RIGHT,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW, GetMessageW,
    LoadIconW, PostMessageW, PostQuitMessage, TranslateMessage, HMENU, IDI_APPLICATION, MSG,
    WM_APP, WM_COMMAND, WM_DESTROY, WM_DISPLAYCHANGE, WM_HOTKEY, WM_LBUTTONUP, WM_RBUTTONUP,
    WM_TIMER, WS_OVERLAPPEDWINDOW,
};

use config::AppConfig;
use quick_access::{
    destroy_quick_access, show_quick_access, toggle_quick_access, WM_APP_EXIT,
    WM_LAUNCH_ALWAYS_ON_TOP, WM_LAUNCH_CAPS_INDICATOR, WM_LAUNCH_COLOR_PICKER, WM_LAUNCH_FANCYZONES,
    WM_LAUNCH_KEYBOARD_MANAGER, WM_LAUNCH_SCREEN_RULER,
};
use win_utils::{register_window_class, to_wide};

const WM_TRAY_ICON: u32 = WM_APP + 50;
const WM_SHOW_EXISTING: u32 = WM_APP + 51;
const HK_QUICK_ACCESS: i32 = 1;
const HK_COLOR_PICKER: i32 = 2;
const HK_SCREEN_RULER: i32 = 3;
const HK_FANCYZONES: i32 = 4;
const HK_ZONE_PREV: i32 = 5;
const HK_ZONE_NEXT: i32 = 6;
const HK_ALWAYS_ON_TOP: i32 = 7;
const HK_KEYBOARD_MANAGER: i32 = 8;
const HK_AOT_OPACITY_UP: i32 = 9;
const HK_AOT_OPACITY_DOWN: i32 = 10;
const HK_CAPS_INDICATOR: i32 = 11;

const CMD_QUICK_ACCESS: usize = 1001;
const CMD_COLOR_PICKER: usize = 1002;
const CMD_FANCYZONES: usize = 1003;
const CMD_SCREEN_RULER: usize = 1004;
const CMD_ALWAYS_ON_TOP: usize = 1005;
const CMD_KEYBOARD_MANAGER: usize = 1006;
const CMD_CAPS_INDICATOR: usize = 1009;
const CMD_CHECK_UPDATES: usize = 1010;
const CMD_WIN_ACCENT: usize = 1011;
const CMD_AUTOSTART: usize = 1007;
const CMD_EXIT: usize = 1008;

thread_local! {
    static APP_CONFIG: RefCell<AppConfig> = RefCell::new(AppConfig::load());
}

fn add_tray_icon(hwnd: HWND) {
    unsafe {
        let hmod = GetModuleHandleW(None).unwrap_or_default();
        let hicon = LoadIconW(hmod, PCWSTR(1 as *const u16))
            .or_else(|_| LoadIconW(None, IDI_APPLICATION))
            .unwrap_or_default();
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY_ICON,
            hIcon: hicon,
            ..Default::default()
        };
        let tip = to_wide("RustPowerToys (Ctrl+Shift+Q)");
        let len = tip.len().min(nid.szTip.len());
        nid.szTip[..len].copy_from_slice(&tip[..len]);
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    }
}

fn remove_tray_icon(hwnd: HWND) {
    unsafe {
        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            ..Default::default()
        };
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

fn show_tray_menu(hwnd: HWND) {
    // Recarga desde disco: Acceso rápido puede haber cambiado tema/acento y la copia
    // en APP_CONFIG quedaría desincronizada.
    let fresh = AppConfig::load();
    theme::sync_from_config(&fresh);
    APP_CONFIG.with(|c| *c.borrow_mut() = fresh.clone());
    let (is_autostart, use_accent) = (fresh.start_with_windows, fresh.use_windows_accent);
    tray_menu::show_fluent_tray_menu(
        hwnd,
        is_autostart,
        use_accent,
        CMD_QUICK_ACCESS,
        CMD_COLOR_PICKER,
        CMD_FANCYZONES,
        CMD_SCREEN_RULER,
        CMD_ALWAYS_ON_TOP,
        CMD_KEYBOARD_MANAGER,
        CMD_CAPS_INDICATOR,
        CMD_CHECK_UPDATES,
        CMD_WIN_ACCENT,
        CMD_AUTOSTART,
        CMD_EXIT,
    );
}

fn register_aot_hotkey(hwnd: HWND, cfg: &AppConfig) {
    unsafe {
        let _ = UnregisterHotKey(hwnd, HK_ALWAYS_ON_TOP);
        let mods = HOT_KEY_MODIFIERS(cfg.aot_hotkey_mods) | MOD_NOREPEAT;
        let _ = RegisterHotKey(hwnd, HK_ALWAYS_ON_TOP, mods, cfg.aot_hotkey_vk as u32);
    }
}

fn register_hotkeys(hwnd: HWND) {
    unsafe {
        let mods = MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT;
        let _ = RegisterHotKey(hwnd, HK_QUICK_ACCESS, mods, b'Q' as u32);
        let _ = RegisterHotKey(hwnd, HK_COLOR_PICKER, mods, b'C' as u32);
        let _ = RegisterHotKey(hwnd, HK_SCREEN_RULER, mods, b'M' as u32);
        let _ = RegisterHotKey(hwnd, HK_FANCYZONES, mods, b'Z' as u32);
        let _ = RegisterHotKey(hwnd, HK_ZONE_PREV, mods, VK_LEFT.0 as u32);
        let _ = RegisterHotKey(hwnd, HK_ZONE_NEXT, mods, VK_RIGHT.0 as u32);
        let _ = RegisterHotKey(hwnd, HK_KEYBOARD_MANAGER, mods, b'K' as u32);
        let _ = RegisterHotKey(hwnd, HK_AOT_OPACITY_UP, mods, VK_OEM_PLUS.0 as u32);
        let _ = RegisterHotKey(hwnd, HK_AOT_OPACITY_DOWN, mods, VK_OEM_MINUS.0 as u32);
        let _ = RegisterHotKey(hwnd, HK_CAPS_INDICATOR, mods, b'L' as u32);
    }
    APP_CONFIG.with(|c| register_aot_hotkey(hwnd, &c.borrow()));
}

fn unregister_hotkeys(hwnd: HWND) {
    unsafe {
        for id in [
            HK_QUICK_ACCESS,
            HK_COLOR_PICKER,
            HK_SCREEN_RULER,
            HK_FANCYZONES,
            HK_ZONE_PREV,
            HK_ZONE_NEXT,
            HK_ALWAYS_ON_TOP,
            HK_KEYBOARD_MANAGER,
            HK_AOT_OPACITY_UP,
            HK_AOT_OPACITY_DOWN,
            HK_CAPS_INDICATOR,
        ] {
            let _ = UnregisterHotKey(hwnd, id);
        }
    }
}

unsafe extern "system" fn main_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TIMER => {
            if fancyzones::handle_drag_timer(wparam.0)
                || always_on_top::handle_aot_timer(hwnd, wparam.0)
                || caps_indicator::handle_caps_timer(hwnd, wparam.0)
            {
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_HOTKEY => {
            match wparam.0 as i32 {
                HK_QUICK_ACCESS => toggle_quick_access(hwnd),
                HK_COLOR_PICKER => color_picker::start_color_picker(hwnd),
                HK_SCREEN_RULER => screen_ruler::start_screen_ruler(),
                HK_FANCYZONES => {
                    APP_CONFIG.with(|cfg| {
                        fancyzones::open_zone_editor(hwnd, &cfg.borrow());
                    });
                }
                HK_ZONE_PREV => fancyzones::snap_foreground_cycle(false),
                HK_ZONE_NEXT => fancyzones::snap_foreground_cycle(true),
                HK_ALWAYS_ON_TOP => always_on_top::toggle_always_on_top(hwnd),
                HK_AOT_OPACITY_UP => always_on_top::adjust_pinned_opacity(25),
                HK_AOT_OPACITY_DOWN => always_on_top::adjust_pinned_opacity(-25),
                HK_KEYBOARD_MANAGER => {
                    APP_CONFIG.with(|cfg| {
                        keyboard_manager::open_keyboard_manager(hwnd, &cfg.borrow());
                    });
                }
                HK_CAPS_INDICATOR => {
                    APP_CONFIG.with(|cfg| {
                        caps_indicator::open_caps_settings(hwnd, &cfg.borrow());
                    });
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_TRAY_ICON => {
            let ev = lparam.0 as u32;
            if ev == WM_LBUTTONUP {
                toggle_quick_access(hwnd);
            } else if ev == WM_RBUTTONUP {
                show_tray_menu(hwnd);
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let cmd = wparam.0 & 0xFFFF;
            match cmd {
                CMD_QUICK_ACCESS => toggle_quick_access(hwnd),
                CMD_COLOR_PICKER => color_picker::start_color_picker(hwnd),
                CMD_FANCYZONES => APP_CONFIG.with(|cfg| {
                    fancyzones::open_zone_editor(hwnd, &cfg.borrow());
                }),
                CMD_SCREEN_RULER => screen_ruler::start_screen_ruler(),
                CMD_ALWAYS_ON_TOP => APP_CONFIG.with(|cfg| {
                    always_on_top::open_aot_settings(hwnd, &cfg.borrow());
                }),
                CMD_KEYBOARD_MANAGER => APP_CONFIG.with(|cfg| {
                    keyboard_manager::open_keyboard_manager(hwnd, &cfg.borrow());
                }),
                CMD_CAPS_INDICATOR => APP_CONFIG.with(|cfg| {
                    caps_indicator::open_caps_settings(hwnd, &cfg.borrow());
                }),
                CMD_CHECK_UPDATES => updater::check_for_updates_async(hwnd, false),
                CMD_WIN_ACCENT => APP_CONFIG.with(|cfg| {
                    let mut c = cfg.borrow_mut();
                    c.use_windows_accent = !c.use_windows_accent;
                    theme::sync_from_config(&c);
                    c.save();
                }),
                CMD_AUTOSTART => APP_CONFIG.with(|cfg| {
                    let mut c = cfg.borrow_mut();
                    c.start_with_windows = !c.start_with_windows;
                    win_utils::set_autostart_enabled(c.start_with_windows);
                    c.save();
                }),
                CMD_EXIT => {
                    let _ = DestroyWindow(hwnd);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_LAUNCH_COLOR_PICKER => {
            color_picker::start_color_picker(hwnd);
            LRESULT(0)
        }
        WM_LAUNCH_FANCYZONES => {
            APP_CONFIG.with(|cfg| {
                fancyzones::open_zone_editor(hwnd, &cfg.borrow());
            });
            LRESULT(0)
        }
        WM_LAUNCH_SCREEN_RULER => {
            screen_ruler::start_screen_ruler();
            LRESULT(0)
        }
        WM_LAUNCH_ALWAYS_ON_TOP => {
            APP_CONFIG.with(|cfg| {
                always_on_top::open_aot_settings(hwnd, &cfg.borrow());
            });
            LRESULT(0)
        }
        WM_LAUNCH_KEYBOARD_MANAGER => {
            APP_CONFIG.with(|cfg| {
                keyboard_manager::open_keyboard_manager(hwnd, &cfg.borrow());
            });
            LRESULT(0)
        }
        WM_LAUNCH_CAPS_INDICATOR => {
            APP_CONFIG.with(|cfg| {
                caps_indicator::open_caps_settings(hwnd, &cfg.borrow());
            });
            LRESULT(0)
        }
        WM_APP_EXIT | updater::WM_UPDATE_EXIT_APP => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        updater::WM_UPDATE_CHECK_DONE => {
            updater::handle_update_check_done(hwnd, wparam.0 != 0);
            LRESULT(0)
        }
        color_picker::WM_COLOR_PICKED => {
            let packed = wparam.0;
            let r = (packed & 0xFF) as u8;
            let g = ((packed >> 8) & 0xFF) as u8;
            let b = ((packed >> 16) & 0xFF) as u8;
            APP_CONFIG.with(|cfg| {
                let mut c = cfg.borrow_mut();
                c.push_color([r, g, b]);
                c.save();
                color_picker::show_color_editor(hwnd, [r, g, b], &c);
            });
            LRESULT(0)
        }
        fancyzones::WM_CONFIG_UPDATED
        | keyboard_manager::WM_KM_UPDATED
        | always_on_top::WM_AOT_UPDATED
        | caps_indicator::WM_CAPS_UPDATED => {
            APP_CONFIG.with(|cfg| {
                let loaded = AppConfig::load();
                theme::sync_from_config(&loaded);
                register_aot_hotkey(hwnd, &loaded);
                caps_indicator::update_caps_config(&loaded);
                keyboard_manager::update_keyboard_manager(&loaded);
                *cfg.borrow_mut() = loaded;
            });
            LRESULT(0)
        }
        WM_SHOW_EXISTING => {
            show_quick_access(hwnd);
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            fancyzones::restore_window_zones();
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_DESTROY => {
            unregister_hotkeys(hwnd);
            remove_tray_icon(hwnd);
            updater::shutdown_update_dialog();
            caps_indicator::shutdown_caps_indicator();
            always_on_top::shutdown_always_on_top();
            keyboard_manager::shutdown_keyboard_manager();
            fancyzones::shutdown_fancyzones();
            destroy_quick_access();
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let class_name = "RustPowerToys_MainController";
    let wide_class = to_wide(class_name);
    let mutex_name = to_wide("Local\\RustPowerToys_SingleInstance");
    let mutex = unsafe { CreateMutexW(None, false, PCWSTR(mutex_name.as_ptr())) };
    let already_running = unsafe { GetLastError() == ERROR_ALREADY_EXISTS };
    if already_running {
        unsafe {
            if let Ok(existing) = FindWindowW(PCWSTR(wide_class.as_ptr()), None) {
                if !existing.0.is_null() {
                    let _ = PostMessageW(existing, WM_SHOW_EXISTING, WPARAM(0), LPARAM(0));
                }
            }
            if let Ok(h) = mutex {
                let _ = CloseHandle(h);
            }
        }
        return;
    }

    let _ = register_window_class(
        class_name,
        Some(main_wnd_proc),
        win_utils::default_arrow_cursor(),
    );

    let wide_title = to_wide("RustPowerToys");
    let hwnd = unsafe {
        CreateWindowExW(
            Default::default(),
            PCWSTR(wide_class.as_ptr()),
            PCWSTR(wide_title.as_ptr()),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            0,
            0,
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

    add_tray_icon(hwnd);
    register_hotkeys(hwnd);

    let initial_cfg = APP_CONFIG.with(|c| c.borrow().clone());
    theme::sync_from_config(&initial_cfg);
    win_utils::set_autostart_enabled(initial_cfg.start_with_windows);
    fancyzones::init_fancyzones(hwnd, initial_cfg.clone());
    keyboard_manager::init_keyboard_manager(&initial_cfg);
    always_on_top::init_always_on_top(&initial_cfg);
    caps_indicator::init_caps_indicator(hwnd, &initial_cfg);
    updater::check_for_updates_async(hwnd, true);

    let start_hidden = std::env::args()
        .skip(1)
        .any(|a| a.eq_ignore_ascii_case("--hidden") || a.eq_ignore_ascii_case("--autostart"));
    if !start_hidden {
        toggle_quick_access(hwnd);
    }

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if let Ok(h) = mutex {
            let _ = CloseHandle(h);
        }
    }
}
