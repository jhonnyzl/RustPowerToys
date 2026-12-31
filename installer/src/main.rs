#![windows_subsystem = "windows"]

use std::cell::RefCell;
use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, FillRect,
    InvalidateRect, SelectObject, SetBkMode, SetTextColor, CLEARTYPE_NATURAL_QUALITY,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DRAW_TEXT_FORMAT, DT_CENTER, DT_LEFT,
    DT_SINGLELINE, DT_VCENTER, FF_DONTCARE, FW_BOLD, FW_NORMAL, FW_SEMIBOLD, HFONT,
    OUT_DEFAULT_PRECIS, PAINTSTRUCT, TRANSPARENT,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyW, RegDeleteKeyW, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_DWORD, REG_SZ,
};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetSystemMetrics, LoadCursorW, PostQuitMessage, RegisterClassExW, SendMessageW,
    SetForegroundWindow, ShowWindow, TranslateMessage, CS_HREDRAW, CS_VREDRAW, HICON, HMENU,
    HTCAPTION, IDC_ARROW, MSG, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, WM_DESTROY, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCLBUTTONDOWN, WM_PAINT, WNDCLASSEXW,
    WS_EX_TOPMOST, WS_POPUP,
};

const APP_EXE_BYTES: &[u8] = include_bytes!("../../target/release/RustPowerToys.exe");
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const WIN_W: i32 = 500;
const WIN_H: i32 = 340;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hit {
    None,
    CloseBtn,
    AutostartCheck,
    InstallBtn,
}

struct SetupState {
    hwnd: HWND,
    autostart: bool,
    installed: bool,
    status_msg: String,
    hovered: Hit,
    close_rect: RECT,
    autostart_rect: RECT,
    install_rect: RECT,
}

thread_local! {
    static STATE: RefCell<Option<SetupState>> = const { RefCell::new(None) };
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF((r as u32) | ((g as u32) << 8) | ((b as u32) << 16))
}

fn make_font(h: i32, bold: bool, semibold: bool) -> HFONT {
    unsafe {
        let face = to_wide("Segoe UI");
        let w = if bold { FW_BOLD.0 } else if semibold { FW_SEMIBOLD.0 } else { FW_NORMAL.0 };
        CreateFontW(
            h, 0, 0, 0, w as i32, 0, 0, 0, DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32, CLIP_DEFAULT_PRECIS.0 as u32,
            CLEARTYPE_NATURAL_QUALITY, (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            PCWSTR(face.as_ptr()),
        )
    }
}

fn install_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(|p| PathBuf::from(p).join("RustPowerToys"))
        .unwrap_or_else(|| PathBuf::from(r"C:\RustPowerToys"))
}

fn set_autostart_reg(enabled: bool, exe_path: &PathBuf) {
    unsafe {
        let subkey = to_wide("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
        let val_name = to_wide("RustPowerToys");
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(subkey.as_ptr()), 0, KEY_SET_VALUE, &mut hkey).is_ok() {
            if enabled {
                let quoted = format!("\"{}\" --hidden", exe_path.display());
                let w = to_wide(&quoted);
                let bytes = std::slice::from_raw_parts(w.as_ptr() as *const u8, w.len() * 2);
                let _ = RegSetValueExW(hkey, PCWSTR(val_name.as_ptr()), 0, REG_SZ, Some(bytes));
            } else {
                let _ = RegDeleteValueW(hkey, PCWSTR(val_name.as_ptr()));
            }
            let _ = RegCloseKey(hkey);
        }
    }
}

fn create_shortcuts(exe_path: &PathBuf) {
    let target = exe_path.display().to_string().replace('\'', "''");
    let script = format!(
        "$ws = New-Object -ComObject WScript.Shell; \
         $sm = [Environment]::GetFolderPath('Programs'); \
         $dk = [Environment]::GetFolderPath('Desktop'); \
         foreach ($dir in @($sm, $dk)) {{ \
           $s = $ws.CreateShortcut((Join-Path $dir 'RustPowerToys.lnk')); \
           $s.TargetPath = '{}'; \
           $s.IconLocation = '{},0'; \
           $s.Save(); \
         }}",
        target, target
    );
    let _ = Command::new("powershell")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
}

fn set_reg_sz(hkey: HKEY, name: &str, value: &str) {
    unsafe {
        let wname = to_wide(name);
        let wval = to_wide(value);
        let bytes = std::slice::from_raw_parts(wval.as_ptr() as *const u8, wval.len() * 2);
        let _ = RegSetValueExW(hkey, PCWSTR(wname.as_ptr()), 0, REG_SZ, Some(bytes));
    }
}

fn set_reg_dword(hkey: HKEY, name: &str, value: u32) {
    unsafe {
        let wname = to_wide(name);
        let bytes = value.to_le_bytes();
        let _ = RegSetValueExW(hkey, PCWSTR(wname.as_ptr()), 0, REG_DWORD, Some(&bytes));
    }
}

