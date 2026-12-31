use std::cell::RefCell;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{DeleteObject, DT_CENTER, DT_LEFT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, VK_ESCAPE};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, PostMessageW, SendMessageW,
    SetForegroundWindow, ShowWindow, HMENU, HTCAPTION, IDC_ARROW, SW_SHOW, WM_APP, WM_DESTROY,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCLBUTTONDOWN, WS_EX_LAYERED,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::win_utils::{
    create_ui_font, primary_monitor_work_rect, register_window_class, to_wide, AlphaSurface,
};

pub const WM_UPDATE_CHECK_DONE: u32 = WM_APP + 80;
pub const WM_UPDATE_EXIT_APP: u32 = WM_APP + 81;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/jhonnyzl/RustPowerToys/releases/latest";
const RELEASES_PAGE_URL: &str = "https://github.com/jhonnyzl/RustPowerToys/releases";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const DLG_W: i32 = 460;
const DLG_H: i32 = 280;

#[derive(Debug, Clone)]
pub struct ReleaseInfo {
    pub version: String,
    pub tag_name: String,
    pub html_url: String,
    pub setup_url: Option<String>,
    pub notes_preview: String,
}

#[derive(Debug, Clone)]
enum CheckOutcome {
    UpToDate(String),
    UpdateAvailable(ReleaseInfo),
    Failed(String),
}

static LAST_CHECK: OnceLock<Mutex<Option<CheckOutcome>>> = OnceLock::new();
static LATEST_AVAILABLE: OnceLock<Mutex<Option<ReleaseInfo>>> = OnceLock::new();

fn last_check_slot() -> &'static Mutex<Option<CheckOutcome>> {
    LAST_CHECK.get_or_init(|| Mutex::new(None))
}

fn latest_slot() -> &'static Mutex<Option<ReleaseInfo>> {
    LATEST_AVAILABLE.get_or_init(|| Mutex::new(None))
}

pub fn available_version() -> Option<String> {
    latest_slot()
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|r| r.tag_name.clone()))
}

pub fn parse_semver(tag: &str) -> Option<(u32, u32, u32)> {
    let trimmed = tag.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_semver(current), parse_semver(latest)) {
        (Some(c), Some(l)) => l > c,
        _ => false,
    }
}

fn parse_release_json(body: &str) -> Result<ReleaseInfo, String> {
    let v: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("Respuesta JSON inválida: {e}"))?;
    let tag_name = v
        .get("tag_name")
        .and_then(|x| x.as_str())
        .ok_or_else(|| "El release no contiene tag_name".to_string())?
        .to_string();
    let html_url = v
        .get("html_url")
        .and_then(|x| x.as_str())
        .unwrap_or(RELEASES_PAGE_URL)
        .to_string();
    let notes_raw = v.get("body").and_then(|x| x.as_str()).unwrap_or("");
    let notes_preview = notes_raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .take(3)
        .collect::<Vec<_>>()
        .join("\n");
    let setup_url = v
        .get("assets")
        .and_then(|a| a.as_array())
        .and_then(|arr| {
            arr.iter().find_map(|item| {
                let name = item.get("name").and_then(|n| n.as_str())?;
                if name.eq_ignore_ascii_case("RustPowerToys-setup.exe")
                    || name.eq_ignore_ascii_case("rust-powertoys-setup.exe")
                {
                    item.get("browser_download_url")
                        .and_then(|u| u.as_str())
                        .map(|s| s.to_string())
                } else {
                    None
                }
            })
        });
    let version = tag_name.trim_start_matches(['v', 'V']).to_string();
    Ok(ReleaseInfo {
        version,
        tag_name,
        html_url,
        setup_url,
        notes_preview,
    })
}

