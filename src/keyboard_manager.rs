use std::cell::RefCell;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{DeleteObject, DT_CENTER, DT_LEFT, DT_SINGLELINE, DT_VCENTER};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyNameTextW, MapVirtualKeyW, ReleaseCapture, SendInput, INPUT, INPUT_0,
    INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, VIRTUAL_KEY, VK_CAPITAL,
    VK_CONTROL, VK_ESCAPE, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_RCONTROL,
    VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowRect, PostMessageW,
    SendMessageW, SetForegroundWindow, SetWindowsHookExW, ShowWindow, UnhookWindowsHookEx, HHOOK,
    HMENU, HTCAPTION, IDC_ARROW, KBDLLHOOKSTRUCT, LLKHF_EXTENDED, LLKHF_INJECTED, SW_SHOW,
    WH_KEYBOARD_LL, WM_APP, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_NCLBUTTONDOWN, WM_SYSKEYDOWN, WM_SYSKEYUP, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};

use crate::config::{AppConfig, KeyRemap, MacroBinding, MacroStep};
use crate::win_utils::{
    create_ui_font, primary_monitor_work_rect, register_window_class, to_wide, AlphaSurface,
};

pub const WM_KM_UPDATED: u32 = WM_APP + 30;
const WM_KM_TESTER_EVENT: u32 = WM_APP + 31;
const WM_KM_MACRO_CAPTURED: u32 = WM_APP + 32;
const REMAP_MAGIC_EXTRA: usize = 0x5250_544B; // "RPTK"

const KM_W: i32 = 760;
const KM_H: i32 = 540;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KmTab {
    Remaps,
    Macros,
    Tester,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KmHit {
    None,
    CloseBtn,
    Tab(usize),
    ToggleEnabled,
    // Remap tab
    CaptureFrom,
    CaptureTo,
    AddRemapBtn,
    DeleteRemap(usize),
    // Macro tab
    CaptureTrigger,
    CaptureStep,
    ClearSteps,
    AddMacroBtn,
    DeleteMacro(usize),
    // Bottom
    SaveBtn,
}

#[derive(Debug, Clone)]
struct TesterKeyInfo {
    name: String,
    vk: u16,
    scan: u32,
    extended: bool,
    mods: u32,
}

struct KmRuntime {
    enabled: bool,
    remaps: Vec<KeyRemap>,
    macros: Vec<MacroBinding>,
    hook: HHOOK,
}

struct KmEditorState {
    hwnd: HWND,
    main_hwnd: HWND,
    win_x: i32,
    win_y: i32,
    config: AppConfig,
    tab: KmTab,
    // Remap draft
    draft_from: u16,
    draft_to: u16,
    capturing_remap: Option<u8>, // 1 = from, 2 = to
    // Macro draft
    draft_trig_mods: u32,
    draft_trig_vk: u16,
    draft_steps: Vec<MacroStep>,
    capturing_macro: Option<u8>, // 1 = trigger, 2 = add step
    // Tester state
    last_tested: Option<TesterKeyInfo>,
    tester_history: Vec<String>,
    // UI
    hovered: KmHit,
    pressed: KmHit,
    close_rect: RECT,
    tab_rects: [RECT; 3],
    toggle_rect: RECT,
    from_rect: RECT,
    to_rect: RECT,
    add_remap_rect: RECT,
    trig_rect: RECT,
    step_rect: RECT,
    clear_steps_rect: RECT,
    add_macro_rect: RECT,
    save_rect: RECT,
    delete_rects: Vec<RECT>,
}

thread_local! {
    static KM_RUNTIME: RefCell<Option<KmRuntime>> = const { RefCell::new(None) };
    static KM_EDITOR: RefCell<Option<KmEditorState>> = const { RefCell::new(None) };
}

pub fn vk_name(vk: u16) -> String {
    match vk {
        0x08 => "Retroceso".into(),
        0x09 => "Tab".into(),
        0x0C => "Clear".into(),
        0x0D => "Enter".into(),
        0x10 => "Shift".into(),
        0x11 => "Ctrl".into(),
        0x12 => "Alt".into(),
        0x13 => "Pausa".into(),
        0x14 => "Bloq Mayús".into(),
        0x1B => "Esc".into(),
        0x20 => "Espacio".into(),
        0x21 => "Re Pág".into(),
        0x22 => "Av Pág".into(),
        0x23 => "Fin".into(),
        0x24 => "Inicio".into(),
        0x25 => "Izquierda".into(),
        0x26 => "Arriba".into(),
        0x27 => "Derecha".into(),
        0x28 => "Abajo".into(),
        0x29 => "Select".into(),
        0x2C => "Impr Pant".into(),
        0x2D => "Insert".into(),
        0x2E => "Supr".into(),
        0x5B => "Win Izq".into(),
        0x5C => "Win Der".into(),
        0x5D => "Menú / Apps".into(),
        0x5F => "Sleep".into(),
        0x60..=0x69 => format!("Num {}", vk - 0x60),
        0x6A => "Num *".into(),
        0x6B => "Num +".into(),
        0x6C => "Num Sep".into(),
        0x6D => "Num -".into(),
        0x6E => "Num .".into(),
        0x6F => "Num /".into(),
        0x70..=0x87 => format!("F{}", vk - 0x6F), // F1 .. F24
        0x90 => "Bloq Num".into(),
        0x91 => "Bloq Despl".into(),
        0xA0 => "Shift Izq".into(),
        0xA1 => "Shift Der".into(),
        0xA2 => "Ctrl Izq".into(),
        0xA3 => "Ctrl Der".into(),
        0xA4 => "Alt Izq".into(),
        0xA5 => "Alt Der".into(),
        0xA6 => "Nav Atrás".into(),
        0xA7 => "Nav Adelante".into(),
        0xA8 => "Nav Recargar".into(),
        0xA9 => "Nav Detener".into(),
        0xAA => "Nav Buscar".into(),
        0xAB => "Nav Favoritos".into(),
        0xAC => "Nav Inicio".into(),
        0xAD => "Silenciar".into(),
        0xAE => "Vol -".into(),
        0xAF => "Vol +".into(),
        0xB0 => "Pista Sig".into(),
        0xB1 => "Pista Ant".into(),
        0xB2 => "Media Stop".into(),
        0xB3 => "Play / Pausa".into(),
        0xB4 => "Correo".into(),
        0xB5 => "Media".into(),
        0xB6 => "App 1".into(),
        0xB7 => "App 2".into(),
        0xBA => "; / Ñ".into(),
        0xBB => "= / +".into(),
        0xBC => ",".into(),
        0xBD => "-".into(),
        0xBE => ".".into(),
        0xBF => "/".into(),
        0xC0 => "` / º".into(),
        0xDB => "[".into(),
        0xDC => "\\".into(),
        0xDD => "]".into(),
        0xDE => "'".into(),
        0xE2 => "< >".into(),
        0x30..=0x39 => format!("{}", (vk as u8) as char),
        0x41..=0x5A => format!("{}", (vk as u8) as char),
        _ => {
            // Fallback to OS key name via MapVirtualKeyW + GetKeyNameTextW
            unsafe {
                let sc = MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC);
                if sc != 0 {
                    let mut buf = [0u16; 64];
                    let len = GetKeyNameTextW((sc << 16) as i32, &mut buf);
                    if len > 0 {
                        let s = String::from_utf16_lossy(&buf[..len as usize]);
                        if !s.trim().is_empty() {
                            return s;
                        }
                    }
                }
            }
            format!("Tecla 0x{:02X}", vk)
        }
    }
}

