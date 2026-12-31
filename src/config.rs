use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ZoneNorm {
    /// Normalized coordinates [0.0, 1.0] relative to monitor work area
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub is_floating: bool,
}

impl Default for ZoneNorm {
    fn default() -> Self {
        Self { left: 0.0, top: 0.0, right: 1.0, bottom: 1.0, is_floating: false }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum LayoutPreset {
    None,
    Columns3,
    Rows2,
    Grid2x2,
    PriorityGrid,
    LeftPlus2Right,
    Custom,
}

fn default_true() -> bool {
    true
}

fn default_theme_mode() -> String {
    "system".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct KeyRemap {
    pub from_vk: u16,
    pub to_vk: u16,
    /// Modificadores opcionales al mapear una tecla individual a un atajo (1=Alt, 2=Ctrl, 4=Shift, 8=Win)
    pub to_mods: u32,
    /// Si es true, desactiva la tecla completamente (evento nulo)
    pub disabled: bool,
    /// Texto Unicode arbitrario opcional a enviar con KEYEVENTF_UNICODE
    pub to_text: Option<String>,
    /// Si es false, la regla permanece guardada pero inactiva (toggle individual estilo PowerToys)
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl Default for KeyRemap {
    fn default() -> Self {
        Self {
            from_vk: 0,
            to_vk: 0,
            to_mods: 0,
            disabled: false,
            to_text: None,
            enabled: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MacroStep {
    pub mods: u32, // 1=Alt, 2=Ctrl, 4=Shift, 8=Win
    pub vk: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct MacroBinding {
    pub trigger_mods: u32,
    pub trigger_vk: u16,
    /// Segundo paso opcional para acordes (chords), p. ej. Ctrl+K seguido de Ctrl+C
    pub chord_mods: u32,
    pub chord_vk: u16,
    /// Nombre del proceso ejecutable opcional (p. ej. "notepad.exe", sin distinguir mayúsculas)
    pub target_app: Option<String>,
    pub steps: Vec<MacroStep>,
    /// Texto Unicode arbitrario opcional a enviar con KEYEVENTF_UNICODE
    pub output_text: Option<String>,
    /// Si es false, la regla permanece guardada pero inactiva (toggle individual estilo PowerToys)
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl Default for MacroBinding {
    fn default() -> Self {
        Self {
            trigger_mods: 0,
            trigger_vk: 0,
            chord_mods: 0,
            chord_vk: 0,
            target_app: None,
            steps: Vec::new(),
            output_text: None,
            enabled: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MonitorZoneConfig {
    pub active_preset: LayoutPreset,
    pub zone_spacing: i32,
    pub dock_margin_bottom: i32,
    pub custom_zones: Vec<ZoneNorm>,
}

impl Default for MonitorZoneConfig {
    fn default() -> Self {
        Self {
            active_preset: LayoutPreset::PriorityGrid,
            zone_spacing: 12,
            dock_margin_bottom: 0,
            custom_zones: preset_zones(&LayoutPreset::PriorityGrid),
        }
    }
}

impl MonitorZoneConfig {
    pub fn active_zones(&self) -> Vec<ZoneNorm> {
        match self.active_preset {
            LayoutPreset::None => Vec::new(),
            LayoutPreset::Custom => self.custom_zones.clone(),
            _ => preset_zones(&self.active_preset),
        }
    }

    pub fn effective_work(&self, work: windows::Win32::Foundation::RECT) -> windows::Win32::Foundation::RECT {
        let mut r = work;
        r.bottom = (r.bottom - self.dock_margin_bottom.max(0)).max(r.top + 120);
        r
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CapsLockConfig {
    pub enabled: bool,
    pub fade_enabled: bool,
    pub notify_caps: bool,
    pub notify_num: bool,
    pub notify_scroll: bool,
    pub duration_ms: u32,
    pub opacity: u8,
    pub border_thickness: i32,
    pub osd_width: i32,
    pub osd_height: i32,
    pub font_size: i32,
    pub position: u8, // 0..=8 (3x3 grid; 3 = Left-Center)
    pub bg_on: [u8; 3],
    pub bg_off: [u8; 3],
    pub text_on: [u8; 3],
    pub text_off: [u8; 3],
    pub border_on: [u8; 3],
    pub border_off: [u8; 3],
    pub text_caps_on: String,
    pub text_caps_off: String,
    pub text_num_on: String,
    pub text_num_off: String,
    pub text_scroll_on: String,
    pub text_scroll_off: String,
    pub persist_caps_on: bool,
    pub persist_caps_off: bool,
    pub persist_num_on: bool,
    pub persist_num_off: bool,
    pub persist_scroll_on: bool,
    pub persist_scroll_off: bool,
}

impl Default for CapsLockConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            fade_enabled: true,
            notify_caps: true,
            notify_num: false,
            notify_scroll: false,
            duration_ms: 500,
            opacity: 90,
            border_thickness: 4,
            osd_width: 286,
            osd_height: 64,
            font_size: 20,
            position: 3, // Left-Center like user's screenshot
            bg_on: [33, 138, 33],
            bg_off: [56, 56, 58],
            text_on: [255, 255, 255],
            text_off: [255, 255, 255],
            border_on: [56, 120, 34],
            border_off: [168, 50, 70],
            text_caps_on: "Mayúsculas activado".to_string(),
            text_caps_off: "Mayúsculas desactivado".to_string(),
            text_num_on: "Números activado".to_string(),
            text_num_off: "Números desactivado".to_string(),
            text_scroll_on: "Bloq. Despl activado".to_string(),
            text_scroll_off: "Bloq. Despl desactivado".to_string(),
            persist_caps_on: false,
            persist_caps_off: false,
            persist_num_on: false,
            persist_num_off: false,
            persist_scroll_on: false,
            persist_scroll_off: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub active_preset: LayoutPreset,
    pub zone_spacing: i32,
    pub custom_zones: Vec<ZoneNorm>,
    pub monitor_configs: HashMap<String, MonitorZoneConfig>,
    /// Zona asignada por aplicación (clave: ruta del ejecutable en minúsculas) para restaurarla al iniciar
    #[serde(default)]
    pub zone_assignments: HashMap<String, ZoneNorm>,
    pub color_history: Vec<[u8; 3]>,
    pub keyboard_manager_enabled: bool,
    pub key_remaps: Vec<KeyRemap>,
    pub key_macros: Vec<MacroBinding>,
    pub aot_show_border: bool,
    #[serde(default = "default_true")]
    pub aot_use_accent: bool,
    pub aot_border_color: [u8; 3],
    pub aot_border_thickness: i32,
    pub aot_border_opacity: u8, // 20..=100 (%)
    pub aot_hotkey_mods: u32,   // bitmask: 1=Alt, 2=Ctrl, 4=Shift, 8=Win
    pub aot_hotkey_vk: u16,
    pub quick_access_order: Vec<String>,
    pub fancyzones_drag_mods: u32, // bitmask: 1=Alt, 2=Ctrl, 4=Shift, 8=Win, 0=Always
    pub fancyzones_max_hover: bool,
    pub start_with_windows: bool,
    #[serde(default = "default_true")]
    pub use_windows_accent: bool,
    #[serde(default = "default_theme_mode")]
    pub theme_mode: String,
    pub caps_indicator: CapsLockConfig,
}

pub fn default_quick_access_order() -> Vec<String> {
    vec![
        "color_picker".to_string(),
        "fancyzones".to_string(),
        "screen_ruler".to_string(),
        "always_on_top".to_string(),
        "keyboard_manager".to_string(),
        "caps_indicator".to_string(),
    ]
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            active_preset: LayoutPreset::PriorityGrid,
            zone_spacing: 12,
            custom_zones: preset_zones(&LayoutPreset::PriorityGrid),
            monitor_configs: HashMap::new(),
            zone_assignments: HashMap::new(),
            color_history: vec![
                [0, 120, 212],
                [40, 167, 69],
                [255, 193, 7],
                [220, 53, 69],
                [111, 66, 193],
            ],
            keyboard_manager_enabled: true,
            key_remaps: Vec::new(),
            key_macros: Vec::new(),
            aot_show_border: true,
            aot_use_accent: true,
            aot_border_color: [0, 145, 255],
            aot_border_thickness: 3,
            aot_border_opacity: 100,
            aot_hotkey_mods: 2 | 4, // Ctrl + Shift
            aot_hotkey_vk: b'T' as u16,
            quick_access_order: default_quick_access_order(),
            fancyzones_drag_mods: 4, // Shift
            fancyzones_max_hover: true,
            start_with_windows: true,
            use_windows_accent: true,
            theme_mode: default_theme_mode(),
            caps_indicator: CapsLockConfig::default(),
        }
    }
}

pub fn preset_zones(preset: &LayoutPreset) -> Vec<ZoneNorm> {
    match preset {
        LayoutPreset::None => Vec::new(),
        LayoutPreset::Columns3 => vec![
            ZoneNorm { left: 0.0, top: 0.0, right: 1.0 / 3.0, bottom: 1.0, is_floating: false },
            ZoneNorm { left: 1.0 / 3.0, top: 0.0, right: 2.0 / 3.0, bottom: 1.0, is_floating: false },
            ZoneNorm { left: 2.0 / 3.0, top: 0.0, right: 1.0, bottom: 1.0, is_floating: false },
        ],
        LayoutPreset::Rows2 => vec![
            ZoneNorm { left: 0.0, top: 0.0, right: 1.0, bottom: 0.5, is_floating: false },
            ZoneNorm { left: 0.0, top: 0.5, right: 1.0, bottom: 1.0, is_floating: false },
        ],
        LayoutPreset::Grid2x2 => vec![
            ZoneNorm { left: 0.0, top: 0.0, right: 0.5, bottom: 0.5, is_floating: false },
            ZoneNorm { left: 0.5, top: 0.0, right: 1.0, bottom: 0.5, is_floating: false },
            ZoneNorm { left: 0.0, top: 0.5, right: 0.5, bottom: 1.0, is_floating: false },
            ZoneNorm { left: 0.5, top: 0.5, right: 1.0, bottom: 1.0, is_floating: false },
        ],
        LayoutPreset::PriorityGrid => vec![
            ZoneNorm { left: 0.0, top: 0.0, right: 0.25, bottom: 1.0, is_floating: false },
            ZoneNorm { left: 0.25, top: 0.0, right: 0.75, bottom: 1.0, is_floating: false },
            ZoneNorm { left: 0.75, top: 0.0, right: 1.0, bottom: 1.0, is_floating: false },
        ],
        LayoutPreset::LeftPlus2Right => vec![
            ZoneNorm { left: 0.0, top: 0.0, right: 0.55, bottom: 1.0, is_floating: false },
            ZoneNorm { left: 0.55, top: 0.0, right: 1.0, bottom: 0.5, is_floating: false },
            ZoneNorm { left: 0.55, top: 0.5, right: 1.0, bottom: 1.0, is_floating: false },
        ],
        LayoutPreset::Custom => vec![
            ZoneNorm { left: 0.0, top: 0.0, right: 0.5, bottom: 1.0, is_floating: false },
            ZoneNorm { left: 0.5, top: 0.0, right: 1.0, bottom: 1.0, is_floating: false },
        ],
    }
}

impl AppConfig {
    pub fn config_for_monitor(&self, key: &str) -> MonitorZoneConfig {
        if let Some(mc) = self.monitor_configs.get(key) {
            mc.clone()
        } else {
            MonitorZoneConfig {
                active_preset: self.active_preset.clone(),
                zone_spacing: self.zone_spacing,
                dock_margin_bottom: 0,
                custom_zones: self.custom_zones.clone(),
            }
        }
    }

    pub fn set_monitor_config(&mut self, key: String, mc: MonitorZoneConfig) {
        self.monitor_configs.insert(key, mc);
    }

    pub fn push_color(&mut self, rgb: [u8; 3]) {
        self.color_history.retain(|&c| c != rgb);
        self.color_history.insert(0, rgb);
        self.color_history.truncate(12);
    }

    fn config_path() -> Option<PathBuf> {
        std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("RustPowerToys").join("config.json"))
    }

    pub fn load() -> Self {
        if let Some(path) = Self::config_path() {
            if let Ok(data) = fs::read_to_string(&path) {
                if let Ok(cfg) = serde_json::from_str::<AppConfig>(&data) {
                    return cfg;
                }
            }
        }
        Self::default()
    }

    pub fn save(&self) {
        if let Some(path) = Self::config_path() {
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if let Ok(json) = serde_json::to_string_pretty(self) {
                let _ = fs::write(path, json);
            }
        }
    }
}