fn register_uninstall_entry(dir: &PathBuf, exe_path: &PathBuf, uninstall_exe: &PathBuf, size_kb: u32) {
    unsafe {
        let subkey = to_wide("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\RustPowerToys");
        let mut hkey = HKEY::default();
        if RegCreateKeyW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            &mut hkey,
        )
        .is_ok()
        {
            set_reg_sz(hkey, "DisplayName", "RustPowerToys");
            set_reg_sz(hkey, "DisplayVersion", env!("CARGO_PKG_VERSION"));
            set_reg_sz(hkey, "Publisher", "FancyZones");
            set_reg_sz(hkey, "InstallLocation", &dir.display().to_string());
            set_reg_sz(hkey, "DisplayIcon", &format!("{},0", exe_path.display()));
            set_reg_sz(hkey, "UninstallString", &format!("\"{}\" --uninstall", uninstall_exe.display()));
            set_reg_dword(hkey, "EstimatedSize", size_kb);
            set_reg_dword(hkey, "NoModify", 1);
            set_reg_dword(hkey, "NoRepair", 1);
            let _ = RegCloseKey(hkey);
        }
    }
}

fn remove_shortcuts() {
    let script = "$sm = [Environment]::GetFolderPath('Programs'); \
                  $dk = [Environment]::GetFolderPath('Desktop'); \
                  foreach ($dir in @($sm, $dk)) { \
                    $p = Join-Path $dir 'RustPowerToys.lnk'; \
                    if (Test-Path $p) { Remove-Item -Force $p -ErrorAction SilentlyContinue } \
                  }";
    let _ = Command::new("powershell")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
}

