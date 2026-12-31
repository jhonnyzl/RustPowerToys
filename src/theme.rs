//! Sistema de tema y paleta de acento de Windows (estilo RustyFiles).
//! Lee los 7 tonos oficiales desde `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Accent\AccentPalette`
//! y el modo oscuro/claro desde `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\AppsUseLightTheme`.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_VALUE_TYPE,
};

use crate::config::AppConfig;
use crate::win_utils::to_wide;

/// Azul Fluent predeterminado cuando no se puede leer el registro o cuando el acento de Windows está desactivado.
pub const DEFAULT_ACCENT: u32 = 0x0078D4;

/// 7 tonos de la paleta de Windows en formato 0xRRGGBB:
/// `[light3, light2, light1, base, dark1, dark2, dark3]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccentPalette {
    pub shades: [u32; 7],
}

impl AccentPalette {
    pub fn light3(&self) -> u32 {
        self.shades[0]
    }
    pub fn light2(&self) -> u32 {
        self.shades[1]
    }
    pub fn light1(&self) -> u32 {
        self.shades[2]
    }
    pub fn base(&self) -> u32 {
        self.shades[3]
    }
    pub fn dark1(&self) -> u32 {
        self.shades[4]
    }
    pub fn dark2(&self) -> u32 {
        self.shades[5]
    }
}

/// Modo de tema global: 0 = Sistema (Windows), 1 = Oscuro, 2 = Claro.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    System = 0,
    Dark = 1,
    Light = 2,
}

impl ThemeMode {
    pub fn from_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "dark" | "oscuro" => Self::Dark,
            "light" | "claro" => Self::Light,
            _ => Self::System,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "Tema: Sistema",
            Self::Dark => "Tema: Oscuro",
            Self::Light => "Tema: Claro",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::System => Self::Dark,
            Self::Dark => Self::Light,
            Self::Light => Self::System,
        }
    }

    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Dark,
            2 => Self::Light,
            _ => Self::System,
        }
    }
}

/// Colores calculados para renderizar cualquier superficie de RustPowerToys.
#[derive(Debug, Clone, Copy)]
pub struct ThemeColors {
    pub use_windows_accent: bool,
    pub bg: [u8; 3],
    pub header_bg: [u8; 3],
    pub surface: [u8; 3],
    pub surface_hover: [u8; 3],
    pub row_bg: [u8; 3],
    pub row_hover: [u8; 3],
    pub border: [u8; 3],
    pub divider: [u8; 3],
    pub text: [u8; 3],
    pub text_secondary: [u8; 3],
    pub text_muted: [u8; 3],
    /// Color principal de acento (light2 en oscuro, dark1 en claro, estilo Fluent/RustyFiles)
    pub accent: [u8; 3],
    pub accent_hover: [u8; 3],
    pub accent_border: [u8; 3],
    pub accent_text_on: [u8; 3],
    /// Cápsulas de teclas destino tintadas con el acento (como en PowerToys Keyboard Manager)
    pub accent_pill_bg: [u8; 3],
    pub accent_pill_border: [u8; 3],
    pub accent_pill_text: [u8; 3],
    /// Cápsulas neutras (tecla origen)
    pub keycap_bg: [u8; 3],
    pub keycap_border: [u8; 3],
    pub keycap_text: [u8; 3],
    /// Toggle switch OFF
    pub toggle_off_bg: [u8; 3],
    pub toggle_off_border: [u8; 3],
    pub toggle_knob_off: [u8; 3],
    pub toggle_knob_on: [u8; 3],
}

static USE_WIN_ACCENT: AtomicBool = AtomicBool::new(true);
static THEME_MODE: AtomicU8 = AtomicU8::new(0);

pub fn sync_from_config(cfg: &AppConfig) {
    USE_WIN_ACCENT.store(cfg.use_windows_accent, Ordering::Relaxed);
    THEME_MODE.store(ThemeMode::from_str(&cfg.theme_mode) as u8, Ordering::Relaxed);
    let _ = refresh_system_cache(true);
}