fn format_combo(mods: u32, vk: u16) -> String {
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
    parts.join("+")
}

fn current_async_mods() -> u32 {
    unsafe {
        let mut m = 0u32;
        if (GetAsyncKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0 {
            m |= 1;
        }
        if (GetAsyncKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 {
            m |= 2;
        }
        if (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0 {
            m |= 4;
        }
        if ((GetAsyncKeyState(VK_LWIN.0 as i32) as u16 & 0x8000) != 0)
            || ((GetAsyncKeyState(VK_RWIN.0 as i32) as u16 & 0x8000) != 0)
        {
            m |= 8;
        }
        m
    }
}

fn is_modifier_vk(vk: u16) -> bool {
    vk == VK_CONTROL.0
        || vk == VK_LCONTROL.0
        || vk == VK_RCONTROL.0
        || vk == VK_SHIFT.0
        || vk == VK_LSHIFT.0
        || vk == VK_RSHIFT.0
        || vk == VK_MENU.0
        || vk == VK_LMENU.0
        || vk == VK_RMENU.0
        || vk == VK_LWIN.0
        || vk == VK_RWIN.0
}

fn send_vk_event(vk: u16, key_up: bool) {
    let mut flags = Default::default();
    if key_up {
        flags = KEYEVENTF_KEYUP;
    }
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: REMAP_MAGIC_EXTRA,
            },
        },
    };
    unsafe {
        let _ = SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
    }
}

fn execute_macro(steps: &[MacroStep]) {
    for step in steps {
        if (step.mods & 2) != 0 { send_vk_event(VK_LCONTROL.0, false); }
        if (step.mods & 4) != 0 { send_vk_event(VK_LSHIFT.0, false); }
        if (step.mods & 1) != 0 { send_vk_event(VK_LMENU.0, false); }
        if (step.mods & 8) != 0 { send_vk_event(VK_LWIN.0, false); }

        send_vk_event(step.vk, false);
        send_vk_event(step.vk, true);

        if (step.mods & 8) != 0 { send_vk_event(VK_LWIN.0, true); }
        if (step.mods & 1) != 0 { send_vk_event(VK_LMENU.0, true); }
        if (step.mods & 4) != 0 { send_vk_event(VK_LSHIFT.0, true); }
        if (step.mods & 2) != 0 { send_vk_event(VK_LCONTROL.0, true); }
    }
}