fn perform_uninstall() {
    let _ = Command::new("taskkill")
        .args(["/IM", "RustPowerToys.exe", "/IM", "rust-powertoys.exe", "/F"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    std::thread::sleep(std::time::Duration::from_millis(250));

    let dir = install_dir();
    let exe_path = dir.join("RustPowerToys.exe");
    let legacy_exe_path = dir.join("rust-powertoys.exe");
    let uninstall_exe = dir.join("uninstall.exe");
    set_autostart_reg(false, &exe_path);

    unsafe {
        let subkey = to_wide("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\RustPowerToys");
        let _ = RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(subkey.as_ptr()));
    }

    remove_shortcuts();
    let _ = fs::remove_file(&exe_path);
    let _ = fs::remove_file(&legacy_exe_path);

    // Self-delete uninstall.exe and empty folder after process exits (preserves %APPDATA%\RustPowerToys\config.json)
    let del_cmd = format!(
        "ping -n 2 127.0.0.1 >nul & del /f /q \"{}\" & rmdir \"{}\"",
        uninstall_exe.display(),
        dir.display()
    );
    let _ = Command::new("cmd")
        .args(["/C", &del_cmd])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

fn perform_install(autostart: bool) -> Result<PathBuf, String> {
    // Stop any running instance so exe can be replaced cleanly
    let _ = Command::new("taskkill")
        .args(["/IM", "RustPowerToys.exe", "/IM", "rust-powertoys.exe", "/F"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    std::thread::sleep(std::time::Duration::from_millis(250));

    let dir = install_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("Error creando carpeta: {}", e))?;
    let exe_path = dir.join("RustPowerToys.exe");
    let legacy_exe_path = dir.join("rust-powertoys.exe");
    let _ = fs::remove_file(&legacy_exe_path);
    fs::write(&exe_path, APP_EXE_BYTES).map_err(|e| format!("Error escribiendo ejecutable: {}", e))?;

    let uninstall_exe = dir.join("uninstall.exe");
    if let Ok(cur_exe) = std::env::current_exe() {
        if cur_exe != uninstall_exe {
            let _ = fs::copy(&cur_exe, &uninstall_exe);
        }
    }

    let size_kb = ((APP_EXE_BYTES.len() as u64 + 1023) / 1024).max(1) as u32;
    register_uninstall_entry(&dir, &exe_path, &uninstall_exe, size_kb);

    // Preserve %APPDATA%\RustPowerToys\config.json untouched; only update start_with_windows if config doesn't exist
    set_autostart_reg(autostart, &exe_path);
    create_shortcuts(&exe_path);

    let _ = Command::new(&exe_path).spawn();
    Ok(exe_path)
}

fn hit_test(st: &SetupState, x: i32, y: i32) -> Hit {
    let in_rc = |rc: &RECT| x >= rc.left && x <= rc.right && y >= rc.top && y <= rc.bottom;
    if in_rc(&st.close_rect) { return Hit::CloseBtn; }
    if in_rc(&st.autostart_rect) { return Hit::AutostartCheck; }
    if in_rc(&st.install_rect) { return Hit::InstallBtn; }
    Hit::None
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            STATE.with(|cell| {
                let borrow = cell.borrow();
                let Some(st) = borrow.as_ref() else { return };

                let bg = CreateSolidBrush(rgb(28, 28, 34));
                FillRect(hdc, &RECT { left: 0, top: 0, right: WIN_W, bottom: WIN_H }, bg);
                let _ = DeleteObject(bg);

                let hdr = CreateSolidBrush(rgb(22, 22, 26));
                FillRect(hdc, &RECT { left: 0, top: 0, right: WIN_W, bottom: 56 }, hdr);
                let _ = DeleteObject(hdr);

                let brd = CreateSolidBrush(rgb(75, 75, 86));
                FillRect(hdc, &RECT { left: 0, top: 0, right: WIN_W, bottom: 1 }, brd);
                FillRect(hdc, &RECT { left: 0, top: WIN_H - 1, right: WIN_W, bottom: WIN_H }, brd);
                FillRect(hdc, &RECT { left: 0, top: 0, right: 1, bottom: WIN_H }, brd);
                FillRect(hdc, &RECT { left: WIN_W - 1, top: 0, right: WIN_W, bottom: WIN_H }, brd);
                let _ = DeleteObject(brd);

                let f_title = make_font(20, true, false);
                let f_btn = make_font(15, false, true);
                let f_sub = make_font(14, false, false);
                SetBkMode(hdc, TRANSPARENT);

                let old_f = SelectObject(hdc, f_title);
                SetTextColor(hdc, rgb(245, 245, 250));
                let mut t = to_wide("Instalador de RustPowerToys");
                let _ = t.pop();
                let mut tr = RECT { left: 24, top: 10, right: 420, bottom: 48 };
                DrawTextW(hdc, &mut t, &mut tr, DRAW_TEXT_FORMAT((DT_LEFT | DT_VCENTER | DT_SINGLELINE).0));

                // Close button
                if st.hovered == Hit::CloseBtn {
                    let cb = CreateSolidBrush(rgb(196, 43, 43));
                    FillRect(hdc, &st.close_rect, cb);
                    let _ = DeleteObject(cb);
                }
                SelectObject(hdc, f_btn);
                let mut xw = to_wide("✕");
                let _ = xw.pop();
                let mut xrc = st.close_rect;
                DrawTextW(hdc, &mut xw, &mut xrc, DRAW_TEXT_FORMAT((DT_CENTER | DT_VCENTER | DT_SINGLELINE).0));

                // Info text
                SelectObject(hdc, f_sub);
                SetTextColor(hdc, rgb(210, 214, 224));
                let path_txt = format!("Carpeta: {}\\{}", install_dir().display(), "RustPowerToys.exe");
                let mut pw = to_wide(&path_txt);
                let _ = pw.pop();
                let mut prc = RECT { left: 24, top: 76, right: WIN_W - 24, bottom: 104 };
                DrawTextW(hdc, &mut pw, &mut prc, DRAW_TEXT_FORMAT((DT_LEFT | DT_VCENTER | DT_SINGLELINE).0));

                SetTextColor(hdc, rgb(140, 220, 165));
                let mut note = to_wide("✓ Actualización segura: conserva tu configuración existente.");
                let _ = note.pop();
                let mut nrc = RECT { left: 24, top: 110, right: WIN_W - 24, bottom: 138 };
                DrawTextW(hdc, &mut note, &mut nrc, DRAW_TEXT_FORMAT((DT_LEFT | DT_VCENTER | DT_SINGLELINE).0));

                // Autostart checkbox row
                let card = CreateSolidBrush(rgb(42, 42, 48));
                FillRect(hdc, &st.autostart_rect, card);
                let _ = DeleteObject(card);

                let chk_rc = RECT { left: 36, top: 164, right: 56, bottom: 184 };
                let chk_br = CreateSolidBrush(if st.autostart { rgb(0, 120, 212) } else { rgb(68, 68, 76) });
                FillRect(hdc, &chk_rc, chk_br);
                let _ = DeleteObject(chk_br);
                if st.autostart {
                    SetTextColor(hdc, rgb(255, 255, 255));
                    let mut cw = to_wide("✓");
                    let _ = cw.pop();
                    let mut crc = chk_rc;
                    DrawTextW(hdc, &mut cw, &mut crc, DRAW_TEXT_FORMAT((DT_CENTER | DT_VCENTER | DT_SINGLELINE).0));
                }

                SelectObject(hdc, f_btn);
                SetTextColor(hdc, rgb(245, 245, 250));
                let mut aw = to_wide("Iniciar con Windows automáticamente");
                let _ = aw.pop();
                let mut arc = RECT { left: 68, top: 152, right: WIN_W - 32, bottom: 196 };
                DrawTextW(hdc, &mut aw, &mut arc, DRAW_TEXT_FORMAT((DT_LEFT | DT_VCENTER | DT_SINGLELINE).0));

                // Status message
                SelectObject(hdc, f_sub);
                SetTextColor(hdc, if st.installed { rgb(115, 225, 145) } else { rgb(185, 190, 200) });
                let mut sw = to_wide(&st.status_msg);
                let _ = sw.pop();
                let mut src = RECT { left: 24, top: 214, right: WIN_W - 24, bottom: 246 };
                DrawTextW(hdc, &mut sw, &mut src, DRAW_TEXT_FORMAT((DT_LEFT | DT_VCENTER | DT_SINGLELINE).0));

                // Install / Close button
                let btn_col = if st.installed {
                    rgb(40, 165, 92)
                } else if st.hovered == Hit::InstallBtn {
                    rgb(22, 140, 235)
                } else {
                    rgb(0, 120, 212)
                };
                let ib = CreateSolidBrush(btn_col);
                FillRect(hdc, &st.install_rect, ib);
                let _ = DeleteObject(ib);
                SelectObject(hdc, f_btn);
                SetTextColor(hdc, rgb(255, 255, 255));
                let btn_txt = if st.installed { "Cerrar instalador" } else { "Instalar / Actualizar" };
                let mut bw = to_wide(btn_txt);
                let _ = bw.pop();
                let mut brc = st.install_rect;
                DrawTextW(hdc, &mut bw, &mut brc, DRAW_TEXT_FORMAT((DT_CENTER | DT_VCENTER | DT_SINGLELINE).0));

                SelectObject(hdc, old_f);
                let _ = DeleteObject(f_title);
                let _ = DeleteObject(f_btn);
                let _ = DeleteObject(f_sub);
            });
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let changed = STATE.with(|cell| {
                let mut b = cell.borrow_mut();
                let Some(st) = b.as_mut() else { return false };
                let h = hit_test(st, x, y);
                if st.hovered != h { st.hovered = h; true } else { false }
            });
            if changed {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let hit = STATE.with(|c| c.borrow().as_ref().map(|s| hit_test(s, x, y)).unwrap_or(Hit::None));
            if hit == Hit::None && y <= 56 {
                let _ = ReleaseCapture();
                SendMessageW(hwnd, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(0));
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut close_now = false;
            STATE.with(|cell| {
                let mut b = cell.borrow_mut();
                let Some(st) = b.as_mut() else { return };
                match hit_test(st, x, y) {
                    Hit::CloseBtn => close_now = true,
                    Hit::AutostartCheck => {
                        st.autostart = !st.autostart;
                    }
                    Hit::InstallBtn => {
                        if st.installed {
                            close_now = true;
                        } else {
                            match perform_install(st.autostart) {
                                Ok(_) => {
                                    st.installed = true;
                                    st.status_msg = "✓ Instalado y ejecutándose. Tu configuración fue conservada.".into();
                                }
                                Err(e) => {
                                    st.status_msg = e;
                                }
                            }
                        }
                    }
                    Hit::None => {}
                }
            });
            if close_now {
                let _ = DestroyWindow(hwnd);
            } else {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wparam.0 as u16 == VK_ESCAPE.0 {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn main() {
    if std::env::args().any(|a| a.eq_ignore_ascii_case("--uninstall")) {
        perform_uninstall();
        return;
    }

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let class_name = to_wide("RustPowerToys_Setup");
        let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            hCursor: cursor,
            lpszClassName: PCWSTR(class_name.as_ptr()),
            hIcon: HICON::default(),
            ..Default::default()
        };
        RegisterClassExW(&wc);

        let sw = GetSystemMetrics(SM_CXSCREEN);
        let sh = GetSystemMetrics(SM_CYSCREEN);
        let x = (sw - WIN_W) / 2;
        let y = (sh - WIN_H) / 2;

        let title = to_wide("Instalador de RustPowerToys");
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST,
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_POPUP,
            x, y, WIN_W, WIN_H,
            HWND::default(), HMENU::default(), None, None,
        ).unwrap_or_default();

        if hwnd.0.is_null() {
            return;
        }

        STATE.with(|c| {
            *c.borrow_mut() = Some(SetupState {
                hwnd,
                autostart: true,
                installed: false,
                status_msg: "Listo para instalar o actualizar.".into(),
                hovered: Hit::None,
                close_rect: RECT { left: WIN_W - 44, top: 10, right: WIN_W - 10, bottom: 42 },
                autostart_rect: RECT { left: 24, top: 152, right: WIN_W - 24, bottom: 196 },
                install_rect: RECT { left: WIN_W - 224, top: WIN_H - 64, right: WIN_W - 24, bottom: WIN_H - 22 },
            });
        });

        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