struct SystemCache {
    pal: Option<AccentPalette>,
    dark: bool,
    stamp: Option<Instant>,
}

static SYS_CACHE: Mutex<SystemCache> = Mutex::new(SystemCache {
    pal: None,
    dark: true,
    stamp: None,
});

/// Refresca la paleta y el tema del sistema desde el registro. Sin `force` solo
/// vuelve a leer si el caché tiene más de 2 segundos, para no leer el registro en cada repintado.
fn refresh_system_cache(force: bool) -> (Option<AccentPalette>, bool) {
    let mut c = SYS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let stale = c.stamp.map_or(true, |t| t.elapsed() > Duration::from_secs(2));
    if force || stale || c.stamp.is_none() {
        c.pal = read_system_palette();
        c.dark = read_apps_use_dark();
        c.stamp = Some(Instant::now());
    }
    (c.pal, c.dark)
}

pub fn set_use_windows_accent(enabled: bool) {
    USE_WIN_ACCENT.store(enabled, Ordering::Relaxed);
}

pub fn use_windows_accent() -> bool {
    USE_WIN_ACCENT.load(Ordering::Relaxed)
}

pub fn theme_mode() -> ThemeMode {
    ThemeMode::from_u8(THEME_MODE.load(Ordering::Relaxed))
}

pub fn rgb_from_u32(c: u32) -> [u8; 3] {
    [
        ((c >> 16) & 0xFF) as u8,
        ((c >> 8) & 0xFF) as u8,
        (c & 0xFF) as u8,
    ]
}

pub fn mix_u32(a: u32, b: u32, t: f32) -> u32 {
    let ch = |shift: u32| {
        let (x, y) = (((a >> shift) & 0xFF) as f32, ((b >> shift) & 0xFF) as f32);
        ((x + (y - x) * t).round().clamp(0.0, 255.0) as u32) << shift
    };
    ch(16) | ch(8) | ch(0)
}

pub fn mix_rgb(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    [
        (a[0] as f32 + (b[0] as f32 - a[0] as f32) * t)
            .round()
            .clamp(0.0, 255.0) as u8,
        (a[1] as f32 + (b[1] as f32 - a[1] as f32) * t)
            .round()
            .clamp(0.0, 255.0) as u8,
        (a[2] as f32 + (b[2] as f32 - a[2] as f32) * t)
            .round()
            .clamp(0.0, 255.0) as u8,
    ]
}

/// Calcula luminosidad perceptiva para elegir texto negro u oscuro/blanco legible sobre un color de acento.
fn contrast_text_for(rgb: [u8; 3]) -> [u8; 3] {
    let lum = 0.299 * rgb[0] as f32 + 0.587 * rgb[1] as f32 + 0.114 * rgb[2] as f32;
    if lum > 152.0 {
        [18, 18, 20]
    } else {
        [255, 255, 255]
    }
}

/// Construye los 7 tonos a partir de un único color base (idéntico a `rf_win::accent::from_color`).
pub fn from_color(base: u32) -> AccentPalette {
    let base = base & 0xFF_FFFF;
    AccentPalette {
        shades: [
            mix_u32(base, 0xFF_FFFF, 0.54),
            mix_u32(base, 0xFF_FFFF, 0.36),
            mix_u32(base, 0xFF_FFFF, 0.18),
            base,
            mix_u32(base, 0, 0.15),
            mix_u32(base, 0, 0.30),
            mix_u32(base, 0, 0.45),
        ],
    }
}

/// Parsea el valor binario `AccentPalette` de Windows (8 cuádruples RGBA; los primeros 7 son los tonos).
pub fn parse_palette(raw: &[u8]) -> Option<AccentPalette> {
    if raw.len() < 28 {
        return None;
    }
    let mut shades = [0u32; 7];
    for (i, s) in shades.iter_mut().enumerate() {
        let c = &raw[i * 4..i * 4 + 4];
        *s = ((c[0] as u32) << 16) | ((c[1] as u32) << 8) | (c[2] as u32);
    }
    Some(AccentPalette { shades })
}