fn fetch_latest_release() -> CheckOutcome {
    let output = Command::new("curl.exe")
        .args([
            "-fsSL",
            "-H",
            "User-Agent: RustPowerToys",
            "-H",
            "Accept: application/vnd.github+json",
            "--max-time",
            "8",
            LATEST_RELEASE_API,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    let out = match output {
        Ok(o) => o,
        Err(e) => return CheckOutcome::Failed(format!("No se pudo ejecutar curl.exe: {e}")),
    };
    if !out.status.success() {
        return CheckOutcome::Failed(
            "No se pudo conectar con GitHub. Revisa tu conexión a internet.".to_string(),
        );
    }
    let text = String::from_utf8_lossy(&out.stdout);
    match parse_release_json(&text) {
        Ok(info) => {
            if is_newer_version(CURRENT_VERSION, &info.tag_name) {
                if let Ok(mut g) = latest_slot().lock() {
                    *g = Some(info.clone());
                }
                CheckOutcome::UpdateAvailable(info)
            } else {
                if let Ok(mut g) = latest_slot().lock() {
                    *g = None;
                }
                CheckOutcome::UpToDate(info.tag_name)
            }
        }
        Err(e) => CheckOutcome::Failed(e),
    }
}

pub fn check_for_updates_async(main_hwnd: HWND, silent: bool) {
    let hwnd_raw = main_hwnd.0 as isize;
    std::thread::spawn(move || {
        let outcome = fetch_latest_release();
        if let Ok(mut g) = last_check_slot().lock() {
            *g = Some(outcome);
        }
        let target = HWND(hwnd_raw as *mut core::ffi::c_void);
        unsafe {
            let _ = PostMessageW(
                target,
                WM_UPDATE_CHECK_DONE,
                WPARAM(if silent { 1 } else { 0 }),
                LPARAM(0),
            );
        }
    });
}

fn open_url(url: &str) {
    let wide_open = to_wide("open");
    let wide_url = to_wide(url);
    unsafe {
        let _ = ShellExecuteW(
            HWND::default(),
            PCWSTR(wide_open.as_ptr()),
            PCWSTR(wide_url.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOW,
        );
    }
}

fn download_and_run_installer(main_hwnd: HWND, info: &ReleaseInfo) -> Result<(), String> {
    let Some(url) = &info.setup_url else {
        open_url(&info.html_url);
        return Ok(());
    };
    let dest = std::env::temp_dir().join("RustPowerToys-setup.exe");
    let dest_str = dest.to_string_lossy().to_string();
    let status = Command::new("curl.exe")
        .args(["-fsSL", "--max-time", "60", "-o", &dest_str, url])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|e| format!("Error iniciando descarga: {e}"))?;
    if !status.success() {
        return Err("No se pudo descargar el instalador.".to_string());
    }
    Command::new(&dest)
        .spawn()
        .map_err(|e| format!("No se pudo abrir el instalador: {e}"))?;
    unsafe {
        let _ = PostMessageW(main_hwnd, WM_UPDATE_EXIT_APP, WPARAM(0), LPARAM(0));
    }
    Ok(())
}

// ============================================================================
// Dark Fluent Update Dialog
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DlgHit {
    None,
    Close,
    Primary,
    Secondary,
}

struct UpdateDlgState {
    hwnd: HWND,
    main_hwnd: HWND,
    win_x: i32,
    win_y: i32,
    outcome: CheckOutcome,
    status_override: Option<String>,
    hovered: DlgHit,
    pressed: DlgHit,
    downloading: bool,
    close_rect: RECT,
    primary_rect: RECT,
    secondary_rect: RECT,
}

thread_local! {
    static UPDATE_DLG: RefCell<Option<UpdateDlgState>> = const { RefCell::new(None) };
}

pub fn handle_update_check_done(main_hwnd: HWND, silent: bool) {
    let outcome = last_check_slot()
        .lock()
        .ok()
        .and_then(|mut g| g.take());
    let Some(outcome) = outcome else { return };

    match &outcome {
        CheckOutcome::UpdateAvailable(_) => {
            show_update_dialog(main_hwnd, outcome);
        }
        CheckOutcome::UpToDate(_) | CheckOutcome::Failed(_) => {
            if !silent {
                show_update_dialog(main_hwnd, outcome);
            }
        }
    }
}

pub fn shutdown_update_dialog() {
    UPDATE_DLG.with(|c| {
        if let Some(st) = c.borrow_mut().take() {
            unsafe {
                let _ = DestroyWindow(st.hwnd);
            }
        }
    });
}

fn show_update_dialog(main_hwnd: HWND, outcome: CheckOutcome) {
    shutdown_update_dialog();

    let class_name = "RustPowerToys_UpdaterDialog";
    let _ = register_window_class(class_name, Some(dlg_wnd_proc), IDC_ARROW);

    let mon = primary_monitor_work_rect();
    let win_x = mon.left + ((mon.right - mon.left) - DLG_W) / 2;
    let win_y = mon.top + ((mon.bottom - mon.top) - DLG_H) / 2;

    let wide_class = to_wide(class_name);
    let wide_title = to_wide("Actualizaciones — RustPowerToys");
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            PCWSTR(wide_class.as_ptr()),
            PCWSTR(wide_title.as_ptr()),
            WS_POPUP,
            win_x,
            win_y,
            DLG_W,
            DLG_H,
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

    UPDATE_DLG.with(|c| {
        *c.borrow_mut() = Some(UpdateDlgState {
            hwnd,
            main_hwnd,
            win_x,
            win_y,
            outcome,
            status_override: None,
            hovered: DlgHit::None,
            pressed: DlgHit::None,
            downloading: false,
            close_rect: RECT { left: DLG_W - 42, top: 10, right: DLG_W - 10, bottom: 38 },
            primary_rect: RECT { left: DLG_W - 196, top: DLG_H - 56, right: DLG_W - 22, bottom: DLG_H - 18 },
            secondary_rect: RECT { left: DLG_W - 332, top: DLG_H - 56, right: DLG_W - 206, bottom: DLG_H - 18 },
        });
    });

    render_update_dialog();
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

fn render_update_dialog() {
    UPDATE_DLG.with(|c| {
        let b = c.borrow();
        let Some(st) = b.as_ref() else { return };
        let Some(mut surf) = AlphaSurface::new(DLG_W, DLG_H) else { return };

        let th = crate::theme::current();
        surf.clear(0);
        surf.fill_rounded_rect(0, 0, DLG_W, DLG_H, 12, 248, th.bg[0], th.bg[1], th.bg[2]);
        surf.draw_rounded_rect_outline(0, 0, DLG_W, DLG_H, 12, 185, th.border[0], th.border[1], th.border[2]);

        let f_title = create_ui_font(16, true, false);
        let f_body = create_ui_font(14, false, false);
        let f_btn = create_ui_font(14, true, false);
        let f_sub = create_ui_font(13, false, false);

        let (accent_r, accent_g, accent_b) = match &st.outcome {
            CheckOutcome::UpdateAvailable(_) => (40u8, 180u8, 99u8),
            CheckOutcome::UpToDate(_) => (0u8, 145u8, 255u8),
            CheckOutcome::Failed(_) => (220u8, 76u8, 76u8),
        };
        surf.fill_rounded_rect(18, 16, 12, 12, 3, 255, accent_r, accent_g, accent_b);
        surf.draw_text("Actualizaciones de RustPowerToys", 38, 10, 360, 26, f_title, th.text[0], th.text[1], th.text[2], (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);

        if st.hovered == DlgHit::Close {
            surf.fill_rounded_rect(st.close_rect.left, st.close_rect.top, 32, 28, 6, 255, 196, 43, 43);
        }
        surf.draw_text("✕", st.close_rect.left, st.close_rect.top, 32, 28, f_sub, 240, 240, 245, (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);

        let (headline, detail, primary_lbl, show_secondary, secondary_lbl) = match &st.outcome {
            CheckOutcome::UpdateAvailable(info) => (
                format!("¡Nueva versión disponible: {}!", info.tag_name),
                if let Some(ov) = &st.status_override {
                    ov.clone()
                } else {
                    format!(
                        "Versión actual: v{}  →  Nueva: v{}\n\n{}",
                        CURRENT_VERSION,
                        info.version,
                        if info.notes_preview.is_empty() {
                            "El instalador actualizará la app conservando tus configuraciones."
                        } else {
                            &info.notes_preview
                        }
                    )
                },
                if st.downloading { "Descargando..." } else { "Actualizar ahora" },
                true,
                "Más tarde",
            ),
            CheckOutcome::UpToDate(tag) => (
                "Ya tienes la última versión".to_string(),
                format!("Versión instalada: v{}\nÚltima publicación en GitHub: {}", CURRENT_VERSION, tag),
                "Cerrar",
                true,
                "Ver GitHub",
            ),
            CheckOutcome::Failed(err) => (
                "No se pudo comprobar actualizaciones".to_string(),
                err.clone(),
                "Cerrar",
                true,
                "Ver GitHub",
            ),
        };

        surf.draw_text(&headline, 24, 54, DLG_W - 48, 28, f_title, th.text[0], th.text[1], th.text[2], (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);
        surf.fill_rounded_rect(22, 92, DLG_W - 44, 112, 8, 255, th.row_bg[0], th.row_bg[1], th.row_bg[2]);
        surf.draw_text(&detail, 34, 102, DLG_W - 68, 92, f_body, th.text_secondary[0], th.text_secondary[1], th.text_secondary[2], (DT_LEFT | DT_WORDBREAK).0);

        if show_secondary {
            let sr = st.secondary_rect;
            let sh = st.hovered == DlgHit::Secondary;
            let sbg = if sh { th.surface_hover } else { th.surface };
            surf.fill_rounded_rect(sr.left, sr.top, sr.right - sr.left, sr.bottom - sr.top, 7, 255, sbg[0], sbg[1], sbg[2]);
            surf.draw_text(secondary_lbl, sr.left, sr.top, sr.right - sr.left, sr.bottom - sr.top, f_btn, th.text[0], th.text[1], th.text[2], (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);
        }

        let pr = st.primary_rect;
        let ph = st.hovered == DlgHit::Primary;
        let ac = crate::theme::current();
        let (pr_r, pr_g, pr_b) = match &st.outcome {
            CheckOutcome::UpdateAvailable(_) => {
                if ph { (52, 200, 114) } else { (34, 158, 86) }
            }
            _ => {
                if ph { (ac.accent_hover[0], ac.accent_hover[1], ac.accent_hover[2]) } else { (ac.accent[0], ac.accent[1], ac.accent[2]) }
            }
        };
        let pr_fg = if matches!(&st.outcome, CheckOutcome::UpdateAvailable(_)) {
            [255, 255, 255]
        } else {
            ac.accent_text_on
        };
        surf.fill_rounded_rect(pr.left, pr.top, pr.right - pr.left, pr.bottom - pr.top, 7, 255, pr_r, pr_g, pr_b);
        surf.draw_text(primary_lbl, pr.left, pr.top, pr.right - pr.left, pr.bottom - pr.top, f_btn, pr_fg[0], pr_fg[1], pr_fg[2], (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);

        unsafe {
            let _ = DeleteObject(f_title);
            let _ = DeleteObject(f_body);
            let _ = DeleteObject(f_btn);
            let _ = DeleteObject(f_sub);
        }
        surf.present(st.hwnd, st.win_x, st.win_y);
    });
}

fn hit_dlg(st: &UpdateDlgState, x: i32, y: i32) -> DlgHit {
    let in_rc = |r: &RECT| x >= r.left && x <= r.right && y >= r.top && y <= r.bottom;
    if in_rc(&st.close_rect) {
        DlgHit::Close
    } else if in_rc(&st.primary_rect) {
        DlgHit::Primary
    } else if in_rc(&st.secondary_rect) {
        DlgHit::Secondary
    } else {
        DlgHit::None
    }
}

unsafe extern "system" fn dlg_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let changed = UPDATE_DLG.with(|c| {
                let mut b = c.borrow_mut();
                let Some(st) = b.as_mut() else { return false };
                let h = hit_dlg(st, x, y);
                if st.hovered != h {
                    st.hovered = h;
                    true
                } else {
                    false
                }
            });
            if changed {
                render_update_dialog();
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let h = UPDATE_DLG.with(|c| {
                let mut b = c.borrow_mut();
                let Some(st) = b.as_mut() else { return DlgHit::None };
                let hit = hit_dlg(st, x, y);
                st.pressed = hit;
                hit
            });
            if h == DlgHit::None && y <= 40 {
                let _ = ReleaseCapture();
                SendMessageW(hwnd, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(0));
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let action = UPDATE_DLG.with(|c| {
                let mut b = c.borrow_mut();
                let st = b.as_mut()?;
                let hit = hit_dlg(st, x, y);
                let prev = st.pressed;
                st.pressed = DlgHit::None;
                if hit != prev {
                    return None;
                }
                match hit {
                    DlgHit::Close => Some((0u8, st.main_hwnd, None)),
                    DlgHit::Secondary => match &st.outcome {
                        CheckOutcome::UpdateAvailable(_) => Some((0u8, st.main_hwnd, None)),
                        _ => Some((2u8, st.main_hwnd, None)),
                    },
                    DlgHit::Primary => match &st.outcome {
                        CheckOutcome::UpdateAvailable(info) if !st.downloading => {
                            st.downloading = true;
                            st.status_override = Some("Descargando instalador desde GitHub...".to_string());
                            Some((1u8, st.main_hwnd, Some(info.clone())))
                        }
                        _ => Some((0u8, st.main_hwnd, None)),
                    },
                    DlgHit::None => None,
                }
            });
            if let Some((act, main_hwnd, maybe_info)) = action {
                match act {
                    0 => shutdown_update_dialog(),
                    2 => {
                        open_url(RELEASES_PAGE_URL);
                        shutdown_update_dialog();
                    }
                    1 => {
                        render_update_dialog();
                        if let Some(info) = maybe_info {
                            if let Err(err) = download_and_run_installer(main_hwnd, &info) {
                                UPDATE_DLG.with(|c| {
                                    if let Some(st) = c.borrow_mut().as_mut() {
                                        st.downloading = false;
                                        st.status_override = Some(err);
                                    }
                                });
                                render_update_dialog();
                            }
                        }
                    }
                    _ => {}
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wparam.0 as u16 == VK_ESCAPE.0 {
                shutdown_update_dialog();
            }
            LRESULT(0)
        }
        WM_DESTROY => LRESULT(0),
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_semver_comparison() {
        assert_eq!(parse_semver("v0.1.0"), Some((0, 1, 0)));
        assert_eq!(parse_semver("V1.2.3"), Some((1, 2, 3)));
        assert!(is_newer_version("0.1.0", "v0.1.1"));
        assert!(is_newer_version("0.1.0", "v0.2.0"));
        assert!(is_newer_version("0.1.0", "v1.0.0"));
        assert!(!is_newer_version("0.1.0", "v0.1.0"));
        assert!(!is_newer_version("0.2.0", "v0.1.9"));
    }

    #[test]
    fn test_parse_release_json_finds_setup_asset() {
        let sample = r##"{
            "tag_name": "v0.2.0",
            "html_url": "https://github.com/jhonnyzl/RustPowerToys/releases/tag/v0.2.0",
            "body": "# Title\n- Nueva funcion\n- Mejoras",
            "assets": [
                {
                    "name": "rust-powertoys-setup.exe",
                    "browser_download_url": "https://github.com/jhonnyzl/RustPowerToys/releases/download/v0.2.0/rust-powertoys-setup.exe"
                }
            ]
        }"##;
        let info = parse_release_json(sample).unwrap();
        assert_eq!(info.version, "0.2.0");
        assert!(info.setup_url.as_deref().unwrap().ends_with("rust-powertoys-setup.exe"));
        assert!(info.notes_preview.contains("Nueva funcion"));
    }
}