pub fn init_keyboard_manager(config: &AppConfig) {
    shutdown_keyboard_manager();
    let hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(km_ll_proc), None, 0) }
        .unwrap_or_default();
    KM_RUNTIME.with(|cell| {
        *cell.borrow_mut() = Some(KmRuntime {
            enabled: config.keyboard_manager_enabled,
            remaps: config.key_remaps.clone(),
            macros: config.key_macros.clone(),
            hook,
        });
    });
}

pub fn update_keyboard_manager(config: &AppConfig) {
    KM_RUNTIME.with(|cell| {
        if let Some(rt) = cell.borrow_mut().as_mut() {
            rt.enabled = config.keyboard_manager_enabled;
            rt.remaps = config.key_remaps.clone();
            rt.macros = config.key_macros.clone();
        }
    });
}

pub fn shutdown_keyboard_manager() {
    KM_RUNTIME.with(|cell| {
        if let Some(rt) = cell.borrow_mut().take() {
            unsafe {
                if !rt.hook.is_invalid() {
                    let _ = UnhookWindowsHookEx(rt.hook);
                }
            }
        }
    });
}

unsafe extern "system" fn km_ll_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let info = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let is_injected = (info.flags.0 & LLKHF_INJECTED.0) != 0 || info.dwExtraInfo == REMAP_MAGIC_EXTRA;
        let msg = wparam.0 as u32;
        let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
        let vk = info.vkCode as u16;

        // Check if Editor is in Tester tab or capturing a macro/remap
        enum EditorAction {
            None,
            Tester(HWND),
            CaptureMacro(HWND),
            SkipRemap,
        }
        let ed_act = KM_EDITOR.with(|c| {
            let b = c.borrow();
            let Some(st) = b.as_ref() else { return EditorAction::None };
            if st.tab == KmTab::Tester {
                return EditorAction::Tester(st.hwnd);
            }
            if st.capturing_macro.is_some() {
                return EditorAction::CaptureMacro(st.hwnd);
            }
            if st.capturing_remap.is_some() {
                return EditorAction::SkipRemap;
            }
            EditorAction::None
        });

        match ed_act {
            EditorAction::Tester(hwnd) if !is_injected && is_down => {
                let scan = info.scanCode;
                let extended = (info.flags.0 & LLKHF_EXTENDED.0) != 0;
                let mods = current_async_mods();
                KM_EDITOR.with(|c| {
                    if let Some(st) = c.borrow_mut().as_mut() {
                        let name = vk_name(vk);
                        let entry = format!("{} (0x{:02X})", name, vk);
                        st.tester_history.insert(0, entry);
                        st.tester_history.truncate(8);
                        st.last_tested = Some(TesterKeyInfo { name, vk, scan, extended, mods });
                    }
                });
                let _ = PostMessageW(hwnd, WM_KM_TESTER_EVENT, WPARAM(0), LPARAM(0));
                // Do not block modifiers or Esc, but keep tester responsive
                if !is_modifier_vk(vk) && vk != VK_ESCAPE.0 {
                    return LRESULT(1);
                }
            }
            EditorAction::CaptureMacro(hwnd) if !is_injected => {
                if is_down && !is_modifier_vk(vk) {
                    let mods = current_async_mods();
                    let _ = PostMessageW(hwnd, WM_KM_MACRO_CAPTURED, WPARAM(vk as usize), LPARAM(mods as isize));
                }
                return LRESULT(1);
            }
            EditorAction::SkipRemap => {}
            _ => {
                if !is_injected {
                    // 1) Check Macros first on keydown
                    let matched_macro = if is_down && !is_modifier_vk(vk) {
                        let mods = current_async_mods();
                        KM_RUNTIME.with(|cell| {
                            let b = cell.borrow();
                            let rt = b.as_ref()?;
                            if !rt.enabled {
                                return None;
                            }
                            rt.macros
                                .iter()
                                .find(|m| m.trigger_vk == vk && m.trigger_mods == mods)
                                .map(|m| m.steps.clone())
                        })
                    } else {
                        None
                    };

                    if let Some(steps) = matched_macro {
                        execute_macro(&steps);
                        return LRESULT(1);
                    }

                    // 2) Check 1-to-1 Key Remaps
                    let mapped = KM_RUNTIME.with(|cell| {
                        let borrow = cell.borrow();
                        let rt = borrow.as_ref()?;
                        if !rt.enabled {
                            return None;
                        }
                        rt.remaps.iter().find(|r| r.from_vk == vk).map(|r| r.to_vk)
                    });

                    if let Some(target_vk) = mapped {
                        if is_down || is_up {
                            send_vk_event(target_vk, is_up);
                            return LRESULT(1);
                        }
                    }
                }
            }
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

pub fn open_keyboard_manager(main_hwnd: HWND, config: &AppConfig) {
    KM_EDITOR.with(|cell| {
        if let Some(st) = cell.borrow_mut().take() {
            unsafe {
                let _ = DestroyWindow(st.hwnd);
            }
        }
    });

    let class_name = "RustPowerToys_KeyboardManager";
    let _ = register_window_class(class_name, Some(km_wnd_proc), IDC_ARROW);

    let mon = primary_monitor_work_rect();
    let win_x = mon.left + (mon.right - mon.left - KM_W) / 2;
    let win_y = mon.top + (mon.bottom - mon.top - KM_H) / 2;

    let wide_class = to_wide(class_name);
    let wide_title = to_wide("Administrador de teclado");
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            PCWSTR(wide_class.as_ptr()),
            PCWSTR(wide_title.as_ptr()),
            WS_POPUP,
            win_x,
            win_y,
            KM_W,
            KM_H,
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

    KM_EDITOR.with(|cell| {
        *cell.borrow_mut() = Some(KmEditorState {
            hwnd,
            main_hwnd,
            win_x,
            win_y,
            config: config.clone(),
            tab: KmTab::Remaps,
            draft_from: VK_CAPITAL.0,
            draft_to: VK_LCONTROL.0,
            capturing_remap: None,
            draft_trig_mods: 0,
            draft_trig_vk: 0x7C, // F13
            draft_steps: vec![MacroStep { mods: 2, vk: b'C' as u16 }],
            capturing_macro: None,
            last_tested: None,
            tester_history: Vec::new(),
            hovered: KmHit::None,
            pressed: KmHit::None,
            close_rect: RECT { left: KM_W - 46, top: 10, right: KM_W - 10, bottom: 40 },
            tab_rects: [
                RECT { left: 24, top: 52, right: 196, bottom: 86 },
                RECT { left: 206, top: 52, right: 386, bottom: 86 },
                RECT { left: 396, top: 52, right: 576, bottom: 86 },
            ],
            toggle_rect: RECT { left: KM_W - 166, top: 52, right: KM_W - 24, bottom: 86 },
            from_rect: RECT { left: 24, top: 112, right: 240, bottom: 152 },
            to_rect: RECT { left: 288, top: 112, right: 504, bottom: 152 },
            add_remap_rect: RECT { left: 524, top: 112, right: KM_W - 24, bottom: 152 },
            trig_rect: RECT { left: 24, top: 112, right: 224, bottom: 152 },
            step_rect: RECT { left: 256, top: 112, right: 446, bottom: 152 },
            clear_steps_rect: RECT { left: 456, top: 112, right: 546, bottom: 152 },
            add_macro_rect: RECT { left: 556, top: 112, right: KM_W - 24, bottom: 152 },
            save_rect: RECT { left: KM_W - 204, top: KM_H - 56, right: KM_W - 24, bottom: KM_H - 18 },
            delete_rects: Vec::new(),
        });
    });

    render_km_editor();
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

fn render_km_editor() {
    KM_EDITOR.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(st) = borrow.as_mut() else { return };
        let Some(mut surf) = AlphaSurface::new(KM_W, KM_H) else { return };

        surf.clear(0);
        surf.fill_rounded_rect(0, 0, KM_W, KM_H, 12, 246, 30, 30, 34);
        surf.fill_rounded_rect(1, 1, KM_W - 2, 98, 11, 255, 24, 24, 28);
        surf.fill_rect(1, 86, KM_W - 2, 14, 255, 24, 24, 28);
        surf.draw_rounded_rect_outline(0, 0, KM_W, KM_H, 12, 165, 95, 95, 105);

        let font_title = create_ui_font(18, true, false);
        let font_btn = create_ui_font(14, false, true);
        let font_sub = create_ui_font(14, false, false);
        let font_big = create_ui_font(26, true, false);

        surf.fill_rounded_rect(24, 15, 14, 14, 4, 255, 124, 96, 230);
        surf.draw_text("Administrador de teclado", 46, 8, 360, 30, font_title, 245, 245, 250, (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);

        let cr = st.close_rect;
        if st.hovered == KmHit::CloseBtn {
            surf.fill_rounded_rect(cr.left, cr.top, cr.right - cr.left, cr.bottom - cr.top, 6, 255, 196, 43, 43);
        }
        surf.draw_text("✕", cr.left, cr.top, cr.right - cr.left, cr.bottom - cr.top, font_btn, 245, 245, 245, (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);

        // Tabs
        let tab_labels = ["Remapear Teclas", "Macros (Secuencias)", "Tester de Teclado"];
        for (i, rc) in st.tab_rects.iter().enumerate() {
            let active = match i {
                0 => st.tab == KmTab::Remaps,
                1 => st.tab == KmTab::Macros,
                _ => st.tab == KmTab::Tester,
            };
            let hov = st.hovered == KmHit::Tab(i);
            surf.fill_rounded_rect(
                rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, 7, 255,
                if active { 0 } else if hov { 62 } else { 44 },
                if active { 120 } else if hov { 62 } else { 44 },
                if active { 212 } else if hov { 72 } else { 52 },
            );
            surf.draw_text(tab_labels[i], rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, font_btn, 245, 245, 250, (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);
        }

        // Global Enable/Disable toggle
        let tr = st.toggle_rect;
        let on = st.config.keyboard_manager_enabled;
        let t_hov = st.hovered == KmHit::ToggleEnabled;
        surf.fill_rounded_rect(
            tr.left, tr.top, tr.right - tr.left, tr.bottom - tr.top, 7, 255,
            if on { if t_hov { 42 } else { 32 } } else if t_hov { 76 } else { 58 },
            if on { if t_hov { 175 } else { 150 } } else if t_hov { 76 } else { 58 },
            if on { if t_hov { 102 } else { 86 } } else if t_hov { 84 } else { 66 },
        );
        surf.draw_text(if on { "Estado: Activo" } else { "Estado: Pausa" }, tr.left, tr.top, tr.right - tr.left, tr.bottom - tr.top, font_btn, 255, 255, 255, (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);

        let draw_cap = |surf: &mut AlphaSurface, rc: RECT, txt: &str, active: bool, hov: bool| {
            surf.fill_rounded_rect(
                rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, 7, 255,
                if active { 45 } else if hov { 58 } else { 44 },
                if active { 60 } else if hov { 58 } else { 44 },
                if active { 92 } else if hov { 66 } else { 50 },
            );
            surf.draw_rounded_rect_outline(
                rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, 7,
                if active || hov { 220 } else { 110 },
                if active { 80 } else { 130 },
                if active { 170 } else { 135 },
                if active { 255 } else { 145 },
            );
            surf.draw_text(txt, rc.left + 8, rc.top, rc.right - rc.left - 16, rc.bottom - rc.top, font_btn, 248, 248, 252, (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);
        };

        st.delete_rects.clear();

        match st.tab {
            KmTab::Remaps => {
                let from_txt = if st.capturing_remap == Some(1) { "Presiona tecla...".to_string() } else { vk_name(st.draft_from) };
                let to_txt = if st.capturing_remap == Some(2) { "Presiona tecla...".to_string() } else { vk_name(st.draft_to) };
                draw_cap(&mut surf, st.from_rect, &from_txt, st.capturing_remap == Some(1), st.hovered == KmHit::CaptureFrom);
                surf.draw_text("→", 240, 112, 48, 40, font_title, 195, 200, 212, (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);
                draw_cap(&mut surf, st.to_rect, &to_txt, st.capturing_remap == Some(2), st.hovered == KmHit::CaptureTo);

                let ar = st.add_remap_rect;
                let add_hov = st.hovered == KmHit::AddRemapBtn;
                surf.fill_rounded_rect(ar.left, ar.top, ar.right - ar.left, ar.bottom - ar.top, 7, 255, if add_hov { 20 } else { 0 }, if add_hov { 140 } else { 120 }, if add_hov { 235 } else { 212 });
                surf.draw_text("+ Agregar remapeo", ar.left, ar.top, ar.right - ar.left, ar.bottom - ar.top, font_btn, 255, 255, 255, (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);

                if st.config.key_remaps.is_empty() {
                    surf.fill_rounded_rect(24, 170, KM_W - 48, 286, 8, 255, 38, 38, 44);
                    surf.draw_text("No hay remapeos. Soporta F1–F24, teclas multimedia, Numpad y teclas especiales.", 36, 170, KM_W - 72, 286, font_sub, 185, 190, 202, (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);
                } else {
                    for (i, r) in st.config.key_remaps.iter().take(6).enumerate() {
                        let ry = 170 + (i as i32) * 46;
                        surf.fill_rounded_rect(24, ry, KM_W - 48, 38, 7, 255, 42, 42, 48);
                        let label = format!("{} (0x{:02X})    →    {} (0x{:02X})", vk_name(r.from_vk), r.from_vk, vk_name(r.to_vk), r.to_vk);
                        surf.draw_text(&label, 40, ry, 540, 38, font_btn, 245, 245, 250, (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);

                        let del_rc = RECT { left: KM_W - 120, top: ry + 5, right: KM_W - 34, bottom: ry + 33 };
                        let del_hov = st.hovered == KmHit::DeleteRemap(i);
                        surf.fill_rounded_rect(del_rc.left, del_rc.top, del_rc.right - del_rc.left, del_rc.bottom - del_rc.top, 5, 255, if del_hov { 196 } else { 70 }, if del_hov { 46 } else { 44 }, if del_hov { 46 } else { 48 });
                        surf.draw_text("Quitar", del_rc.left, del_rc.top, del_rc.right - del_rc.left, del_rc.bottom - del_rc.top, font_sub, 248, 248, 250, (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);
                        st.delete_rects.push(del_rc);
                    }
                }
            }
            KmTab::Macros => {
                let trig_txt = if st.capturing_macro == Some(1) {
                    "Presiona disparador...".to_string()
                } else {
                    format!("Tecla: {}", format_combo(st.draft_trig_mods, st.draft_trig_vk))
                };
                let step_txt = if st.capturing_macro == Some(2) {
                    "Presiona paso...".to_string()
                } else {
                    "+ Añadir paso".to_string()
                };
                draw_cap(&mut surf, st.trig_rect, &trig_txt, st.capturing_macro == Some(1), st.hovered == KmHit::CaptureTrigger);
                surf.draw_text("→", 224, 112, 32, 40, font_title, 195, 200, 212, (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);
                draw_cap(&mut surf, st.step_rect, &step_txt, st.capturing_macro == Some(2), st.hovered == KmHit::CaptureStep);

                let cr_s = st.clear_steps_rect;
                let clr_hov = st.hovered == KmHit::ClearSteps;
                surf.fill_rounded_rect(cr_s.left, cr_s.top, cr_s.right - cr_s.left, cr_s.bottom - cr_s.top, 7, 255, if clr_hov { 76 } else { 52 }, if clr_hov { 76 } else { 52 }, if clr_hov { 86 } else { 60 });
                surf.draw_text("Limpiar", cr_s.left, cr_s.top, cr_s.right - cr_s.left, cr_s.bottom - cr_s.top, font_btn, 240, 240, 245, (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);

                let am = st.add_macro_rect;
                let am_hov = st.hovered == KmHit::AddMacroBtn;
                surf.fill_rounded_rect(am.left, am.top, am.right - am.left, am.bottom - am.top, 7, 255, if am_hov { 20 } else { 0 }, if am_hov { 140 } else { 120 }, if am_hov { 235 } else { 212 });
                surf.draw_text("+ Guardar Macro", am.left, am.top, am.right - am.left, am.bottom - am.top, font_btn, 255, 255, 255, (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);

                // Current sequence preview bar
                let seq_str = if st.draft_steps.is_empty() {
                    "(Sin pasos aún — pulsa '+ Añadir paso')".to_string()
                } else {
                    st.draft_steps
                        .iter()
                        .map(|s| format_combo(s.mods, s.vk))
                        .collect::<Vec<_>>()
                        .join("  ›  ")
                };
                surf.fill_rounded_rect(24, 166, KM_W - 48, 36, 7, 255, 36, 40, 50);
                surf.draw_text(&format!("Secuencia actual:  {}", seq_str), 36, 166, KM_W - 72, 36, font_sub, 165, 215, 255, (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);

                if st.config.key_macros.is_empty() {
                    surf.fill_rounded_rect(24, 214, KM_W - 48, 242, 8, 255, 38, 38, 44);
                    surf.draw_text("No hay macros guardadas. Puedes disparar secuencias desde F13–F24 o cualquier combinación.", 36, 214, KM_W - 72, 242, font_sub, 185, 190, 202, (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);
                } else {
                    for (i, m) in st.config.key_macros.iter().take(5).enumerate() {
                        let ry = 214 + (i as i32) * 46;
                        surf.fill_rounded_rect(24, ry, KM_W - 48, 38, 7, 255, 42, 42, 48);
                        let trig = format_combo(m.trigger_mods, m.trigger_vk);
                        let seq = m.steps.iter().map(|s| format_combo(s.mods, s.vk)).collect::<Vec<_>>().join(" › ");
                        surf.draw_text(&format!("{}   →   {}", trig, seq), 40, ry, 560, 38, font_btn, 245, 245, 250, (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);

                        let del_rc = RECT { left: KM_W - 120, top: ry + 5, right: KM_W - 34, bottom: ry + 33 };
                        let del_hov = st.hovered == KmHit::DeleteMacro(i);
                        surf.fill_rounded_rect(del_rc.left, del_rc.top, del_rc.right - del_rc.left, del_rc.bottom - del_rc.top, 5, 255, if del_hov { 196 } else { 70 }, if del_hov { 46 } else { 44 }, if del_hov { 46 } else { 48 });
                        surf.draw_text("Quitar", del_rc.left, del_rc.top, del_rc.right - del_rc.left, del_rc.bottom - del_rc.top, font_sub, 248, 248, 250, (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);
                        st.delete_rects.push(del_rc);
                    }
                }
            }
            KmTab::Tester => {
                surf.fill_rounded_rect(24, 114, KM_W - 48, 190, 10, 255, 36, 38, 46);
                surf.draw_rounded_rect_outline(24, 114, KM_W - 48, 190, 10, 180, 0, 145, 255);

                if let Some(info) = &st.last_tested {
                    surf.fill_rounded_rect(44, 134, 180, 30, 6, 255, 32, 150, 86);
                    surf.draw_text("✓ Tecla reconocida", 44, 134, 180, 30, font_btn, 255, 255, 255, (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);

                    let combo = format_combo(info.mods & !0, info.vk);
                    surf.draw_text(&info.name, 44, 174, KM_W - 88, 44, font_big, 255, 255, 255, (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);
                    surf.draw_text(
                        &format!("Combinación: {}   |   VK: 0x{:02X} ({})   |   Scan: 0x{:04X}   |   Extendida: {}",
                            combo, info.vk, info.vk, info.scan, if info.extended { "Sí" } else { "No" }),
                        44, 232, KM_W - 88, 28, font_sub, 195, 215, 245, (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
                    );
                } else {
                    surf.draw_text("Presiona cualquier tecla de tu teclado para probarla...", 44, 114, KM_W - 88, 190, font_title, 200, 205, 218, (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);
                }

                surf.fill_rounded_rect(24, 320, KM_W - 48, 138, 8, 255, 38, 38, 44);
                surf.draw_text("Historial reciente:", 40, 330, 200, 26, font_btn, 185, 190, 205, (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);
                let hist_line = if st.tester_history.is_empty() {
                    "(Vacío)".to_string()
                } else {
                    st.tester_history.join("   ·   ")
                };
                surf.draw_text(&hist_line, 40, 366, KM_W - 80, 70, font_sub, 235, 238, 245, (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);
            }
        }

        // Save button
        let sr = st.save_rect;
        let save_hov = st.hovered == KmHit::SaveBtn;
        surf.fill_rounded_rect(sr.left, sr.top, sr.right - sr.left, sr.bottom - sr.top, 7, 255, if save_hov { 20 } else { 0 }, if save_hov { 142 } else { 120 }, if save_hov { 235 } else { 212 });
        surf.draw_text("Guardar y cerrar", sr.left, sr.top, sr.right - sr.left, sr.bottom - sr.top, font_btn, 255, 255, 255, (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);

        unsafe {
            let _ = DeleteObject(font_title);
            let _ = DeleteObject(font_btn);
            let _ = DeleteObject(font_sub);
            let _ = DeleteObject(font_big);
        }

        surf.present(st.hwnd, st.win_x, st.win_y);
    });
}

fn hit_test_km(st: &KmEditorState, x: i32, y: i32) -> KmHit {
    let in_rc = |rc: &RECT| x >= rc.left && x <= rc.right && y >= rc.top && y <= rc.bottom;
    if in_rc(&st.close_rect) { return KmHit::CloseBtn; }
    for (i, rc) in st.tab_rects.iter().enumerate() {
        if in_rc(rc) { return KmHit::Tab(i); }
    }
    if in_rc(&st.toggle_rect) { return KmHit::ToggleEnabled; }
    if in_rc(&st.save_rect) { return KmHit::SaveBtn; }

    match st.tab {
        KmTab::Remaps => {
            if in_rc(&st.from_rect) { return KmHit::CaptureFrom; }
            if in_rc(&st.to_rect) { return KmHit::CaptureTo; }
            if in_rc(&st.add_remap_rect) { return KmHit::AddRemapBtn; }
            for (i, rc) in st.delete_rects.iter().enumerate() {
                if in_rc(rc) { return KmHit::DeleteRemap(i); }
            }
        }
        KmTab::Macros => {
            if in_rc(&st.trig_rect) { return KmHit::CaptureTrigger; }
            if in_rc(&st.step_rect) { return KmHit::CaptureStep; }
            if in_rc(&st.clear_steps_rect) { return KmHit::ClearSteps; }
            if in_rc(&st.add_macro_rect) { return KmHit::AddMacroBtn; }
            for (i, rc) in st.delete_rects.iter().enumerate() {
                if in_rc(rc) { return KmHit::DeleteMacro(i); }
            }
        }
        KmTab::Tester => {}
    }
    KmHit::None
}

unsafe extern "system" fn km_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_KM_TESTER_EVENT => {
            render_km_editor();
            LRESULT(0)
        }
        WM_KM_MACRO_CAPTURED => {
            let vk = wparam.0 as u16;
            let mods = lparam.0 as u32;
            KM_EDITOR.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return };
                match st.capturing_macro {
                    Some(1) => {
                        st.draft_trig_mods = mods;
                        st.draft_trig_vk = vk;
                        st.capturing_macro = None;
                    }
                    Some(2) => {
                        if st.draft_steps.len() < 12 {
                            st.draft_steps.push(MacroStep { mods, vk });
                        }
                        st.capturing_macro = None;
                    }
                    _ => {}
                }
            });
            render_km_editor();
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let changed = KM_EDITOR.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return false };
                let hit = hit_test_km(st, x, y);
                if st.hovered != hit {
                    st.hovered = hit;
                    true
                } else {
                    false
                }
            });
            if changed {
                render_km_editor();
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let hit = KM_EDITOR.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return KmHit::None };
                let h = hit_test_km(st, x, y);
                st.pressed = h;
                h
            });
            if hit == KmHit::None && y <= 44 {
                let _ = ReleaseCapture();
                SendMessageW(hwnd, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(0));
                let mut rc = RECT::default();
                if GetWindowRect(hwnd, &mut rc).is_ok() {
                    KM_EDITOR.with(|cell| {
                        if let Some(st) = cell.borrow_mut().as_mut() {
                            st.win_x = rc.left;
                            st.win_y = rc.top;
                        }
                    });
                }
                return LRESULT(0);
            }
            render_km_editor();
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut close_save: Option<(HWND, bool)> = None;

            KM_EDITOR.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return };
                let hit = hit_test_km(st, x, y);
                let was = st.pressed;
                st.pressed = KmHit::None;
                if hit != was {
                    return;
                }
                match hit {
                    KmHit::CloseBtn => close_save = Some((st.main_hwnd, false)),
                    KmHit::SaveBtn => {
                        st.config.save();
                        update_keyboard_manager(&st.config);
                        close_save = Some((st.main_hwnd, true));
                    }
                    KmHit::Tab(i) => {
                        st.capturing_remap = None;
                        st.capturing_macro = None;
                        st.tab = match i {
                            0 => KmTab::Remaps,
                            1 => KmTab::Macros,
                            _ => KmTab::Tester,
                        };
                    }
                    KmHit::ToggleEnabled => {
                        st.config.keyboard_manager_enabled = !st.config.keyboard_manager_enabled;
                        update_keyboard_manager(&st.config);
                    }
                    KmHit::CaptureFrom => st.capturing_remap = Some(1),
                    KmHit::CaptureTo => st.capturing_remap = Some(2),
                    KmHit::AddRemapBtn => {
                        if st.draft_from != st.draft_to {
                            st.config.key_remaps.retain(|r| r.from_vk != st.draft_from);
                            st.config.key_remaps.push(KeyRemap {
                                from_vk: st.draft_from,
                                to_vk: st.draft_to,
                            });
                            update_keyboard_manager(&st.config);
                        }
                    }
                    KmHit::DeleteRemap(i) => {
                        if i < st.config.key_remaps.len() {
                            st.config.key_remaps.remove(i);
                            update_keyboard_manager(&st.config);
                        }
                    }
                    KmHit::CaptureTrigger => st.capturing_macro = Some(1),
                    KmHit::CaptureStep => st.capturing_macro = Some(2),
                    KmHit::ClearSteps => st.draft_steps.clear(),
                    KmHit::AddMacroBtn => {
                        if !st.draft_steps.is_empty() {
                            st.config.key_macros.retain(|m| {
                                !(m.trigger_vk == st.draft_trig_vk && m.trigger_mods == st.draft_trig_mods)
                            });
                            st.config.key_macros.push(MacroBinding {
                                trigger_mods: st.draft_trig_mods,
                                trigger_vk: st.draft_trig_vk,
                                steps: st.draft_steps.clone(),
                            });
                            update_keyboard_manager(&st.config);
                        }
                    }
                    KmHit::DeleteMacro(i) => {
                        if i < st.config.key_macros.len() {
                            st.config.key_macros.remove(i);
                            update_keyboard_manager(&st.config);
                        }
                    }
                    KmHit::None => {}
                }
            });

            if let Some((main_hwnd, saved)) = close_save {
                KM_EDITOR.with(|cell| {
                    if let Some(st) = cell.borrow_mut().take() {
                        let _ = DestroyWindow(st.hwnd);
                    }
                });
                if saved {
                    let _ = PostMessageW(main_hwnd, WM_KM_UPDATED, WPARAM(0), LPARAM(0));
                }
            } else {
                render_km_editor();
            }
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let vk = wparam.0 as u16;
            let mut close_now = false;
            let mut captured = false;

            KM_EDITOR.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return };
                if let Some(slot) = st.capturing_remap {
                    if slot == 1 {
                        st.draft_from = vk;
                    } else {
                        st.draft_to = vk;
                    }
                    st.capturing_remap = None;
                    captured = true;
                } else if vk == VK_ESCAPE.0 {
                    close_now = true;
                }
            });

            if close_now {
                KM_EDITOR.with(|cell| {
                    if let Some(st) = cell.borrow_mut().take() {
                        let _ = DestroyWindow(st.hwnd);
                    }
                });
            } else if captured {
                render_km_editor();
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
    fn test_vk_names() {
        assert_eq!(vk_name(VK_CAPITAL.0), "Bloq Mayús");
        assert_eq!(vk_name(VK_SHIFT.0), "Shift");
        assert_eq!(vk_name(VK_CONTROL.0), "Ctrl");
        assert_eq!(vk_name(VK_MENU.0), "Alt");
        assert_eq!(vk_name(VK_LSHIFT.0), "Shift Izq");
        assert_eq!(vk_name(0x7C), "F13");
        assert_eq!(vk_name(0x87), "F24");
        assert_eq!(vk_name(0xAF), "Vol +");
        assert_eq!(vk_name(0xB3), "Play / Pausa");
    }
}