/// Lee `AccentPalette` directamente desde el registro de Windows (`HKCU\...\Explorer\Accent`).
fn read_system_palette() -> Option<AccentPalette> {
    unsafe {
        let subkey = to_wide(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Accent");
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(subkey.as_ptr()), 0, KEY_READ, &mut hkey).is_err()
        {
            return None;
        }
        let val_name = to_wide("AccentPalette");
        let mut buf = [0u8; 64];
        let mut len = buf.len() as u32;
        let mut ty = REG_VALUE_TYPE(0);
        let ok = RegQueryValueExW(
            hkey,
            PCWSTR(val_name.as_ptr()),
            None,
            Some(&mut ty),
            Some(buf.as_mut_ptr()),
            Some(&mut len),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        if ok {
            parse_palette(&buf[..len as usize])
        } else {
            None
        }
    }
}

/// Lee `AppsUseLightTheme` de Windows (`0` = oscuro, `1` = claro).
fn read_apps_use_dark() -> bool {
    unsafe {
        let subkey = to_wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(subkey.as_ptr()), 0, KEY_READ, &mut hkey).is_err()
        {
            return true;
        }
        let val_name = to_wide("AppsUseLightTheme");
        let mut val: u32 = 0;
        let mut len = std::mem::size_of::<u32>() as u32;
        let mut ty = REG_VALUE_TYPE(0);
        let ok = RegQueryValueExW(
            hkey,
            PCWSTR(val_name.as_ptr()),
            None,
            Some(&mut ty),
            Some(&mut val as *mut u32 as *mut u8),
            Some(&mut len),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        if ok {
            val == 0
        } else {
            true
        }
    }
}

/// Paleta de acento del sistema con caché (no lee el registro en cada llamada).
pub fn system_palette() -> Option<AccentPalette> {
    refresh_system_cache(false).0
}

/// Indica si Windows usa tema oscuro para aplicaciones, con caché.
pub fn apps_use_dark() -> bool {
    refresh_system_cache(false).1
}

pub fn active_palette() -> AccentPalette {
    if use_windows_accent() {
        system_palette().unwrap_or_else(|| from_color(DEFAULT_ACCENT))
    } else {
        from_color(DEFAULT_ACCENT)
    }
}

/// Devuelve el color de acento principal actual `[R, G, B]` (respeta `use_windows_accent`).
pub fn accent_rgb() -> [u8; 3] {
    current().accent
}

/// Devuelve el acento a usar en controles que opcionalmente siguen a Windows (borde de AOT).
/// Respeta el interruptor global `use_windows_accent`: si está apagado, usa el acento por defecto.
pub fn windows_system_accent_rgb() -> [u8; 3] {
    if !use_windows_accent() {
        return accent_rgb();
    }
    let pal = system_palette().unwrap_or_else(|| from_color(DEFAULT_ACCENT));
    let is_dark = apps_use_dark();
    rgb_from_u32(if is_dark { pal.light2() } else { pal.dark1() })
}

/// Devuelve color de texto contrastante (oscuro o blanco) para cualquier RGB.
pub fn contrast_text(rgb: [u8; 3]) -> [u8; 3] {
    contrast_text_for(rgb)
}

/// Devuelve el tema completo actual calculado a partir de `theme_mode` + `use_windows_accent`.
pub fn current() -> ThemeColors {
    let mode = theme_mode();
    let is_dark = match mode {
        ThemeMode::System => apps_use_dark(),
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
    };
    let use_win = use_windows_accent();
    let pal = active_palette();

    if is_dark {
        let accent = if use_win {
            rgb_from_u32(pal.light2())
        } else {
            rgb_from_u32(DEFAULT_ACCENT)
        };
        let accent_hover = if use_win {
            rgb_from_u32(pal.light3())
        } else {
            [26, 142, 236]
        };
        let accent_base = rgb_from_u32(pal.base());
        let accent_border = if use_win {
            rgb_from_u32(pal.light1())
        } else {
            [80, 185, 255]
        };
        let bg = [30, 30, 32];
        let accent_pill_bg = mix_rgb([38, 34, 36], accent_base, 0.34);
        let accent_pill_border = mix_rgb([62, 58, 62], accent, 0.48);
        let accent_pill_text = mix_rgb([245, 240, 242], rgb_from_u32(pal.light3()), 0.55);

        ThemeColors {
            use_windows_accent: use_win,
            bg,
            header_bg: [25, 25, 27],
            surface: [40, 40, 43],
            surface_hover: [52, 52, 56],
            row_bg: [36, 36, 39],
            row_hover: [45, 45, 49],
            border: [68, 68, 74],
            divider: [50, 50, 55],
            text: [244, 244, 246],
            text_secondary: [186, 188, 196],
            text_muted: [142, 145, 154],
            accent,
            accent_hover,
            accent_border,
            accent_text_on: contrast_text_for(accent),
            accent_pill_bg,
            accent_pill_border,
            accent_pill_text,
            keycap_bg: [48, 48, 52],
            keycap_border: [74, 74, 80],
            keycap_text: [240, 240, 244],
            toggle_off_bg: [42, 42, 46],
            toggle_off_border: [130, 130, 138],
            toggle_knob_off: [195, 195, 202],
            toggle_knob_on: contrast_text_for(accent),
        }
    } else {
        let accent = if use_win {
            rgb_from_u32(pal.dark1())
        } else {
            rgb_from_u32(DEFAULT_ACCENT)
        };
        let accent_hover = if use_win {
            rgb_from_u32(pal.base())
        } else {
            [16, 110, 190]
        };
        let accent_base = rgb_from_u32(pal.base());
        let accent_border = rgb_from_u32(pal.dark2());
        let accent_pill_bg = mix_rgb([250, 250, 252], accent_base, 0.16);
        let accent_pill_border = mix_rgb([210, 210, 216], accent, 0.45);
        let accent_pill_text = rgb_from_u32(pal.dark2());

        ThemeColors {
            use_windows_accent: use_win,
            bg: [243, 243, 245],
            header_bg: [236, 237, 240],
            surface: [255, 255, 255],
            surface_hover: [238, 240, 244],
            row_bg: [250, 250, 252],
            row_hover: [240, 242, 246],
            border: [208, 210, 216],
            divider: [224, 226, 232],
            text: [24, 24, 28],
            text_secondary: [86, 90, 98],
            text_muted: [122, 126, 134],
            accent,
            accent_hover,
            accent_border,
            accent_text_on: contrast_text_for(accent),
            accent_pill_bg,
            accent_pill_border,
            accent_pill_text,
            keycap_bg: [236, 238, 242],
            keycap_border: [198, 200, 208],
            keycap_text: [30, 32, 36],
            toggle_off_bg: [236, 238, 242],
            toggle_off_border: [130, 134, 142],
            toggle_knob_off: [92, 96, 104],
            toggle_knob_on: contrast_text_for(accent),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_palette_shades() {
        let raw = [
            0xF0, 0xC0, 0xF4, 0, 0xDB, 0x9E, 0xE5, 0, 0xB7, 0x63, 0xCB, 0, 0xA9, 0x4D, 0xC1, 0,
            0x8E, 0x3A, 0xA7, 0, 0x69, 0x27, 0x82, 0, 0x40, 0x0E, 0x59, 0, 0x88, 0x17, 0x98, 0,
        ];
        let p = parse_palette(&raw).unwrap();
        assert_eq!(p.light2(), 0xDB9EE5);
        assert_eq!(p.base(), 0xA94DC1);
        assert_eq!(p.dark1(), 0x8E3AA7);
        assert!(parse_palette(&raw[..20]).is_none());
    }

    #[test]
    fn test_from_color_ordering() {
        let p = from_color(0xE06C75);
        assert_eq!(p.base(), 0xE06C75);
        let l = |c: u32| ((c >> 16) & 0xFF) + ((c >> 8) & 0xFF) + (c & 0xFF);
        for w in p.shades.windows(2) {
            assert!(l(w[0]) >= l(w[1]));
        }
    }
}
