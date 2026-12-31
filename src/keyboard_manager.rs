use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    DeleteObject, DT_CENTER, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER,
};
use windows::Win32::System::Threading::{
    GetCurrentThreadId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyNameTextW, MapVirtualKeyW, ReleaseCapture, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD,
    KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
    MAPVK_VK_TO_VSC, VIRTUAL_KEY, VK_APPS, VK_CANCEL, VK_CAPITAL, VK_CONTROL, VK_DELETE, VK_DIVIDE,
    VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_INSERT, VK_LCONTROL, VK_LEFT, VK_LMENU, VK_LSHIFT,
    VK_LWIN, VK_MENU, VK_NEXT, VK_NUMLOCK, VK_PRIOR, VK_RCONTROL, VK_RIGHT, VK_RMENU, VK_RSHIFT,
    VK_RWIN, VK_SHIFT, VK_SNAPSHOT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetForegroundWindow, GetMessageW, GetWindowRect, GetWindowThreadProcessId, PostMessageW,
    PostThreadMessageW, SendMessageW, SetForegroundWindow, SetWindowsHookExW, ShowWindow,
    TranslateMessage, UnhookWindowsHookEx, HHOOK, HMENU, HTCAPTION, IDC_ARROW, KBDLLHOOKSTRUCT,
    LLKHF_EXTENDED, MSG, SW_SHOW, WH_KEYBOARD_LL, WM_APP, WM_CHAR, WM_KEYDOWN, WM_KEYUP,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCLBUTTONDOWN, WM_QUIT,
    WM_SYSKEYDOWN, WM_SYSKEYUP, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::config::{AppConfig, KeyRemap, MacroBinding, MacroStep};
use crate::theme::{self, ThemeColors};
use crate::win_utils::{
    create_ui_font, primary_monitor_work_rect, register_window_class, to_wide, AlphaSurface,
};

pub const WM_KM_UPDATED: u32 = WM_APP + 30;
const WM_KM_TESTER_EVENT: u32 = WM_APP + 31;
const WM_KM_CAPTURE_EVENT: u32 = WM_APP + 32;
const WM_KM_RESET_STUCK: u32 = WM_APP + 33;

/// Identificador único en `dwExtraInfo` para distinguir eventos propios inyectados con SendInput.
const REMAP_MAGIC_EXTRA: usize = 0x5250_544B; // "RPTK"
const CHORD_TIMEOUT: Duration = Duration::from_millis(2500);

const KM_W: i32 = 880;
const KM_H: i32 = 620;

// ============================================================================
// Motor precompilado O(1) (compartido de forma lock-free mediante generación)
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
enum CompiledSingleAction {
    Disabled,
    Key(u16),
    Shortcut { mods: u32, vk: u16 },
    UnicodeText(Vec<u16>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CompiledShortcutAction {
    SingleShortcut { mods: u32, vk: u16 },
    Sequence(Vec<MacroStep>),
    UnicodeText(Vec<u16>),
}

#[derive(Debug, Default)]
struct CompiledKmEngine {
    enabled: bool,
    single_remaps: HashMap<u16, CompiledSingleAction>,
    app_shortcuts: HashMap<(String, u32, u16), CompiledShortcutAction>,
    global_shortcuts: HashMap<(u32, u16), CompiledShortcutAction>,
    app_chords: HashMap<(String, u32, u16), HashMap<(u32, u16), CompiledShortcutAction>>,
    global_chords: HashMap<(u32, u16), HashMap<(u32, u16), CompiledShortcutAction>>,
    has_app_rules: bool,
}

impl CompiledKmEngine {
    fn from_config(config: &AppConfig) -> Self {
        let mut eng = Self {
            enabled: config.keyboard_manager_enabled,
            ..Default::default()
        };

        for r in &config.key_remaps {
            if !r.enabled || r.from_vk == 0 {
                continue;
            }
            let action = if r.disabled {
                CompiledSingleAction::Disabled
            } else if let Some(txt) = &r.to_text {
                if !txt.is_empty() {
                    CompiledSingleAction::UnicodeText(txt.encode_utf16().collect())
                } else {
                    continue;
                }
            } else if r.to_mods != 0 && r.to_vk != 0 {
                CompiledSingleAction::Shortcut {
                    mods: r.to_mods,
                    vk: r.to_vk,
                }
            } else if r.to_vk != 0 && r.to_vk != r.from_vk {
                CompiledSingleAction::Key(r.to_vk)
            } else {
                continue;
            };
            eng.single_remaps.insert(r.from_vk, action);
        }

        for m in &config.key_macros {
            if !m.enabled || m.trigger_vk == 0 {
                continue;
            }
            let action = if let Some(txt) = &m.output_text {
                if !txt.is_empty() {
                    CompiledShortcutAction::UnicodeText(txt.encode_utf16().collect())
                } else {
                    continue;
                }
            } else if m.steps.len() == 1 {
                CompiledShortcutAction::SingleShortcut {
                    mods: m.steps[0].mods,
                    vk: m.steps[0].vk,
                }
            } else if !m.steps.is_empty() {
                CompiledShortcutAction::Sequence(m.steps.clone())
            } else {
                continue;
            };

            let app_key = m
                .target_app
                .as_deref()
                .map(normalize_exe_name)
                .filter(|s| !s.is_empty());

            if let Some(app) = app_key {
                eng.has_app_rules = true;
                if m.chord_vk != 0 {
                    eng.app_chords
                        .entry((app, m.trigger_mods, m.trigger_vk))
                        .or_default()
                        .insert((m.chord_mods, m.chord_vk), action);
                } else {
                    eng.app_shortcuts
                        .insert((app, m.trigger_mods, m.trigger_vk), action);
                }
            } else if m.chord_vk != 0 {
                eng.global_chords
                    .entry((m.trigger_mods, m.trigger_vk))
                    .or_default()
                    .insert((m.chord_mods, m.chord_vk), action);
            } else {
                eng.global_shortcuts
                    .insert((m.trigger_mods, m.trigger_vk), action);
            }
        }

        eng
    }

    fn has_chord_prefix(&self, app: Option<&str>, mods: u32, vk: u16) -> bool {
        if let Some(a) = app {
            if self.app_chords.contains_key(&(a.to_string(), mods, vk)) {
                return true;
            }
        }
        self.global_chords.contains_key(&(mods, vk))
    }

    fn lookup_chord_second(
        &self,
        app: Option<&str>,
        first_mods: u32,
        first_vk: u16,
        second_mods: u32,
        second_vk: u16,
    ) -> Option<&CompiledShortcutAction> {
        if let Some(a) = app {
            if let Some(map) = self
                .app_chords
                .get(&(a.to_string(), first_mods, first_vk))
            {
                if let Some(act) = map.get(&(second_mods, second_vk)) {
                    return Some(act);
                }
            }
        }
        self.global_chords
            .get(&(first_mods, first_vk))
            .and_then(|map| map.get(&(second_mods, second_vk)))
    }

    fn lookup_shortcut(
        &self,
        app: Option<&str>,
        mods: u32,
        vk: u16,
    ) -> Option<&CompiledShortcutAction> {
        if let Some(a) = app {
            if let Some(act) = self.app_shortcuts.get(&(a.to_string(), mods, vk)) {
                return Some(act);
            }
        }
        self.global_shortcuts.get(&(mods, vk))
    }
}

fn normalize_exe_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let base = trimmed
        .rsplit(|c| c == '\\' || c == '/')
        .next()
        .unwrap_or(trimmed);
    base.to_ascii_lowercase()
}

// ============================================================================
// Estado global del hilo dedicado del hook
// ============================================================================

struct HookThreadHandle {
    thread_id: u32,
    join: JoinHandle<()>,
}

static ENGINE_SLOT: OnceLock<RwLock<Arc<CompiledKmEngine>>> = OnceLock::new();
static ENGINE_GEN: AtomicU64 = AtomicU64::new(0);
static HOOK_THREAD: OnceLock<Mutex<Option<HookThreadHandle>>> = OnceLock::new();
static CAPTURE_SUPPRESS_GLOBAL: AtomicBool = AtomicBool::new(false);

fn engine_slot() -> &'static RwLock<Arc<CompiledKmEngine>> {
    ENGINE_SLOT.get_or_init(|| RwLock::new(Arc::new(CompiledKmEngine::default())))
}

fn hook_thread_slot() -> &'static Mutex<Option<HookThreadHandle>> {
    HOOK_THREAD.get_or_init(|| Mutex::new(None))
}

#[derive(Debug, Clone)]
enum ActiveRemap {
    Consumed,
    SingleKey(u16),
    HeldShortcut {
        target_vk: u16,
        pressed_mods: Vec<u16>,
        released_phys_mods: Vec<u16>,
    },
}

struct PendingChord {
    first_mods: u32,
    first_vk: u16,
    expires: Instant,
}

struct HookLocalState {
    cached_gen: u64,
    engine: Arc<CompiledKmEngine>,
    physical_down: HashSet<u16>,
    active_remaps: HashMap<u16, ActiveRemap>,
    pending_chord: Option<PendingChord>,
    last_fg_hwnd: isize,
    last_fg_exe: String,
    input_buf: Vec<INPUT>,
}

impl HookLocalState {
    fn new() -> Self {
        let gen = ENGINE_GEN.load(Ordering::Acquire);
        let engine = engine_slot()
            .read()
            .map(|g| Arc::clone(&*g))
            .unwrap_or_default();
        Self {
            cached_gen: gen,
            engine,
            physical_down: HashSet::with_capacity(16),
            active_remaps: HashMap::with_capacity(16),
            pending_chord: None,
            last_fg_hwnd: 0,
            last_fg_exe: String::new(),
            input_buf: Vec::with_capacity(64),
        }
    }

    fn sync_engine_if_needed(&mut self) {
        let gen = ENGINE_GEN.load(Ordering::Acquire);
        if gen != self.cached_gen {
            if let Ok(guard) = engine_slot().read() {
                self.engine = Arc::clone(&*guard);
            }
            self.cached_gen = gen;
            if !self.engine.enabled {
                self.release_all_active_remaps();
                self.pending_chord = None;
            }
        }
    }

    fn current_phys_mods_mask(&self) -> u32 {
        let mut m = 0u32;
        if self.physical_down.contains(&VK_LMENU.0)
            || self.physical_down.contains(&VK_RMENU.0)
            || self.physical_down.contains(&VK_MENU.0)
        {
            m |= 1;
        }
        if self.physical_down.contains(&VK_LCONTROL.0)
            || self.physical_down.contains(&VK_RCONTROL.0)
            || self.physical_down.contains(&VK_CONTROL.0)
        {
            m |= 2;
        }
        if self.physical_down.contains(&VK_LSHIFT.0)
            || self.physical_down.contains(&VK_RSHIFT.0)
            || self.physical_down.contains(&VK_SHIFT.0)
        {
            m |= 4;
        }
        if self.physical_down.contains(&VK_LWIN.0) || self.physical_down.contains(&VK_RWIN.0) {
            m |= 8;
        }
        m
    }

    fn held_physical_modifier_vks(&self) -> Vec<u16> {
        let mod_vks = [
            VK_LCONTROL.0,
            VK_RCONTROL.0,
            VK_LSHIFT.0,
            VK_RSHIFT.0,
            VK_LMENU.0,
            VK_RMENU.0,
            VK_LWIN.0,
            VK_RWIN.0,
        ];
        mod_vks
            .into_iter()
            .filter(|vk| self.physical_down.contains(vk))
            .collect()
    }

    fn foreground_exe_cached(&mut self) -> Option<&str> {
        let fg = unsafe { GetForegroundWindow() };
        let fg_raw = fg.0 as isize;
        if fg_raw == 0 {
            return None;
        }
        if fg_raw != self.last_fg_hwnd {
            if !self.active_remaps.is_empty() {
                self.release_all_active_remaps();
            }
            self.pending_chord = None;
            self.last_fg_hwnd = fg_raw;
            self.last_fg_exe = query_window_exe_name(fg).unwrap_or_default();
        }
        if self.last_fg_exe.is_empty() {
            None
        } else {
            Some(self.last_fg_exe.as_str())
        }
    }

    fn check_focus_change_release(&mut self) {
        if self.active_remaps.is_empty() {
            return;
        }
        let fg = unsafe { GetForegroundWindow() };
        let fg_raw = fg.0 as isize;
        if fg_raw != 0 && self.last_fg_hwnd != 0 && fg_raw != self.last_fg_hwnd {
            self.release_all_active_remaps();
            self.pending_chord = None;
            self.last_fg_hwnd = fg_raw;
            if self.engine.has_app_rules {
                self.last_fg_exe = query_window_exe_name(fg).unwrap_or_default();
            } else {
                self.last_fg_exe.clear();
            }
        }
    }

    fn release_all_active_remaps(&mut self) {
        if self.active_remaps.is_empty() {
            return;
        }
        self.input_buf.clear();
        for (_, act) in self.active_remaps.drain() {
            match act {
                ActiveRemap::Consumed => {}
                ActiveRemap::SingleKey(target_vk) => {
                    self.input_buf.push(make_vk_input(target_vk, true));
                }
                ActiveRemap::HeldShortcut {
                    target_vk,
                    pressed_mods,
                    ..
                } => {
                    self.input_buf.push(make_vk_input(target_vk, true));
                    for &m in pressed_mods.iter().rev() {
                        self.input_buf.push(make_vk_input(m, true));
                    }
                }
            }
        }
        send_inputs_atomic(&self.input_buf);
    }
}

thread_local! {
    static HOOK_LOCAL: RefCell<Option<HookLocalState>> = const { RefCell::new(None) };
}

fn query_window_exe_name(hwnd: HWND) -> Option<String> {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 260];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if !ok || len == 0 {
            return None;
        }
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        Some(normalize_exe_name(&full))
    }
}

// ============================================================================
// Construcción atómica de arreglos INPUT y utilidades de teclas
// ============================================================================

pub fn is_extended_vk(vk: u16) -> bool {
    matches!(
        vk,
        x if x == VK_RCONTROL.0
            || x == VK_RMENU.0
            || x == VK_LWIN.0
            || x == VK_RWIN.0
            || x == VK_APPS.0
            || x == VK_INSERT.0
            || x == VK_DELETE.0
            || x == VK_HOME.0
            || x == VK_END.0
            || x == VK_PRIOR.0
            || x == VK_NEXT.0
            || x == VK_LEFT.0
            || x == VK_UP.0
            || x == VK_RIGHT.0
            || x == VK_DOWN.0
            || x == VK_DIVIDE.0
            || x == VK_NUMLOCK.0
            || x == VK_SNAPSHOT.0
            || x == VK_CANCEL.0
            || (0xA6..=0xB7).contains(&x)
    )
}

fn modifier_bit_for_vk(vk: u16) -> u32 {
    if vk == VK_LMENU.0 || vk == VK_RMENU.0 || vk == VK_MENU.0 {
        1
    } else if vk == VK_LCONTROL.0 || vk == VK_RCONTROL.0 || vk == VK_CONTROL.0 {
        2
    } else if vk == VK_LSHIFT.0 || vk == VK_RSHIFT.0 || vk == VK_SHIFT.0 {
        4
    } else if vk == VK_LWIN.0 || vk == VK_RWIN.0 {
        8
    } else {
        0
    }
}

fn is_modifier_vk(vk: u16) -> bool {
    modifier_bit_for_vk(vk) != 0
}

fn make_vk_input(vk: u16, key_up: bool) -> INPUT {
    let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16;
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if is_extended_vk(vk) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if key_up {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: REMAP_MAGIC_EXTRA,
            },
        },
    }
}

fn push_unicode_inputs(utf16: &[u16], out: &mut Vec<INPUT>) {
    for &ch in utf16 {
        out.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0),
                    wScan: ch,
                    dwFlags: KEYEVENTF_UNICODE,
                    time: 0,
                    dwExtraInfo: REMAP_MAGIC_EXTRA,
                },
            },
        });
        out.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0),
                    wScan: ch,
                    dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: REMAP_MAGIC_EXTRA,
                },
            },
        });
    }
}

fn send_inputs_atomic(inputs: &[INPUT]) {
    if inputs.is_empty() {
        return;
    }
    unsafe {
        let _ = SendInput(inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

fn build_shortcut_down_inputs(
    target_mods: u32,
    target_vk: u16,
    held_phys_mods: &[u16],
    out: &mut Vec<INPUT>,
) -> (Vec<u16>, Vec<u16>) {
    out.clear();
    let mut released_phys = Vec::new();
    let mut already_active_mask = 0u32;

    for &pvk in held_phys_mods {
        let bit = modifier_bit_for_vk(pvk);
        if (target_mods & bit) == 0 {
            out.push(make_vk_input(pvk, true));
            released_phys.push(pvk);
        } else {
            already_active_mask |= bit;
        }
    }

    let mut pressed_mods = Vec::new();
    for (bit, vk) in [
        (2u32, VK_LCONTROL.0),
        (4u32, VK_LSHIFT.0),
        (1u32, VK_LMENU.0),
        (8u32, VK_LWIN.0),
    ] {
        if (target_mods & bit) != 0 && (already_active_mask & bit) == 0 {
            out.push(make_vk_input(vk, false));
            pressed_mods.push(vk);
        }
    }

    out.push(make_vk_input(target_vk, false));
    (pressed_mods, released_phys)
}

fn build_sequence_inputs(steps: &[MacroStep], held_phys_mods: &[u16], out: &mut Vec<INPUT>) {
    out.clear();
    for &pvk in held_phys_mods {
        out.push(make_vk_input(pvk, true));
    }
    for step in steps {
        if (step.mods & 2) != 0 {
            out.push(make_vk_input(VK_LCONTROL.0, false));
        }
        if (step.mods & 4) != 0 {
            out.push(make_vk_input(VK_LSHIFT.0, false));
        }
        if (step.mods & 1) != 0 {
            out.push(make_vk_input(VK_LMENU.0, false));
        }
        if (step.mods & 8) != 0 {
            out.push(make_vk_input(VK_LWIN.0, false));
        }

        out.push(make_vk_input(step.vk, false));
        out.push(make_vk_input(step.vk, true));

        if (step.mods & 8) != 0 {
            out.push(make_vk_input(VK_LWIN.0, true));
        }
        if (step.mods & 1) != 0 {
            out.push(make_vk_input(VK_LMENU.0, true));
        }
        if (step.mods & 4) != 0 {
            out.push(make_vk_input(VK_LSHIFT.0, true));
        }
        if (step.mods & 2) != 0 {
            out.push(make_vk_input(VK_LCONTROL.0, true));
        }
    }
    for &pvk in held_phys_mods {
        out.push(make_vk_input(pvk, false));
    }
}

fn build_unicode_inputs(utf16: &[u16], held_phys_mods: &[u16], out: &mut Vec<INPUT>) {
    out.clear();
    for &pvk in held_phys_mods {
        out.push(make_vk_input(pvk, true));
    }
    push_unicode_inputs(utf16, out);
    for &pvk in held_phys_mods {
        out.push(make_vk_input(pvk, false));
    }
}

// ============================================================================
// Ciclo de vida del hilo dedicado y callback global WH_KEYBOARD_LL
// ============================================================================

pub fn init_keyboard_manager(config: &AppConfig) {
    update_keyboard_manager(config);

    let mut guard = hook_thread_slot().lock().unwrap();
    if guard.is_some() {
        return;
    }

    let (tx, rx) = mpsc::sync_channel::<u32>(1);
    let join = thread::Builder::new()
        .name("km-ll-hook".to_string())
        .spawn(move || {
            let tid = unsafe { GetCurrentThreadId() };
            let _ = tx.send(tid);

            HOOK_LOCAL.with(|cell| {
                *cell.borrow_mut() = Some(HookLocalState::new());
            });

            let hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(km_ll_proc), None, 0) }
                .unwrap_or_default();

            let mut msg = MSG::default();
            unsafe {
                while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
                    if msg.message == WM_KM_RESET_STUCK {
                        HOOK_LOCAL.with(|cell| {
                            if let Some(st) = cell.borrow_mut().as_mut() {
                                st.sync_engine_if_needed();
                                st.release_all_active_remaps();
                                st.pending_chord = None;
                            }
                        });
                    } else {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
                if !hook.is_invalid() {
                    let _ = UnhookWindowsHookEx(hook);
                }
            }

            HOOK_LOCAL.with(|cell| {
                if let Some(mut st) = cell.borrow_mut().take() {
                    st.release_all_active_remaps();
                }
            });
        })
        .expect("Failed to spawn Keyboard Manager hook thread");

    if let Ok(thread_id) = rx.recv() {
        *guard = Some(HookThreadHandle { thread_id, join });
    }
}

pub fn update_keyboard_manager(config: &AppConfig) {
    let compiled = Arc::new(CompiledKmEngine::from_config(config));
    let enabled = compiled.enabled;
    if let Ok(mut guard) = engine_slot().write() {
        *guard = compiled;
    }
    ENGINE_GEN.fetch_add(1, Ordering::Release);

    if !enabled {
        if let Ok(guard) = hook_thread_slot().lock() {
            if let Some(h) = guard.as_ref() {
                unsafe {
                    let _ = PostThreadMessageW(h.thread_id, WM_KM_RESET_STUCK, WPARAM(0), LPARAM(0));
                }
            }
        }
    }
}

pub fn shutdown_keyboard_manager() {
    let handle = hook_thread_slot().lock().ok().and_then(|mut g| g.take());
    if let Some(h) = handle {
        unsafe {
            let _ = PostThreadMessageW(h.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        let _ = h.join.join();
    }
}

unsafe extern "system" fn km_ll_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let info = &*(lparam.0 as *const KBDLLHOOKSTRUCT);

        if info.dwExtraInfo == REMAP_MAGIC_EXTRA {
            return CallNextHookEx(HHOOK::default(), code, wparam, lparam);
        }

        if CAPTURE_SUPPRESS_GLOBAL.load(Ordering::Acquire) {
            return CallNextHookEx(HHOOK::default(), code, wparam, lparam);
        }

        let msg = wparam.0 as u32;
        let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
        let vk = info.vkCode as u16;

        let suppress = HOOK_LOCAL.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let Some(st) = borrow.as_mut() else {
                return false;
            };
            st.sync_engine_if_needed();

            if is_down {
                st.physical_down.insert(vk);
            } else if is_up {
                st.physical_down.remove(&vk);
            }

            if !st.engine.enabled {
                return false;
            }

            st.check_focus_change_release();

            if is_up {
                if let Some(active) = st.active_remaps.remove(&vk) {
                    match active {
                        ActiveRemap::Consumed => return true,
                        ActiveRemap::SingleKey(target_vk) => {
                            st.input_buf.clear();
                            st.input_buf.push(make_vk_input(target_vk, true));
                            send_inputs_atomic(&st.input_buf);
                            return true;
                        }
                        ActiveRemap::HeldShortcut {
                            target_vk,
                            pressed_mods,
                            released_phys_mods,
                        } => {
                            st.input_buf.clear();
                            st.input_buf.push(make_vk_input(target_vk, true));
                            for &m in pressed_mods.iter().rev() {
                                st.input_buf.push(make_vk_input(m, true));
                            }
                            for &pvk in &released_phys_mods {
                                if st.physical_down.contains(&pvk) {
                                    st.input_buf.push(make_vk_input(pvk, false));
                                }
                            }
                            send_inputs_atomic(&st.input_buf);
                            return true;
                        }
                    }
                }
                return false;
            }

            if !is_down {
                return false;
            }

            if let Some(existing) = st.active_remaps.get(&vk) {
                match existing {
                    ActiveRemap::Consumed => return true,
                    ActiveRemap::SingleKey(target_vk) => {
                        let tvk = *target_vk;
                        st.input_buf.clear();
                        st.input_buf.push(make_vk_input(tvk, false));
                        send_inputs_atomic(&st.input_buf);
                        return true;
                    }
                    ActiveRemap::HeldShortcut { target_vk, .. } => {
                        let tvk = *target_vk;
                        st.input_buf.clear();
                        st.input_buf.push(make_vk_input(tvk, false));
                        send_inputs_atomic(&st.input_buf);
                        return true;
                    }
                }
            }

            let mods = st.current_phys_mods_mask();
            let app_name = if st.engine.has_app_rules {
                st.foreground_exe_cached().map(|s| s.to_string())
            } else {
                None
            };
            let app_ref = app_name.as_deref();

            if !is_modifier_vk(vk) {
                if let Some(pending) = st.pending_chord.take() {
                    if Instant::now() <= pending.expires {
                        let chord_act = st
                            .engine
                            .lookup_chord_second(
                                app_ref,
                                pending.first_mods,
                                pending.first_vk,
                                mods,
                                vk,
                            )
                            .cloned();
                        if let Some(act) = chord_act {
                            execute_compiled_shortcut_action(st, vk, act);
                            return true;
                        }
                    }
                }

                if st.engine.has_chord_prefix(app_ref, mods, vk) {
                    st.pending_chord = Some(PendingChord {
                        first_mods: mods,
                        first_vk: vk,
                        expires: Instant::now() + CHORD_TIMEOUT,
                    });
                    st.active_remaps.insert(vk, ActiveRemap::Consumed);
                    return true;
                }

                if let Some(act) = st.engine.lookup_shortcut(app_ref, mods, vk).cloned() {
                    execute_compiled_shortcut_action(st, vk, act);
                    return true;
                }
            }

            if let Some(single) = st.engine.single_remaps.get(&vk).cloned() {
                match single {
                    CompiledSingleAction::Disabled => {
                        st.active_remaps.insert(vk, ActiveRemap::Consumed);
                        return true;
                    }
                    CompiledSingleAction::Key(target_vk) => {
                        st.input_buf.clear();
                        st.input_buf.push(make_vk_input(target_vk, false));
                        send_inputs_atomic(&st.input_buf);
                        st.active_remaps
                            .insert(vk, ActiveRemap::SingleKey(target_vk));
                        return true;
                    }
                    CompiledSingleAction::Shortcut {
                        mods: tmods,
                        vk: tvk,
                    } => {
                        let held_mods = st.held_physical_modifier_vks();
                        let (pressed_mods, released_phys_mods) =
                            build_shortcut_down_inputs(tmods, tvk, &held_mods, &mut st.input_buf);
                        send_inputs_atomic(&st.input_buf);
                        st.active_remaps.insert(
                            vk,
                            ActiveRemap::HeldShortcut {
                                target_vk: tvk,
                                pressed_mods,
                                released_phys_mods,
                            },
                        );
                        return true;
                    }
                    CompiledSingleAction::UnicodeText(utf16) => {
                        let held_mods = st.held_physical_modifier_vks();
                        build_unicode_inputs(&utf16, &held_mods, &mut st.input_buf);
                        send_inputs_atomic(&st.input_buf);
                        st.active_remaps.insert(vk, ActiveRemap::Consumed);
                        return true;
                    }
                }
            }

            false
        });

        if suppress {
            return LRESULT(1);
        }
    }

    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

fn execute_compiled_shortcut_action(
    st: &mut HookLocalState,
    trigger_vk: u16,
    act: CompiledShortcutAction,
) {
    let held_mods = st.held_physical_modifier_vks();
    match act {
        CompiledShortcutAction::SingleShortcut {
            mods: tmods,
            vk: tvk,
        } => {
            let (pressed_mods, released_phys_mods) =
                build_shortcut_down_inputs(tmods, tvk, &held_mods, &mut st.input_buf);
            send_inputs_atomic(&st.input_buf);
            st.active_remaps.insert(
                trigger_vk,
                ActiveRemap::HeldShortcut {
                    target_vk: tvk,
                    pressed_mods,
                    released_phys_mods,
                },
            );
        }
        CompiledShortcutAction::Sequence(steps) => {
            build_sequence_inputs(&steps, &held_mods, &mut st.input_buf);
            send_inputs_atomic(&st.input_buf);
            st.active_remaps.insert(trigger_vk, ActiveRemap::Consumed);
        }
        CompiledShortcutAction::UnicodeText(utf16) => {
            build_unicode_inputs(&utf16, &held_mods, &mut st.input_buf);
            send_inputs_atomic(&st.input_buf);
            st.active_remaps.insert(trigger_vk, ActiveRemap::Consumed);
        }
    }
}

// ============================================================================
// Hook temporal aislado para grabación en la UI (suprime eventos reales)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaptureKind {
    SingleKey,
    Combo,
    Tester,
}

struct TempCaptureHook {
    hook: HHOOK,
    target_hwnd: HWND,
    kind: CaptureKind,
    held_mods_mask: u32,
    suppressed_down: HashSet<u16>,
}

thread_local! {
    static TEMP_CAPTURE: RefCell<Option<TempCaptureHook>> = const { RefCell::new(None) };
}

fn install_temp_capture_hook(target_hwnd: HWND, kind: CaptureKind) {
    remove_temp_capture_hook();
    CAPTURE_SUPPRESS_GLOBAL.store(true, Ordering::Release);
    let hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(temp_capture_proc), None, 0) }
        .unwrap_or_default();
    if hook.is_invalid() {
        CAPTURE_SUPPRESS_GLOBAL.store(false, Ordering::Release);
        return;
    }
    TEMP_CAPTURE.with(|c| {
        *c.borrow_mut() = Some(TempCaptureHook {
            hook,
            target_hwnd,
            kind,
            held_mods_mask: 0,
            suppressed_down: HashSet::new(),
        });
    });
}

fn remove_temp_capture_hook() {
    TEMP_CAPTURE.with(|c| {
        if let Some(tc) = c.borrow_mut().take() {
            unsafe {
                if !tc.hook.is_invalid() {
                    let _ = UnhookWindowsHookEx(tc.hook);
                }
            }
        }
    });
    CAPTURE_SUPPRESS_GLOBAL.store(false, Ordering::Release);
}

unsafe extern "system" fn temp_capture_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let info = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        if info.dwExtraInfo == REMAP_MAGIC_EXTRA {
            return CallNextHookEx(HHOOK::default(), code, wparam, lparam);
        }

        let msg = wparam.0 as u32;
        let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
        let vk = info.vkCode as u16;
        let scan = info.scanCode;
        let extended = (info.flags.0 & LLKHF_EXTENDED.0) != 0;

        let suppress = TEMP_CAPTURE.with(|c| {
            let mut borrow = c.borrow_mut();
            let Some(tc) = borrow.as_mut() else {
                return false;
            };

            let mod_bit = modifier_bit_for_vk(vk);

            if is_up {
                if mod_bit != 0 {
                    tc.held_mods_mask &= !mod_bit;
                }
                return tc.suppressed_down.remove(&vk);
            }

            if !is_down {
                return false;
            }

            match tc.kind {
                CaptureKind::SingleKey => {
                    tc.suppressed_down.insert(vk);
                    let _ = PostMessageW(
                        tc.target_hwnd,
                        WM_KM_CAPTURE_EVENT,
                        WPARAM(vk as usize),
                        LPARAM(0),
                    );
                    true
                }
                CaptureKind::Combo => {
                    if mod_bit != 0 {
                        tc.held_mods_mask |= mod_bit;
                        tc.suppressed_down.insert(vk);
                        return true;
                    }
                    let mods = tc.held_mods_mask;
                    tc.suppressed_down.insert(vk);
                    let _ = PostMessageW(
                        tc.target_hwnd,
                        WM_KM_CAPTURE_EVENT,
                        WPARAM(vk as usize),
                        LPARAM(mods as isize),
                    );
                    true
                }
                CaptureKind::Tester => {
                    if mod_bit != 0 {
                        tc.held_mods_mask |= mod_bit;
                    }
                    let mods = tc.held_mods_mask;
                    let packed_meta = (scan & 0xFFFF)
                        | (if extended { 1 << 16 } else { 0 })
                        | ((mods & 0xF) << 17);
                    let _ = PostMessageW(
                        tc.target_hwnd,
                        WM_KM_TESTER_EVENT,
                        WPARAM(vk as usize),
                        LPARAM(packed_meta as isize),
                    );
                    if vk != VK_ESCAPE.0 {
                        tc.suppressed_down.insert(vk);
                        return true;
                    }
                    false
                }
            }
        });

        if suppress {
            return LRESULT(1);
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

// ============================================================================
// Nombres de teclas y formateo de cápsulas (Keycaps estilo PowerToys)
// ============================================================================

pub fn vk_name(vk: u16) -> String {
    match vk {
        0x00 => "(Ninguna)".into(),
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
        0x70..=0x87 => format!("F{}", vk - 0x6F),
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

fn combo_pills(mods: u32, vk: u16) -> Vec<String> {
    let mut parts = Vec::new();
    if (mods & 8) != 0 {
        parts.push("Win".to_string());
    }
    if (mods & 2) != 0 {
        parts.push("Ctrl (Izq)".to_string());
    }
    if (mods & 1) != 0 {
        parts.push("Alt (Izq)".to_string());
    }
    if (mods & 4) != 0 {
        parts.push("Shift (Izq)".to_string());
    }
    if vk != 0 {
        parts.push(vk_name(vk));
    }
    parts
}

fn format_combo(mods: u32, vk: u16) -> String {
    combo_pills(mods, vk).join(" + ")
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

// ============================================================================
// Interfaz estilo Microsoft PowerToys Keyboard Manager + Tema RustyFiles
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UnifiedRef {
    Remap(usize),
    Macro(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ListFilter {
    All,
    KeysOnly,
    ShortcutsOnly,
    EnabledOnly,
    DisabledOnly,
}

impl ListFilter {
    fn next(self) -> Self {
        match self {
            Self::All => Self::KeysOnly,
            Self::KeysOnly => Self::ShortcutsOnly,
            Self::ShortcutsOnly => Self::EnabledOnly,
            Self::EnabledOnly => Self::DisabledOnly,
            Self::DisabledOnly => Self::All,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KmView {
    List,
    Tester,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModalRuleKind {
    SingleKey,
    ShortcutMacro,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RemapTargetMode {
    Key,
    Shortcut,
    UnicodeText,
    Disable,
}

impl RemapTargetMode {
    fn next(self) -> Self {
        match self {
            Self::Key => Self::Shortcut,
            Self::Shortcut => Self::UnicodeText,
            Self::UnicodeText => Self::Disable,
            Self::Disable => Self::Key,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Key => "Destino: Tecla",
            Self::Shortcut => "Destino: Atajo",
            Self::UnicodeText => "Destino: Texto",
            Self::Disable => "Destino: Desactivar",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MacroOutputMode {
    Sequence,
    UnicodeText,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextFieldFocus {
    Search,
    ModalRemapText,
    ModalMacroApp,
    ModalMacroText,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaptureSlot {
    RemapFrom,
    RemapToKey,
    RemapToCombo,
    MacroTrigger,
    MacroChord,
    MacroStep,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KmHit {
    None,
    CloseBtn,
    SearchInput,
    ClearSearch,
    NewBtn,
    FilterBtn,
    TesterBtn,
    GlobalEngineToggle,
    RowToggle(UnifiedRef),
    RowDots(UnifiedRef),
    MenuEdit(UnifiedRef),
    MenuDelete(UnifiedRef),
    // Modal hits
    ModalKindSingle,
    ModalKindShortcut,
    ModalCaptureFrom,
    ModalCycleRemapMode,
    ModalCaptureTo,
    ModalRemapTextInput,
    ModalCaptureTrigger,
    ModalCaptureChord,
    ModalClearChord,
    ModalAppInput,
    ModalToggleMacroMode,
    ModalCaptureStep,
    ModalClearSteps,
    ModalMacroTextInput,
    ModalSaveBtn,
    ModalCancelBtn,
}

#[derive(Debug, Clone)]
struct TesterKeyInfo {
    name: String,
    vk: u16,
    scan: u32,
    extended: bool,
    mods: u32,
}

struct ModalDraft {
    editing: Option<UnifiedRef>,
    kind: ModalRuleKind,
    // Single key
    from_vk: u16,
    remap_mode: RemapTargetMode,
    to_mods: u32,
    to_vk: u16,
    remap_text: String,
    // Shortcut / Macro
    trig_mods: u32,
    trig_vk: u16,
    chord_mods: u32,
    chord_vk: u16,
    target_app: String,
    macro_mode: MacroOutputMode,
    steps: Vec<MacroStep>,
    macro_text: String,
}

impl Default for ModalDraft {
    fn default() -> Self {
        Self {
            editing: None,
            kind: ModalRuleKind::SingleKey,
            from_vk: VK_CAPITAL.0,
            remap_mode: RemapTargetMode::Shortcut,
            to_mods: 2 | 1 | 4, // Ctrl+Alt+Shift
            to_vk: 0x70,        // F1
            remap_text: String::new(),
            trig_mods: 2,
            trig_vk: 0x7C, // F13
            chord_mods: 0,
            chord_vk: 0,
            target_app: String::new(),
            macro_mode: MacroOutputMode::Sequence,
            steps: vec![MacroStep {
                mods: 2,
                vk: b'C' as u16,
            }],
            macro_text: String::new(),
        }
    }
}

struct KmEditorState {
    hwnd: HWND,
    main_hwnd: HWND,
    win_x: i32,
    win_y: i32,
    config: AppConfig,
    view: KmView,
    filter: ListFilter,
    search_query: String,
    scroll: usize,
    open_menu: Option<(UnifiedRef, RECT)>, // (item, popup menu rect)
    modal: Option<ModalDraft>,
    capture_slot: Option<CaptureSlot>,
    focused_text: Option<TextFieldFocus>,
    last_tested: Option<TesterKeyInfo>,
    tester_history: Vec<String>,
    hovered: KmHit,
    pressed: KmHit,
    // Dynamic rects computed during render
    close_rect: RECT,
    search_rect: RECT,
    clear_search_rect: RECT,
    new_btn_rect: RECT,
    filter_rect: RECT,
    tester_rect: RECT,
    global_toggle_rect: RECT,
    row_toggle_rects: Vec<(UnifiedRef, RECT)>,
    row_dots_rects: Vec<(UnifiedRef, RECT)>,
    menu_edit_rect: Option<(UnifiedRef, RECT)>,
    menu_del_rect: Option<(UnifiedRef, RECT)>,
    // Modal rects
    m_kind_single: RECT,
    m_kind_shortcut: RECT,
    m_from: RECT,
    m_remap_mode: RECT,
    m_to: RECT,
    m_trig: RECT,
    m_chord: RECT,
    m_clear_chord: RECT,
    m_app: RECT,
    m_macro_mode: RECT,
    m_step: RECT,
    m_clear_steps: RECT,
    m_macro_text: RECT,
    m_save: RECT,
    m_cancel: RECT,
}

thread_local! {
    static KM_EDITOR: RefCell<Option<KmEditorState>> = const { RefCell::new(None) };
}

pub fn open_keyboard_manager(main_hwnd: HWND, config: &AppConfig) {
    remove_temp_capture_hook();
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
            view: KmView::List,
            filter: ListFilter::All,
            search_query: String::new(),
            scroll: 0,
            open_menu: None,
            modal: None,
            capture_slot: None,
            focused_text: None,
            last_tested: None,
            tester_history: Vec::new(),
            hovered: KmHit::None,
            pressed: KmHit::None,
            close_rect: RECT {
                left: KM_W - 44,
                top: 8,
                right: KM_W - 8,
                bottom: 40,
            },
            search_rect: RECT {
                left: 270,
                top: 9,
                right: 610,
                bottom: 39,
            },
            clear_search_rect: RECT {
                left: 582,
                top: 11,
                right: 608,
                bottom: 37,
            },
            new_btn_rect: RECT {
                left: 22,
                top: 58,
                right: 124,
                bottom: 92,
            },
            filter_rect: RECT {
                left: 636,
                top: 60,
                right: 672,
                bottom: 90,
            },
            tester_rect: RECT {
                left: 680,
                top: 60,
                right: 742,
                bottom: 90,
            },
            global_toggle_rect: RECT {
                left: 750,
                top: 60,
                right: KM_W - 22,
                bottom: 90,
            },
            row_toggle_rects: Vec::new(),
            row_dots_rects: Vec::new(),
            menu_edit_rect: None,
            menu_del_rect: None,
            m_kind_single: RECT::default(),
            m_kind_shortcut: RECT::default(),
            m_from: RECT::default(),
            m_remap_mode: RECT::default(),
            m_to: RECT::default(),
            m_trig: RECT::default(),
            m_chord: RECT::default(),
            m_clear_chord: RECT::default(),
            m_app: RECT::default(),
            m_macro_mode: RECT::default(),
            m_step: RECT::default(),
            m_clear_steps: RECT::default(),
            m_macro_text: RECT::default(),
            m_save: RECT::default(),
            m_cancel: RECT::default(),
        });
    });

    render_km_editor();
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

fn persist_and_sync(st: &KmEditorState) {
    st.config.save();
    theme::sync_from_config(&st.config);
    update_keyboard_manager(&st.config);
    unsafe {
        let _ = PostMessageW(st.main_hwnd, WM_KM_UPDATED, WPARAM(0), LPARAM(0));
    }
}

fn build_filtered_entries(st: &KmEditorState) -> Vec<UnifiedRef> {
    let q = st.search_query.trim().to_ascii_lowercase();
    let mut out = Vec::new();

    for (i, r) in st.config.key_remaps.iter().enumerate() {
        let pass_filter = match st.filter {
            ListFilter::All => true,
            ListFilter::KeysOnly => true,
            ListFilter::ShortcutsOnly => false,
            ListFilter::EnabledOnly => r.enabled,
            ListFilter::DisabledOnly => !r.enabled,
        };
        if !pass_filter {
            continue;
        }
        if !q.is_empty() {
            let mut hay = vk_name(r.from_vk).to_ascii_lowercase();
            hay.push(' ');
            if r.disabled {
                hay.push_str("desactivada nulo");
            } else if let Some(t) = &r.to_text {
                hay.push_str(&t.to_ascii_lowercase());
            } else {
                hay.push_str(&format_combo(r.to_mods, r.to_vk).to_ascii_lowercase());
            }
            if !hay.contains(&q) {
                continue;
            }
        }
        out.push(UnifiedRef::Remap(i));
    }

    for (i, m) in st.config.key_macros.iter().enumerate() {
        let pass_filter = match st.filter {
            ListFilter::All => true,
            ListFilter::KeysOnly => false,
            ListFilter::ShortcutsOnly => true,
            ListFilter::EnabledOnly => m.enabled,
            ListFilter::DisabledOnly => !m.enabled,
        };
        if !pass_filter {
            continue;
        }
        if !q.is_empty() {
            let mut hay = format_combo(m.trigger_mods, m.trigger_vk).to_ascii_lowercase();
            if m.chord_vk != 0 {
                hay.push(' ');
                hay.push_str(&format_combo(m.chord_mods, m.chord_vk).to_ascii_lowercase());
            }
            if let Some(app) = &m.target_app {
                hay.push(' ');
                hay.push_str(&app.to_ascii_lowercase());
            }
            if let Some(txt) = &m.output_text {
                hay.push(' ');
                hay.push_str(&txt.to_ascii_lowercase());
            }
            for s in &m.steps {
                hay.push(' ');
                hay.push_str(&format_combo(s.mods, s.vk).to_ascii_lowercase());
            }
            if !hay.contains(&q) {
                continue;
            }
        }
        out.push(UnifiedRef::Macro(i));
    }

    out
}

fn estimate_pill_width(text: &str) -> i32 {
    let chars = text.chars().count() as i32;
    (chars * 7 + 20).clamp(30, 180)
}

fn draw_keycap(
    surf: &mut AlphaSurface,
    x: i32,
    y: i32,
    text: &str,
    font: windows::Win32::Graphics::Gdi::HFONT,
    bg: [u8; 3],
    border: [u8; 3],
    fg: [u8; 3],
) -> i32 {
    let w = estimate_pill_width(text);
    let h = 26;
    surf.fill_rounded_rect(x, y, w, h, 5, 255, bg[0], bg[1], bg[2]);
    surf.draw_rounded_rect_outline(x, y, w, h, 5, 190, border[0], border[1], border[2]);
    surf.draw_text(
        text,
        x + 4,
        y,
        w - 8,
        h,
        font,
        fg[0],
        fg[1],
        fg[2],
        (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
    );
    w
}

fn draw_toggle_switch(
    surf: &mut AlphaSurface,
    rc: RECT,
    on: bool,
    hov: bool,
    t: &ThemeColors,
) {
    let w = rc.right - rc.left;
    let h = rc.bottom - rc.top;
    let rad = h / 2;
    if on {
        let bg = if hov { t.accent_hover } else { t.accent };
        surf.fill_rounded_rect(rc.left, rc.top, w, h, rad, 255, bg[0], bg[1], bg[2]);
        let knob_d = h - 8;
        let kx = rc.right - knob_d - 4;
        let ky = rc.top + 4;
        surf.fill_rounded_rect(
            kx,
            ky,
            knob_d,
            knob_d,
            knob_d / 2,
            255,
            t.toggle_knob_on[0],
            t.toggle_knob_on[1],
            t.toggle_knob_on[2],
        );
    } else {
        let bg = if hov { t.surface_hover } else { t.toggle_off_bg };
        surf.fill_rounded_rect(rc.left, rc.top, w, h, rad, 255, bg[0], bg[1], bg[2]);
        surf.draw_rounded_rect_outline(
            rc.left,
            rc.top,
            w,
            h,
            rad,
            220,
            t.toggle_off_border[0],
            t.toggle_off_border[1],
            t.toggle_off_border[2],
        );
        let knob_d = h - 8;
        let kx = rc.left + 4;
        let ky = rc.top + 4;
        surf.fill_rounded_rect(
            kx,
            ky,
            knob_d,
            knob_d,
            knob_d / 2,
            255,
            t.toggle_knob_off[0],
            t.toggle_knob_off[1],
            t.toggle_knob_off[2],
        );
    }
}

fn draw_scrollbar(
    surf: &mut AlphaSurface,
    x: i32,
    y: i32,
    h: i32,
    offset: usize,
    total: usize,
    visible: usize,
    t: &ThemeColors,
) {
    surf.fill_rounded_rect(x, y, 5, h, 2, 160, t.surface[0], t.surface[1], t.surface[2]);
    let thumb_h = ((visible as f32 / total as f32) * h as f32).max(26.0) as i32;
    let max_off = total.saturating_sub(visible).max(1);
    let thumb_y = y + ((offset as f32 / max_off as f32) * (h - thumb_h) as f32) as i32;
    surf.fill_rounded_rect(
        x,
        thumb_y,
        5,
        thumb_h,
        2,
        235,
        t.text_muted[0],
        t.text_muted[1],
        t.text_muted[2],
    );
}

fn render_km_editor() {
    KM_EDITOR.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(st) = borrow.as_mut() else { return };
        let Some(mut surf) = AlphaSurface::new(KM_W, KM_H) else {
            return;
        };
        let t = theme::current();

        surf.clear(0);
        // Fondo principal estilo PowerToys
        surf.fill_rounded_rect(0, 0, KM_W, KM_H, 10, 250, t.bg[0], t.bg[1], t.bg[2]);
        // Barra de título
        surf.fill_rounded_rect(
            1,
            1,
            KM_W - 2,
            48,
            9,
            255,
            t.header_bg[0],
            t.header_bg[1],
            t.header_bg[2],
        );
        surf.fill_rect(
            1,
            38,
            KM_W - 2,
            11,
            255,
            t.header_bg[0],
            t.header_bg[1],
            t.header_bg[2],
        );
        surf.fill_rect(1, 49, KM_W - 2, 1, 255, t.divider[0], t.divider[1], t.divider[2]);
        surf.draw_rounded_rect_outline(0, 0, KM_W, KM_H, 10, 175, t.border[0], t.border[1], t.border[2]);

        let font_title = create_ui_font(15, true, false);
        let font_sec = create_ui_font(15, true, false);
        let font_btn = create_ui_font(13, false, true);
        let font_pill = create_ui_font(12, false, false);
        let font_sub = create_ui_font(13, false, false);
        let font_big = create_ui_font(26, true, false);

        // Ícono de RustPowerToys + Título
        surf.fill_rounded_rect(20, 17, 14, 14, 4, 255, t.accent[0], t.accent[1], t.accent[2]);

        surf.draw_text(
            "Administrador de teclado",
            42,
            10,
            220,
            28,
            font_title,
            t.text[0],
            t.text[1],
            t.text[2],
            (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
        );

        // Barra de búsqueda centrada ("Reasignaciones de búsqueda")
        let sr = st.search_rect;
        let search_focused = st.focused_text == Some(TextFieldFocus::Search);
        surf.fill_rounded_rect(
            sr.left,
            sr.top,
            sr.right - sr.left,
            sr.bottom - sr.top,
            6,
            255,
            t.surface[0],
            t.surface[1],
            t.surface[2],
        );
        let sb_col = if search_focused { t.accent } else { t.border };
        surf.draw_rounded_rect_outline(
            sr.left,
            sr.top,
            sr.right - sr.left,
            sr.bottom - sr.top,
            6,
            if search_focused { 240 } else { 150 },
            sb_col[0],
            sb_col[1],
            sb_col[2],
        );
        let (s_txt, s_col) = if st.search_query.is_empty() && !search_focused {
            ("Reasignaciones de búsqueda".to_string(), t.text_muted)
        } else if search_focused {
            (format!("{}|", st.search_query), t.text)
        } else {
            (st.search_query.clone(), t.text)
        };
        surf.draw_text(
            &s_txt,
            sr.left + 12,
            sr.top,
            sr.right - sr.left - 40,
            sr.bottom - sr.top,
            font_sub,
            s_col[0],
            s_col[1],
            s_col[2],
            (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
        );
        let icon_txt = if st.search_query.is_empty() { "⌕" } else { "✕" };
        surf.draw_text(
            icon_txt,
            st.clear_search_rect.left,
            st.clear_search_rect.top,
            st.clear_search_rect.right - st.clear_search_rect.left,
            st.clear_search_rect.bottom - st.clear_search_rect.top,
            font_btn,
            t.text_muted[0],
            t.text_muted[1],
            t.text_muted[2],
            (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
        );

        let draw_chip_btn = |surf: &mut AlphaSurface,
                             rc: RECT,
                             txt: &str,
                             active: bool,
                             hov: bool,
                             t: &ThemeColors| {
            let bg = if active {
                t.accent_pill_bg
            } else if hov {
                t.surface_hover
            } else {
                t.surface
            };
            let bd = if active { t.accent_pill_border } else { t.border };
            let fg = if active { t.accent_pill_text } else { t.text_secondary };
            surf.fill_rounded_rect(rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, 6, 255, bg[0], bg[1], bg[2]);
            surf.draw_rounded_rect_outline(rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, 6, 175, bd[0], bd[1], bd[2]);
            surf.draw_text(
                txt,
                rc.left + 6,
                rc.top,
                rc.right - rc.left - 12,
                rc.bottom - rc.top,
                font_pill,
                fg[0],
                fg[1],
                fg[2],
                (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
            );
        };

        // Botón cerrar
        let cr = st.close_rect;
        if st.hovered == KmHit::CloseBtn {
            surf.fill_rounded_rect(cr.left, cr.top, cr.right - cr.left, cr.bottom - cr.top, 6, 255, 196, 43, 43);
        }
        let close_fg = if st.hovered == KmHit::CloseBtn {
            [255, 255, 255]
        } else {
            t.text_secondary
        };
        surf.draw_text(
            "✕",
            cr.left,
            cr.top,
            cr.right - cr.left,
            cr.bottom - cr.top,
            font_btn,
            close_fg[0],
            close_fg[1],
            close_fg[2],
            (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
        );

        // =====================================================================
        // Barra de acciones (+ Nuevo, Filtro, Tester, Motor global)
        // =====================================================================
        let nb = st.new_btn_rect;
        let nb_bg = if st.hovered == KmHit::NewBtn {
            t.accent_hover
        } else {
            t.accent
        };
        surf.fill_rounded_rect(
            nb.left,
            nb.top,
            nb.right - nb.left,
            nb.bottom - nb.top,
            6,
            255,
            nb_bg[0],
            nb_bg[1],
            nb_bg[2],
        );
        surf.draw_text(
            "+  Nuevo",
            nb.left,
            nb.top,
            nb.right - nb.left,
            nb.bottom - nb.top,
            font_btn,
            t.accent_text_on[0],
            t.accent_text_on[1],
            t.accent_text_on[2],
            (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
        );

        // Solo ícono de filtro (embudo sin botón/caja alrededor)
        {
            let fr = st.filter_rect;
            let f_active = st.filter != ListFilter::All;
            let f_hov = st.hovered == KmHit::FilterBtn;
            let fc = if f_active || f_hov { t.accent } else { t.text_secondary };
            let cx = (fr.left + fr.right) / 2;
            let cy = (fr.top + fr.bottom) / 2;
            // Embudo minimalista (3 trazos centrados + tallo)
            surf.fill_rect(cx - 7, cy - 6, 14, 2, 255, fc[0], fc[1], fc[2]);
            surf.fill_rect(cx - 5, cy - 3, 10, 2, 255, fc[0], fc[1], fc[2]);
            surf.fill_rect(cx - 3, cy, 6, 2, 255, fc[0], fc[1], fc[2]);
            surf.fill_rect(cx - 1, cy + 2, 2, 5, 255, fc[0], fc[1], fc[2]);
            if f_active {
                // Pequeño punto indicador si hay filtro activo
                surf.fill_circle(fr.right - 6, fr.top + 6, 3, 255, t.accent[0], t.accent[1], t.accent[2]);
            }
        }

        // Botón discreto Tester (sin caja pesada)
        {
            let tr = st.tester_rect;
            let t_act = st.view == KmView::Tester;
            let t_hov = st.hovered == KmHit::TesterBtn;
            if t_hov || t_act {
                surf.fill_rounded_rect(tr.left, tr.top, tr.right - tr.left, tr.bottom - tr.top, 6, 255, t.surface_hover[0], t.surface_hover[1], t.surface_hover[2]);
            }
            let fg = if t_act { t.accent } else { t.text_secondary };
            surf.draw_text(
                if t_act { "← Lista" } else { "Tester" },
                tr.left,
                tr.top,
                tr.right - tr.left,
                tr.bottom - tr.top,
                font_sub,
                fg[0],
                fg[1],
                fg[2],
                (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
            );
        }

        // Estado global limpio: solo "Activo" o "Inactivo" + toggle switch compacto
        {
            let gr = st.global_toggle_rect;
            let on = st.config.keyboard_manager_enabled;
            let g_hov = st.hovered == KmHit::GlobalEngineToggle;
            surf.draw_text(
                if on { "Activo" } else { "Inactivo" },
                gr.left,
                gr.top,
                gr.right - gr.left - 48,
                gr.bottom - gr.top,
                font_sub,
                if on { t.text_secondary[0] } else { t.text_muted[0] },
                if on { t.text_secondary[1] } else { t.text_muted[1] },
                if on { t.text_secondary[2] } else { t.text_muted[2] },
                (DT_RIGHT | DT_VCENTER | DT_SINGLELINE).0,
            );
            let sw_rc = RECT {
                left: gr.right - 40,
                top: gr.top + 5,
                right: gr.right,
                bottom: gr.top + 25,
            };
            draw_toggle_switch(&mut surf, sw_rc, on, g_hov, &t);
        }

        surf.fill_rect(1, 102, KM_W - 2, 1, 255, t.divider[0], t.divider[1], t.divider[2]);

        st.row_toggle_rects.clear();
        st.row_dots_rects.clear();
        st.menu_edit_rect = None;
        st.menu_del_rect = None;

        // =====================================================================
        // Contenido principal: Lista unificada o Tester
        // =====================================================================
        match st.view {
            KmView::List => {
                surf.draw_text(
                    "Teclas y accesos directos",
                    24,
                    114,
                    360,
                    26,
                    font_sec,
                    t.text[0],
                    t.text[1],
                    t.text[2],
                    (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
                );

                let entries = build_filtered_entries(st);
                let visible_rows = 8usize;
                let total = entries.len();
                let max_scroll = total.saturating_sub(visible_rows);
                if st.scroll > max_scroll {
                    st.scroll = max_scroll;
                }

                if total == 0 {
                    surf.fill_rounded_rect(22, 152, KM_W - 44, 420, 8, 255, t.row_bg[0], t.row_bg[1], t.row_bg[2]);
                    let empty_msg = if st.search_query.is_empty() {
                        "No hay reasignaciones todavía. Pulsa «+ Nuevo» para crear una."
                    } else {
                        "No se encontraron reasignaciones que coincidan con tu búsqueda."
                    };
                    surf.draw_text(
                        empty_msg,
                        36,
                        152,
                        KM_W - 72,
                        420,
                        font_sub,
                        t.text_muted[0],
                        t.text_muted[1],
                        t.text_muted[2],
                        (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
                    );
                } else {
                    for (slot, &entry) in entries
                        .iter()
                        .skip(st.scroll)
                        .take(visible_rows)
                        .enumerate()
                    {
                        let ry = 148 + (slot as i32) * 56;
                        let rh = 50;
                        let row_hov = st.hovered == KmHit::RowToggle(entry)
                            || st.hovered == KmHit::RowDots(entry);

                        if row_hov {
                            surf.fill_rounded_rect(
                                18,
                                ry,
                                KM_W - 44,
                                rh,
                                6,
                                255,
                                t.row_hover[0],
                                t.row_hover[1],
                                t.row_hover[2],
                            );
                        }
                        // Separador inferior sutil como en PowerToys
                        surf.fill_rect(
                            22,
                            ry + rh + 2,
                            KM_W - 52,
                            1,
                            200,
                            t.divider[0],
                            t.divider[1],
                            t.divider[2],
                        );

                        let (src_pills, dst_pills, scope_tag, is_enabled) = match entry {
                            UnifiedRef::Remap(i) => {
                                let r = &st.config.key_remaps[i];
                                let src = vec![vk_name(r.from_vk)];
                                let dst = if r.disabled {
                                    vec!["Desactivada".to_string()]
                                } else if let Some(txt) = &r.to_text {
                                    vec![format!("\"{}\"", truncate_str(txt, 18))]
                                } else {
                                    combo_pills(r.to_mods, r.to_vk)
                                };
                                (src, dst, Some("Solo".to_string()), r.enabled)
                            }
                            UnifiedRef::Macro(i) => {
                                let m = &st.config.key_macros[i];
                                let mut src = combo_pills(m.trigger_mods, m.trigger_vk);
                                if m.chord_vk != 0 {
                                    src.push("›".to_string());
                                    src.extend(combo_pills(m.chord_mods, m.chord_vk));
                                }
                                let dst = if let Some(txt) = &m.output_text {
                                    vec![format!("\"{}\"", truncate_str(txt, 20))]
                                } else if m.steps.len() == 1 {
                                    combo_pills(m.steps[0].mods, m.steps[0].vk)
                                } else {
                                    let mut v = Vec::new();
                                    for (si, step) in m.steps.iter().take(3).enumerate() {
                                        if si > 0 {
                                            v.push("›".to_string());
                                        }
                                        v.push(format_combo(step.mods, step.vk));
                                    }
                                    if m.steps.len() > 3 {
                                        v.push(format!("+{}", m.steps.len() - 3));
                                    }
                                    v
                                };
                                let scope = m
                                    .target_app
                                    .as_deref()
                                    .filter(|s| !s.trim().is_empty())
                                    .map(normalize_exe_name);
                                (src, dst, scope, m.enabled)
                            }
                        };

                        let mut cx = 24;
                        let py = ry + 12;
                        let max_x = KM_W - 225;

                        // Cápsulas origen
                        for p in &src_pills {
                            if p == "›" {
                                surf.draw_text("›", cx, py, 14, 26, font_sub, t.text_muted[0], t.text_muted[1], t.text_muted[2], (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);
                                cx += 16;
                                continue;
                            }
                            if cx + 40 > max_x {
                                break;
                            }
                            let w = draw_keycap(
                                &mut surf,
                                cx,
                                py,
                                p,
                                font_pill,
                                t.keycap_bg,
                                t.keycap_border,
                                t.keycap_text,
                            );
                            cx += w + 6;
                        }

                        // Texto "se asigna a"
                        if cx + 82 < max_x {
                            surf.draw_text(
                                "se asigna a",
                                cx + 2,
                                ry,
                                78,
                                rh,
                                font_sub,
                                t.text_secondary[0],
                                t.text_secondary[1],
                                t.text_secondary[2],
                                (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
                            );
                            cx += 82;
                        }

                        // Cápsulas destino (tintadas con el color de acento de Windows)
                        let (p_bg, p_bd, p_fg) = if is_enabled {
                            (t.accent_pill_bg, t.accent_pill_border, t.accent_pill_text)
                        } else {
                            (t.surface, t.border, t.text_muted)
                        };
                        for p in &dst_pills {
                            if p == "›" {
                                surf.draw_text("›", cx, py, 14, 26, font_sub, t.text_muted[0], t.text_muted[1], t.text_muted[2], (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);
                                cx += 16;
                                continue;
                            }
                            let est = estimate_pill_width(p);
                            if cx + est > max_x {
                                break;
                            }
                            let w = draw_keycap(&mut surf, cx, py, p, font_pill, p_bg, p_bd, p_fg);
                            cx += w + 6;
                        }

                        // Etiqueta de alcance ("Solo" / "notepad.exe")
                        if let Some(tag) = scope_tag {
                            let est = estimate_pill_width(&tag);
                            if cx + est <= max_x + 12 {
                                surf.draw_text(
                                    &tag,
                                    cx + 4,
                                    ry,
                                    est,
                                    rh,
                                    font_pill,
                                    t.text_muted[0],
                                    t.text_muted[1],
                                    t.text_muted[2],
                                    (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
                                );
                            }
                        }

                        // Derecha: "Activado"/"Desactivado" + Toggle switch + "•••"
                        let status_lbl = if is_enabled { "Activado" } else { "Desactivado" };
                        surf.draw_text(
                            status_lbl,
                            KM_W - 216,
                            ry,
                            86,
                            rh,
                            font_sub,
                            if is_enabled { t.text_secondary[0] } else { t.text_muted[0] },
                            if is_enabled { t.text_secondary[1] } else { t.text_muted[1] },
                            if is_enabled { t.text_secondary[2] } else { t.text_muted[2] },
                            (DT_RIGHT | DT_VCENTER | DT_SINGLELINE).0,
                        );

                        let tgl_rc = RECT {
                            left: KM_W - 120,
                            top: ry + 14,
                            right: KM_W - 76,
                            bottom: ry + 36,
                        };
                        draw_toggle_switch(
                            &mut surf,
                            tgl_rc,
                            is_enabled,
                            st.hovered == KmHit::RowToggle(entry),
                            &t,
                        );
                        st.row_toggle_rects.push((entry, tgl_rc));

                        let dots_rc = RECT {
                            left: KM_W - 66,
                            top: ry + 10,
                            right: KM_W - 34,
                            bottom: ry + 40,
                        };
                        if st.hovered == KmHit::RowDots(entry) {
                            surf.fill_rounded_rect(
                                dots_rc.left,
                                dots_rc.top,
                                dots_rc.right - dots_rc.left,
                                dots_rc.bottom - dots_rc.top,
                                5,
                                255,
                                t.surface_hover[0],
                                t.surface_hover[1],
                                t.surface_hover[2],
                            );
                        }
                        surf.draw_text(
                            "•••",
                            dots_rc.left,
                            dots_rc.top,
                            dots_rc.right - dots_rc.left,
                            dots_rc.bottom - dots_rc.top,
                            font_btn,
                            t.text_secondary[0],
                            t.text_secondary[1],
                            t.text_secondary[2],
                            (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
                        );
                        st.row_dots_rects.push((entry, dots_rc));
                    }

                    if total > visible_rows {
                        draw_scrollbar(&mut surf, KM_W - 16, 150, 444, st.scroll, total, visible_rows, &t);
                    }
                }
            }
            KmView::Tester => {
                surf.fill_rounded_rect(24, 120, KM_W - 48, 220, 10, 255, t.surface[0], t.surface[1], t.surface[2]);
                surf.draw_rounded_rect_outline(24, 120, KM_W - 48, 220, 10, 180, t.accent[0], t.accent[1], t.accent[2]);

                if let Some(info) = &st.last_tested {
                    surf.fill_rounded_rect(44, 140, 240, 30, 6, 255, t.accent[0], t.accent[1], t.accent[2]);
                    surf.draw_text(
                        "✓ Tecla interceptada (aislada)",
                        44,
                        140,
                        240,
                        30,
                        font_btn,
                        t.accent_text_on[0],
                        t.accent_text_on[1],
                        t.accent_text_on[2],
                        (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
                    );

                    let combo = format_combo(info.mods, info.vk);
                    surf.draw_text(
                        &info.name,
                        44,
                        186,
                        KM_W - 88,
                        44,
                        font_big,
                        t.text[0],
                        t.text[1],
                        t.text[2],
                        (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
                    );
                    surf.draw_text(
                        &format!(
                            "Combinación: {}   |   VK: 0x{:02X} ({})   |   Scan: 0x{:04X}   |   Extendida: {}",
                            combo,
                            info.vk,
                            info.vk,
                            info.scan,
                            if info.extended { "Sí" } else { "No" }
                        ),
                        44,
                        252,
                        KM_W - 88,
                        28,
                        font_sub,
                        t.text_secondary[0],
                        t.text_secondary[1],
                        t.text_secondary[2],
                        (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
                    );
                } else {
                    surf.draw_text(
                        "Presiona cualquier tecla para probarla sin ejecutar su acción en Windows...",
                        44,
                        120,
                        KM_W - 88,
                        220,
                        font_title,
                        t.text_secondary[0],
                        t.text_secondary[1],
                        t.text_secondary[2],
                        (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
                    );
                }

                surf.fill_rounded_rect(24, 358, KM_W - 48, 224, 8, 255, t.row_bg[0], t.row_bg[1], t.row_bg[2]);
                surf.draw_text(
                    "Historial reciente:",
                    40,
                    372,
                    200,
                    26,
                    font_btn,
                    t.text_secondary[0],
                    t.text_secondary[1],
                    t.text_secondary[2],
                    (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
                );
                let hist_line = if st.tester_history.is_empty() {
                    "(Vacío)".to_string()
                } else {
                    st.tester_history.join("   ·   ")
                };
                surf.draw_text(
                    &hist_line,
                    40,
                    410,
                    KM_W - 80,
                    120,
                    font_sub,
                    t.text[0],
                    t.text[1],
                    t.text[2],
                    (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
                );
            }
        }

        // =====================================================================
        // Menú flotante de los 3 puntitos (Editar / Eliminar)
        // =====================================================================
        if let Some((entry, mrc)) = st.open_menu {
            surf.fill_rounded_rect(
                mrc.left,
                mrc.top,
                mrc.right - mrc.left,
                mrc.bottom - mrc.top,
                8,
                252,
                t.surface[0],
                t.surface[1],
                t.surface[2],
            );
            surf.draw_rounded_rect_outline(
                mrc.left,
                mrc.top,
                mrc.right - mrc.left,
                mrc.bottom - mrc.top,
                8,
                210,
                t.border[0],
                t.border[1],
                t.border[2],
            );

            let edit_rc = RECT {
                left: mrc.left + 6,
                top: mrc.top + 6,
                right: mrc.right - 6,
                bottom: mrc.top + 36,
            };
            let del_rc = RECT {
                left: mrc.left + 6,
                top: mrc.top + 40,
                right: mrc.right - 6,
                bottom: mrc.top + 70,
            };

            if st.hovered == KmHit::MenuEdit(entry) {
                surf.fill_rounded_rect(
                    edit_rc.left,
                    edit_rc.top,
                    edit_rc.right - edit_rc.left,
                    edit_rc.bottom - edit_rc.top,
                    5,
                    255,
                    t.surface_hover[0],
                    t.surface_hover[1],
                    t.surface_hover[2],
                );
            }
            surf.draw_text(
                "Editar",
                edit_rc.left + 10,
                edit_rc.top,
                edit_rc.right - edit_rc.left - 16,
                edit_rc.bottom - edit_rc.top,
                font_sub,
                t.text[0],
                t.text[1],
                t.text[2],
                (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
            );

            if st.hovered == KmHit::MenuDelete(entry) {
                surf.fill_rounded_rect(
                    del_rc.left,
                    del_rc.top,
                    del_rc.right - del_rc.left,
                    del_rc.bottom - del_rc.top,
                    5,
                    255,
                    185,
                    48,
                    56,
                );
            }
            let del_fg = if st.hovered == KmHit::MenuDelete(entry) {
                [255, 255, 255]
            } else {
                [235, 105, 112]
            };
            surf.draw_text(
                "Eliminar",
                del_rc.left + 10,
                del_rc.top,
                del_rc.right - del_rc.left - 16,
                del_rc.bottom - del_rc.top,
                font_sub,
                del_fg[0],
                del_fg[1],
                del_fg[2],
                (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
            );

            st.menu_edit_rect = Some((entry, edit_rc));
            st.menu_del_rect = Some((entry, del_rc));
        }

        // =====================================================================
        // Diálogo Modal integrado (+ Nuevo / Editar)
        // =====================================================================
        if st.modal.is_some() {
            // Oscurecer fondo
            surf.fill_rounded_rect(0, 0, KM_W, KM_H, 10, 145, 0, 0, 0);

            let mw = 680;
            let mh = 370;
            let mx = (KM_W - mw) / 2;
            let my = (KM_H - mh) / 2;

            surf.fill_rounded_rect(mx, my, mw, mh, 10, 255, t.bg[0], t.bg[1], t.bg[2]);
            surf.draw_rounded_rect_outline(mx, my, mw, mh, 10, 220, t.border[0], t.border[1], t.border[2]);

            let (is_edit, kind) = {
                let m = st.modal.as_ref().unwrap();
                (m.editing.is_some(), m.kind)
            };
            surf.draw_text(
                if is_edit {
                    "Editar reasignación"
                } else {
                    "Nueva reasignación"
                },
                mx + 24,
                my + 18,
                320,
                28,
                font_title,
                t.text[0],
                t.text[1],
                t.text[2],
                (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
            );

            // Selector de tipo (Remapear tecla | Acceso directo / Macro)
            st.m_kind_single = RECT {
                left: mx + 24,
                top: my + 58,
                right: mx + 224,
                bottom: my + 90,
            };
            st.m_kind_shortcut = RECT {
                left: mx + 234,
                top: my + 58,
                right: mx + 464,
                bottom: my + 90,
            };
            draw_chip_btn(
                &mut surf,
                st.m_kind_single,
                "Remapear tecla",
                kind == ModalRuleKind::SingleKey,
                st.hovered == KmHit::ModalKindSingle,
                &t,
            );
            draw_chip_btn(
                &mut surf,
                st.m_kind_shortcut,
                "Acceso directo / Macro",
                kind == ModalRuleKind::ShortcutMacro,
                st.hovered == KmHit::ModalKindShortcut,
                &t,
            );

            let draw_field = |surf: &mut AlphaSurface,
                              rc: RECT,
                              txt: &str,
                              active: bool,
                              hov: bool,
                              left_align: bool| {
                let bg = if active {
                    t.accent_pill_bg
                } else if hov {
                    t.surface_hover
                } else {
                    t.surface
                };
                let bd = if active { t.accent } else { t.border };
                surf.fill_rounded_rect(rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, 6, 255, bg[0], bg[1], bg[2]);
                surf.draw_rounded_rect_outline(rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top, 6, if active { 240 } else { 170 }, bd[0], bd[1], bd[2]);
                let align = if left_align {
                    (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0
                } else {
                    (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0
                };
                surf.draw_text(
                    txt,
                    rc.left + 10,
                    rc.top,
                    rc.right - rc.left - 20,
                    rc.bottom - rc.top,
                    font_btn,
                    t.text[0],
                    t.text[1],
                    t.text[2],
                    align,
                );
            };

            let m = st.modal.as_ref().unwrap();
            match m.kind {
                ModalRuleKind::SingleKey => {
                    surf.draw_text("Tecla física origen:", mx + 24, my + 106, 200, 22, font_sub, t.text_secondary[0], t.text_secondary[1], t.text_secondary[2], (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);
                    surf.draw_text("Acción de destino:", mx + 256, my + 106, 260, 22, font_sub, t.text_secondary[0], t.text_secondary[1], t.text_secondary[2], (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0);

                    st.m_from = RECT { left: mx + 24, top: my + 132, right: mx + 216, bottom: my + 170 };
                    st.m_remap_mode = RECT { left: mx + 256, top: my + 132, right: mx + 410, bottom: my + 170 };
                    st.m_to = RECT { left: mx + 420, top: my + 132, right: mx + mw - 24, bottom: my + 170 };

                    let from_txt = if st.capture_slot == Some(CaptureSlot::RemapFrom) {
                        "Presiona tecla...".to_string()
                    } else {
                        vk_name(m.from_vk)
                    };
                    draw_field(&mut surf, st.m_from, &from_txt, st.capture_slot == Some(CaptureSlot::RemapFrom), st.hovered == KmHit::ModalCaptureFrom, false);
                    surf.draw_text("→", mx + 216, my + 132, 40, 38, font_title, t.text_secondary[0], t.text_secondary[1], t.text_secondary[2], (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0);
                    draw_field(&mut surf, st.m_remap_mode, m.remap_mode.label(), false, st.hovered == KmHit::ModalCycleRemapMode, false);

                    match m.remap_mode {
                        RemapTargetMode::Key => {
                            let txt = if st.capture_slot == Some(CaptureSlot::RemapToKey) {
                                "Presiona tecla...".to_string()
                            } else {
                                vk_name(m.to_vk)
                            };
                            draw_field(&mut surf, st.m_to, &txt, st.capture_slot == Some(CaptureSlot::RemapToKey), st.hovered == KmHit::ModalCaptureTo, false);
                        }
                        RemapTargetMode::Shortcut => {
                            let txt = if st.capture_slot == Some(CaptureSlot::RemapToCombo) {
                                "Presiona atajo...".to_string()
                            } else {
                                format_combo(m.to_mods, m.to_vk)
                            };
                            draw_field(&mut surf, st.m_to, &txt, st.capture_slot == Some(CaptureSlot::RemapToCombo), st.hovered == KmHit::ModalCaptureTo, false);
                        }
                        RemapTargetMode::UnicodeText => {
                            let foc = st.focused_text == Some(TextFieldFocus::ModalRemapText);
                            let txt = if m.remap_text.is_empty() && !foc {
                                "Escribe texto Unicode...".to_string()
                            } else if foc {
                                format!("{}|", m.remap_text)
                            } else {
                                m.remap_text.clone()
                            };
                            draw_field(&mut surf, st.m_to, &txt, foc, st.hovered == KmHit::ModalRemapTextInput, true);
                        }
                        RemapTargetMode::Disable => {
                            draw_field(&mut surf, st.m_to, "Desactivar tecla (nulo)", false, false, false);
                        }
                    }

                    surf.draw_text(
                        "La grabación aísla el teclado para evitar que Windows ejecute la tecla mientras la capturas.",
                        mx + 24,
                        my + 204,
                        mw - 48,
                        28,
                        font_sub,
                        t.text_muted[0],
                        t.text_muted[1],
                        t.text_muted[2],
                        (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
                    );
                }
                ModalRuleKind::ShortcutMacro => {
                    st.m_trig = RECT { left: mx + 24, top: my + 112, right: mx + 228, bottom: my + 148 };
                    st.m_chord = RECT { left: mx + 238, top: my + 112, right: mx + 416, bottom: my + 148 };
                    st.m_clear_chord = RECT { left: mx + 420, top: my + 112, right: mx + 452, bottom: my + 148 };
                    st.m_app = RECT { left: mx + 462, top: my + 112, right: mx + mw - 24, bottom: my + 148 };

                    let trig_txt = if st.capture_slot == Some(CaptureSlot::MacroTrigger) {
                        "Presiona atajo...".to_string()
                    } else {
                        format_combo(m.trig_mods, m.trig_vk)
                    };
                    draw_field(&mut surf, st.m_trig, &trig_txt, st.capture_slot == Some(CaptureSlot::MacroTrigger), st.hovered == KmHit::ModalCaptureTrigger, false);

                    let chord_txt = if st.capture_slot == Some(CaptureSlot::MacroChord) {
                        "2º paso acorde...".to_string()
                    } else if m.chord_vk != 0 {
                        format_combo(m.chord_mods, m.chord_vk)
                    } else {
                        "+ Acorde (opc.)".to_string()
                    };
                    draw_field(&mut surf, st.m_chord, &chord_txt, st.capture_slot == Some(CaptureSlot::MacroChord), st.hovered == KmHit::ModalCaptureChord, false);
                    draw_field(&mut surf, st.m_clear_chord, "×", false, st.hovered == KmHit::ModalClearChord, false);

                    let app_foc = st.focused_text == Some(TextFieldFocus::ModalMacroApp);
                    let app_txt = if m.target_app.is_empty() && !app_foc {
                        "App: Global (.exe)".to_string()
                    } else if app_foc {
                        format!("{}|", m.target_app)
                    } else {
                        m.target_app.clone()
                    };
                    draw_field(&mut surf, st.m_app, &app_txt, app_foc, st.hovered == KmHit::ModalAppInput, true);

                    st.m_macro_mode = RECT { left: mx + 24, top: my + 162, right: mx + 172, bottom: my + 198 };
                    st.m_step = RECT { left: mx + 182, top: my + 162, right: mx + 362, bottom: my + 198 };
                    st.m_clear_steps = RECT { left: mx + 372, top: my + 162, right: mx + 462, bottom: my + 198 };
                    st.m_macro_text = RECT { left: mx + 182, top: my + 162, right: mx + mw - 24, bottom: my + 198 };

                    draw_field(
                        &mut surf,
                        st.m_macro_mode,
                        match m.macro_mode {
                            MacroOutputMode::Sequence => "Salida: Teclas",
                            MacroOutputMode::UnicodeText => "Salida: Texto",
                        },
                        false,
                        st.hovered == KmHit::ModalToggleMacroMode,
                        false,
                    );

                    match m.macro_mode {
                        MacroOutputMode::Sequence => {
                            let step_txt = if st.capture_slot == Some(CaptureSlot::MacroStep) {
                                "Presiona paso...".to_string()
                            } else {
                                "+ Añadir paso".to_string()
                            };
                            draw_field(&mut surf, st.m_step, &step_txt, st.capture_slot == Some(CaptureSlot::MacroStep), st.hovered == KmHit::ModalCaptureStep, false);
                            draw_field(&mut surf, st.m_clear_steps, "Limpiar", false, st.hovered == KmHit::ModalClearSteps, false);

                            let seq = if m.steps.is_empty() {
                                "(Sin pasos aún)".to_string()
                            } else {
                                m.steps
                                    .iter()
                                    .map(|s| format_combo(s.mods, s.vk))
                                    .collect::<Vec<_>>()
                                    .join("  ›  ")
                            };
                            surf.fill_rounded_rect(mx + 24, my + 214, mw - 48, 38, 6, 255, t.surface[0], t.surface[1], t.surface[2]);
                            surf.draw_text(
                                &format!("Secuencia:  {}", seq),
                                mx + 36,
                                my + 214,
                                mw - 72,
                                38,
                                font_sub,
                                t.accent_pill_text[0],
                                t.accent_pill_text[1],
                                t.accent_pill_text[2],
                                (DT_LEFT | DT_VCENTER | DT_SINGLELINE).0,
                            );
                        }
                        MacroOutputMode::UnicodeText => {
                            let foc = st.focused_text == Some(TextFieldFocus::ModalMacroText);
                            let txt = if m.macro_text.is_empty() && !foc {
                                "Escribe el texto Unicode a inyectar...".to_string()
                            } else if foc {
                                format!("{}|", m.macro_text)
                            } else {
                                m.macro_text.clone()
                            };
                            draw_field(&mut surf, st.m_macro_text, &txt, foc, st.hovered == KmHit::ModalMacroTextInput, true);
                        }
                    }
                }
            }

            // Botones Guardar / Cancelar del modal
            st.m_cancel = RECT {
                left: mx + mw - 236,
                top: my + mh - 56,
                right: mx + mw - 134,
                bottom: my + mh - 20,
            };
            st.m_save = RECT {
                left: mx + mw - 124,
                top: my + mh - 56,
                right: mx + mw - 24,
                bottom: my + mh - 20,
            };
            draw_field(&mut surf, st.m_cancel, "Cancelar", false, st.hovered == KmHit::ModalCancelBtn, false);
            let sv_bg = if st.hovered == KmHit::ModalSaveBtn {
                t.accent_hover
            } else {
                t.accent
            };
            surf.fill_rounded_rect(
                st.m_save.left,
                st.m_save.top,
                st.m_save.right - st.m_save.left,
                st.m_save.bottom - st.m_save.top,
                6,
                255,
                sv_bg[0],
                sv_bg[1],
                sv_bg[2],
            );
            surf.draw_text(
                "Guardar",
                st.m_save.left,
                st.m_save.top,
                st.m_save.right - st.m_save.left,
                st.m_save.bottom - st.m_save.top,
                font_btn,
                t.accent_text_on[0],
                t.accent_text_on[1],
                t.accent_text_on[2],
                (DT_CENTER | DT_VCENTER | DT_SINGLELINE).0,
            );
        }

        unsafe {
            let _ = DeleteObject(font_title);
            let _ = DeleteObject(font_sec);
            let _ = DeleteObject(font_btn);
            let _ = DeleteObject(font_pill);
            let _ = DeleteObject(font_sub);
            let _ = DeleteObject(font_big);
        }

        surf.present(st.hwnd, st.win_x, st.win_y);
    });
}

fn hit_test_km(st: &KmEditorState, x: i32, y: i32) -> KmHit {
    let in_rc = |rc: &RECT| x >= rc.left && x <= rc.right && y >= rc.top && y <= rc.bottom;

    // Si hay modal abierto, solo los controles del modal responden
    if let Some(m) = &st.modal {
        if in_rc(&st.m_kind_single) {
            return KmHit::ModalKindSingle;
        }
        if in_rc(&st.m_kind_shortcut) {
            return KmHit::ModalKindShortcut;
        }
        if in_rc(&st.m_save) {
            return KmHit::ModalSaveBtn;
        }
        if in_rc(&st.m_cancel) {
            return KmHit::ModalCancelBtn;
        }
        match m.kind {
            ModalRuleKind::SingleKey => {
                if in_rc(&st.m_from) {
                    return KmHit::ModalCaptureFrom;
                }
                if in_rc(&st.m_remap_mode) {
                    return KmHit::ModalCycleRemapMode;
                }
                if in_rc(&st.m_to) {
                    return match m.remap_mode {
                        RemapTargetMode::Key | RemapTargetMode::Shortcut => KmHit::ModalCaptureTo,
                        RemapTargetMode::UnicodeText => KmHit::ModalRemapTextInput,
                        RemapTargetMode::Disable => KmHit::None,
                    };
                }
            }
            ModalRuleKind::ShortcutMacro => {
                if in_rc(&st.m_trig) {
                    return KmHit::ModalCaptureTrigger;
                }
                if in_rc(&st.m_chord) {
                    return KmHit::ModalCaptureChord;
                }
                if in_rc(&st.m_clear_chord) {
                    return KmHit::ModalClearChord;
                }
                if in_rc(&st.m_app) {
                    return KmHit::ModalAppInput;
                }
                if in_rc(&st.m_macro_mode) {
                    return KmHit::ModalToggleMacroMode;
                }
                match m.macro_mode {
                    MacroOutputMode::Sequence => {
                        if in_rc(&st.m_step) {
                            return KmHit::ModalCaptureStep;
                        }
                        if in_rc(&st.m_clear_steps) {
                            return KmHit::ModalClearSteps;
                        }
                    }
                    MacroOutputMode::UnicodeText => {
                        if in_rc(&st.m_macro_text) {
                            return KmHit::ModalMacroTextInput;
                        }
                    }
                }
            }
        }
        return KmHit::None;
    }

    // Menú flotante de los 3 puntitos tiene prioridad sobre las filas
    if let Some((entry, rc)) = st.menu_edit_rect {
        if in_rc(&rc) {
            return KmHit::MenuEdit(entry);
        }
    }
    if let Some((entry, rc)) = st.menu_del_rect {
        if in_rc(&rc) {
            return KmHit::MenuDelete(entry);
        }
    }

    if in_rc(&st.close_rect) {
        return KmHit::CloseBtn;
    }
    if !st.search_query.is_empty() && in_rc(&st.clear_search_rect) {
        return KmHit::ClearSearch;
    }
    if in_rc(&st.search_rect) {
        return KmHit::SearchInput;
    }
    if in_rc(&st.new_btn_rect) {
        return KmHit::NewBtn;
    }
    if in_rc(&st.filter_rect) {
        return KmHit::FilterBtn;
    }
    if in_rc(&st.tester_rect) {
        return KmHit::TesterBtn;
    }
    if in_rc(&st.global_toggle_rect) {
        return KmHit::GlobalEngineToggle;
    }

    if st.view == KmView::List {
        for &(entry, ref rc) in &st.row_toggle_rects {
            if in_rc(rc) {
                return KmHit::RowToggle(entry);
            }
        }
        for &(entry, ref rc) in &st.row_dots_rects {
            if in_rc(rc) {
                return KmHit::RowDots(entry);
            }
        }
    }

    KmHit::None
}

fn open_edit_modal(st: &mut KmEditorState, entry: UnifiedRef) {
    let mut draft = ModalDraft::default();
    draft.editing = Some(entry);
    match entry {
        UnifiedRef::Remap(i) => {
            if let Some(r) = st.config.key_remaps.get(i) {
                draft.kind = ModalRuleKind::SingleKey;
                draft.from_vk = r.from_vk;
                if r.disabled {
                    draft.remap_mode = RemapTargetMode::Disable;
                } else if let Some(txt) = &r.to_text {
                    draft.remap_mode = RemapTargetMode::UnicodeText;
                    draft.remap_text = txt.clone();
                } else if r.to_mods != 0 {
                    draft.remap_mode = RemapTargetMode::Shortcut;
                    draft.to_mods = r.to_mods;
                    draft.to_vk = r.to_vk;
                } else {
                    draft.remap_mode = RemapTargetMode::Key;
                    draft.to_vk = r.to_vk;
                }
            }
        }
        UnifiedRef::Macro(i) => {
            if let Some(m) = st.config.key_macros.get(i) {
                draft.kind = ModalRuleKind::ShortcutMacro;
                draft.trig_mods = m.trigger_mods;
                draft.trig_vk = m.trigger_vk;
                draft.chord_mods = m.chord_mods;
                draft.chord_vk = m.chord_vk;
                draft.target_app = m.target_app.clone().unwrap_or_default();
                if let Some(txt) = &m.output_text {
                    draft.macro_mode = MacroOutputMode::UnicodeText;
                    draft.macro_text = txt.clone();
                } else {
                    draft.macro_mode = MacroOutputMode::Sequence;
                    draft.steps = m.steps.clone();
                }
            }
        }
    }
    st.modal = Some(draft);
    st.open_menu = None;
}

fn save_modal_draft(st: &mut KmEditorState) -> bool {
    let Some(m) = st.modal.take() else {
        return false;
    };
    let prev_enabled = match m.editing {
        Some(UnifiedRef::Remap(i)) => st.config.key_remaps.get(i).map(|r| r.enabled).unwrap_or(true),
        Some(UnifiedRef::Macro(i)) => st.config.key_macros.get(i).map(|r| r.enabled).unwrap_or(true),
        None => true,
    };

    // Si estaba editando y cambió de tipo o posición, remover el antiguo primero
    if let Some(ed) = m.editing {
        match ed {
            UnifiedRef::Remap(i) if i < st.config.key_remaps.len() => {
                st.config.key_remaps.remove(i);
            }
            UnifiedRef::Macro(i) if i < st.config.key_macros.len() => {
                st.config.key_macros.remove(i);
            }
            _ => {}
        }
    }

    match m.kind {
        ModalRuleKind::SingleKey => {
            let new_rule = match m.remap_mode {
                RemapTargetMode::Key => {
                    if m.from_vk != 0 && m.to_vk != 0 && m.from_vk != m.to_vk {
                        Some(KeyRemap {
                            from_vk: m.from_vk,
                            to_vk: m.to_vk,
                            to_mods: 0,
                            disabled: false,
                            to_text: None,
                            enabled: prev_enabled,
                        })
                    } else {
                        None
                    }
                }
                RemapTargetMode::Shortcut => {
                    if m.from_vk != 0 && m.to_vk != 0 {
                        Some(KeyRemap {
                            from_vk: m.from_vk,
                            to_vk: m.to_vk,
                            to_mods: m.to_mods,
                            disabled: false,
                            to_text: None,
                            enabled: prev_enabled,
                        })
                    } else {
                        None
                    }
                }
                RemapTargetMode::UnicodeText => {
                    if m.from_vk != 0 && !m.remap_text.is_empty() {
                        Some(KeyRemap {
                            from_vk: m.from_vk,
                            to_vk: 0,
                            to_mods: 0,
                            disabled: false,
                            to_text: Some(m.remap_text),
                            enabled: prev_enabled,
                        })
                    } else {
                        None
                    }
                }
                RemapTargetMode::Disable => {
                    if m.from_vk != 0 {
                        Some(KeyRemap {
                            from_vk: m.from_vk,
                            to_vk: 0,
                            to_mods: 0,
                            disabled: true,
                            to_text: None,
                            enabled: prev_enabled,
                        })
                    } else {
                        None
                    }
                }
            };
            if let Some(rule) = new_rule {
                st.config.key_remaps.retain(|r| r.from_vk != rule.from_vk);
                st.config.key_remaps.push(rule);
                persist_and_sync(st);
                return true;
            }
        }
        ModalRuleKind::ShortcutMacro => {
            let app_opt = {
                let n = normalize_exe_name(&m.target_app);
                if n.is_empty() { None } else { Some(n) }
            };
            let binding = match m.macro_mode {
                MacroOutputMode::Sequence if !m.steps.is_empty() && m.trig_vk != 0 => {
                    Some(MacroBinding {
                        trigger_mods: m.trig_mods,
                        trigger_vk: m.trig_vk,
                        chord_mods: m.chord_mods,
                        chord_vk: m.chord_vk,
                        target_app: app_opt,
                        steps: m.steps,
                        output_text: None,
                        enabled: prev_enabled,
                    })
                }
                MacroOutputMode::UnicodeText if !m.macro_text.is_empty() && m.trig_vk != 0 => {
                    Some(MacroBinding {
                        trigger_mods: m.trig_mods,
                        trigger_vk: m.trig_vk,
                        chord_mods: m.chord_mods,
                        chord_vk: m.chord_vk,
                        target_app: app_opt,
                        steps: Vec::new(),
                        output_text: Some(m.macro_text),
                        enabled: prev_enabled,
                    })
                }
                _ => None,
            };
            if let Some(b) = binding {
                st.config.key_macros.retain(|x| {
                    !(x.trigger_vk == b.trigger_vk
                        && x.trigger_mods == b.trigger_mods
                        && x.chord_vk == b.chord_vk
                        && x.chord_mods == b.chord_mods
                        && x.target_app.as_deref().map(normalize_exe_name)
                            == b.target_app.as_deref().map(normalize_exe_name))
                });
                st.config.key_macros.push(b);
                persist_and_sync(st);
                return true;
            }
        }
    }
    false
}

unsafe extern "system" fn km_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_KM_TESTER_EVENT => {
            let vk = wparam.0 as u16;
            let packed = lparam.0 as u32;
            let scan = packed & 0xFFFF;
            let extended = ((packed >> 16) & 1) != 0;
            let mods = (packed >> 17) & 0xF;
            KM_EDITOR.with(|c| {
                if let Some(st) = c.borrow_mut().as_mut() {
                    let name = vk_name(vk);
                    let entry = format!("{} (0x{:02X})", name, vk);
                    st.tester_history.insert(0, entry);
                    st.tester_history.truncate(8);
                    st.last_tested = Some(TesterKeyInfo {
                        name,
                        vk,
                        scan,
                        extended,
                        mods,
                    });
                }
            });
            render_km_editor();
            LRESULT(0)
        }
        WM_KM_CAPTURE_EVENT => {
            let vk = wparam.0 as u16;
            let mods = lparam.0 as u32;
            remove_temp_capture_hook();
            KM_EDITOR.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return };
                let Some(m) = st.modal.as_mut() else {
                    st.capture_slot = None;
                    return;
                };
                match st.capture_slot.take() {
                    Some(CaptureSlot::RemapFrom) => m.from_vk = vk,
                    Some(CaptureSlot::RemapToKey) => {
                        m.to_mods = 0;
                        m.to_vk = vk;
                    }
                    Some(CaptureSlot::RemapToCombo) => {
                        m.to_mods = mods;
                        m.to_vk = vk;
                    }
                    Some(CaptureSlot::MacroTrigger) => {
                        m.trig_mods = mods;
                        m.trig_vk = vk;
                    }
                    Some(CaptureSlot::MacroChord) => {
                        m.chord_mods = mods;
                        m.chord_vk = vk;
                    }
                    Some(CaptureSlot::MacroStep) => {
                        if m.steps.len() < 16 {
                            m.steps.push(MacroStep { mods, vk });
                        }
                    }
                    None => {}
                }
            });
            render_km_editor();
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as u16) as i16;
            KM_EDITOR.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return };
                if st.modal.is_some() || st.view != KmView::List {
                    return;
                }
                st.open_menu = None;
                let total = build_filtered_entries(st).len();
                let max_scroll = total.saturating_sub(8);
                if delta < 0 {
                    st.scroll = (st.scroll + 1).min(max_scroll);
                } else if delta > 0 {
                    st.scroll = st.scroll.saturating_sub(1);
                }
            });
            render_km_editor();
            LRESULT(0)
        }
        WM_CHAR => {
            let ch = wparam.0 as u32;
            let mut changed = false;
            KM_EDITOR.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return };
                let Some(field) = st.focused_text else { return };
                let target_opt: Option<&mut String> = match field {
                    TextFieldFocus::Search => Some(&mut st.search_query),
                    TextFieldFocus::ModalRemapText => st.modal.as_mut().map(|m| &mut m.remap_text),
                    TextFieldFocus::ModalMacroApp => st.modal.as_mut().map(|m| &mut m.target_app),
                    TextFieldFocus::ModalMacroText => st.modal.as_mut().map(|m| &mut m.macro_text),
                };
                if let Some(target) = target_opt {
                    if ch == 8 {
                        target.pop();
                        changed = true;
                    } else if ch == 13 || ch == 27 {
                        st.focused_text = None;
                        changed = true;
                    } else if ch >= 32 {
                        if let Some(c) = char::from_u32(ch) {
                            if target.chars().count() < 120 {
                                target.push(c);
                                changed = true;
                            }
                        }
                    }
                }
            });
            if changed {
                render_km_editor();
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let changed = KM_EDITOR.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else {
                    return false;
                };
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
                let Some(st) = borrow.as_mut() else {
                    return KmHit::None;
                };
                let h = hit_test_km(st, x, y);
                st.pressed = h;
                h
            });
            if hit == KmHit::None && y <= 48 {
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
            let mut close_win = false;
            let mut start_capture: Option<(HWND, CaptureKind)> = None;
            let mut stop_capture = false;

            KM_EDITOR.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else { return };
                let hit = hit_test_km(st, x, y);
                let was = st.pressed;
                st.pressed = KmHit::None;
                if hit != was {
                    return;
                }

                if !matches!(
                    hit,
                    KmHit::SearchInput
                        | KmHit::ModalRemapTextInput
                        | KmHit::ModalAppInput
                        | KmHit::ModalMacroTextInput
                ) {
                    st.focused_text = None;
                }

                if !matches!(hit, KmHit::RowDots(_) | KmHit::MenuEdit(_) | KmHit::MenuDelete(_)) {
                    st.open_menu = None;
                }

                match hit {
                    KmHit::CloseBtn => {
                        stop_capture = true;
                        close_win = true;
                    }
                    KmHit::SearchInput => {
                        st.focused_text = Some(TextFieldFocus::Search);
                    }
                    KmHit::ClearSearch => {
                        st.search_query.clear();
                        st.scroll = 0;
                    }
                    KmHit::NewBtn => {
                        stop_capture = true;
                        st.view = KmView::List;
                        st.modal = Some(ModalDraft::default());
                    }
                    KmHit::FilterBtn => {
                        st.filter = st.filter.next();
                        st.scroll = 0;
                    }
                    KmHit::TesterBtn => {
                        if st.view == KmView::Tester {
                            st.view = KmView::List;
                            stop_capture = true;
                        } else {
                            st.view = KmView::Tester;
                            start_capture = Some((st.hwnd, CaptureKind::Tester));
                        }
                    }
                    KmHit::GlobalEngineToggle => {
                        st.config.keyboard_manager_enabled = !st.config.keyboard_manager_enabled;
                        persist_and_sync(st);
                    }
                    KmHit::RowToggle(entry) => {
                        match entry {
                            UnifiedRef::Remap(i) => {
                                if let Some(r) = st.config.key_remaps.get_mut(i) {
                                    r.enabled = !r.enabled;
                                }
                            }
                            UnifiedRef::Macro(i) => {
                                if let Some(m) = st.config.key_macros.get_mut(i) {
                                    m.enabled = !m.enabled;
                                }
                            }
                        }
                        persist_and_sync(st);
                    }
                    KmHit::RowDots(entry) => {
                        if st.open_menu.map(|(e, _)| e) == Some(entry) {
                            st.open_menu = None;
                        } else if let Some(&(_, drc)) =
                            st.row_dots_rects.iter().find(|(e, _)| *e == entry)
                        {
                            let mw = 132;
                            let mh = 76;
                            let top = if drc.bottom + mh + 8 > KM_H {
                                drc.top - mh - 4
                            } else {
                                drc.bottom + 4
                            };
                            let mrc = RECT {
                                left: drc.right - mw,
                                top,
                                right: drc.right,
                                bottom: top + mh,
                            };
                            st.open_menu = Some((entry, mrc));
                        }
                    }
                    KmHit::MenuEdit(entry) => {
                        open_edit_modal(st, entry);
                    }
                    KmHit::MenuDelete(entry) => {
                        match entry {
                            UnifiedRef::Remap(i) if i < st.config.key_remaps.len() => {
                                st.config.key_remaps.remove(i);
                            }
                            UnifiedRef::Macro(i) if i < st.config.key_macros.len() => {
                                st.config.key_macros.remove(i);
                            }
                            _ => {}
                        }
                        st.open_menu = None;
                        persist_and_sync(st);
                    }
                    // Modal actions
                    KmHit::ModalKindSingle => {
                        stop_capture = true;
                        st.capture_slot = None;
                        if let Some(m) = st.modal.as_mut() {
                            m.kind = ModalRuleKind::SingleKey;
                        }
                    }
                    KmHit::ModalKindShortcut => {
                        stop_capture = true;
                        st.capture_slot = None;
                        if let Some(m) = st.modal.as_mut() {
                            m.kind = ModalRuleKind::ShortcutMacro;
                        }
                    }
                    KmHit::ModalCaptureFrom => {
                        st.capture_slot = Some(CaptureSlot::RemapFrom);
                        start_capture = Some((st.hwnd, CaptureKind::SingleKey));
                    }
                    KmHit::ModalCycleRemapMode => {
                        stop_capture = true;
                        st.capture_slot = None;
                        if let Some(m) = st.modal.as_mut() {
                            m.remap_mode = m.remap_mode.next();
                        }
                    }
                    KmHit::ModalCaptureTo => {
                        if let Some(m) = st.modal.as_ref() {
                            if m.remap_mode == RemapTargetMode::Shortcut {
                                st.capture_slot = Some(CaptureSlot::RemapToCombo);
                                start_capture = Some((st.hwnd, CaptureKind::Combo));
                            } else {
                                st.capture_slot = Some(CaptureSlot::RemapToKey);
                                start_capture = Some((st.hwnd, CaptureKind::SingleKey));
                            }
                        }
                    }
                    KmHit::ModalRemapTextInput => {
                        stop_capture = true;
                        st.capture_slot = None;
                        st.focused_text = Some(TextFieldFocus::ModalRemapText);
                    }
                    KmHit::ModalCaptureTrigger => {
                        st.capture_slot = Some(CaptureSlot::MacroTrigger);
                        start_capture = Some((st.hwnd, CaptureKind::Combo));
                    }
                    KmHit::ModalCaptureChord => {
                        st.capture_slot = Some(CaptureSlot::MacroChord);
                        start_capture = Some((st.hwnd, CaptureKind::Combo));
                    }
                    KmHit::ModalClearChord => {
                        if let Some(m) = st.modal.as_mut() {
                            m.chord_mods = 0;
                            m.chord_vk = 0;
                        }
                    }
                    KmHit::ModalAppInput => {
                        stop_capture = true;
                        st.capture_slot = None;
                        st.focused_text = Some(TextFieldFocus::ModalMacroApp);
                    }
                    KmHit::ModalToggleMacroMode => {
                        stop_capture = true;
                        st.capture_slot = None;
                        if let Some(m) = st.modal.as_mut() {
                            m.macro_mode = match m.macro_mode {
                                MacroOutputMode::Sequence => MacroOutputMode::UnicodeText,
                                MacroOutputMode::UnicodeText => MacroOutputMode::Sequence,
                            };
                        }
                    }
                    KmHit::ModalCaptureStep => {
                        st.capture_slot = Some(CaptureSlot::MacroStep);
                        start_capture = Some((st.hwnd, CaptureKind::Combo));
                    }
                    KmHit::ModalClearSteps => {
                        if let Some(m) = st.modal.as_mut() {
                            m.steps.clear();
                        }
                    }
                    KmHit::ModalMacroTextInput => {
                        stop_capture = true;
                        st.capture_slot = None;
                        st.focused_text = Some(TextFieldFocus::ModalMacroText);
                    }
                    KmHit::ModalSaveBtn => {
                        stop_capture = true;
                        st.capture_slot = None;
                        let _ = save_modal_draft(st);
                    }
                    KmHit::ModalCancelBtn => {
                        stop_capture = true;
                        st.capture_slot = None;
                        st.modal = None;
                    }
                    KmHit::None => {}
                }
            });

            if stop_capture {
                remove_temp_capture_hook();
            } else if let Some((h, kind)) = start_capture {
                install_temp_capture_hook(h, kind);
            }

            if close_win {
                remove_temp_capture_hook();
                KM_EDITOR.with(|cell| {
                    if let Some(st) = cell.borrow_mut().take() {
                        let _ = DestroyWindow(st.hwnd);
                    }
                });
            } else {
                render_km_editor();
            }
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                let mut close_now = false;
                KM_EDITOR.with(|cell| {
                    let mut borrow = cell.borrow_mut();
                    let Some(st) = borrow.as_mut() else { return };
                    if st.focused_text.is_some() {
                        st.focused_text = None;
                    } else if st.capture_slot.is_some() {
                        st.capture_slot = None;
                    } else if st.open_menu.is_some() {
                        st.open_menu = None;
                    } else if st.modal.is_some() {
                        st.modal = None;
                    } else {
                        close_now = true;
                    }
                });
                if close_now {
                    remove_temp_capture_hook();
                    KM_EDITOR.with(|cell| {
                        if let Some(st) = cell.borrow_mut().take() {
                            let _ = DestroyWindow(st.hwnd);
                        }
                    });
                } else {
                    remove_temp_capture_hook();
                    render_km_editor();
                }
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

    #[test]
    fn test_priority_app_specific_over_global() {
        let mut cfg = AppConfig::default();
        cfg.key_macros.push(MacroBinding {
            trigger_mods: 2,
            trigger_vk: b'J' as u16,
            target_app: None,
            steps: vec![MacroStep {
                mods: 0,
                vk: b'G' as u16,
            }],
            ..Default::default()
        });
        cfg.key_macros.push(MacroBinding {
            trigger_mods: 2,
            trigger_vk: b'J' as u16,
            target_app: Some("C:\\Windows\\Notepad.exe".to_string()),
            steps: vec![MacroStep {
                mods: 0,
                vk: b'N' as u16,
            }],
            ..Default::default()
        });

        let eng = CompiledKmEngine::from_config(&cfg);
        assert!(eng.has_app_rules);
        assert_eq!(
            eng.lookup_shortcut(Some("notepad.exe"), 2, b'J' as u16),
            Some(&CompiledShortcutAction::SingleShortcut {
                mods: 0,
                vk: b'N' as u16
            })
        );
        assert_eq!(
            eng.lookup_shortcut(Some("code.exe"), 2, b'J' as u16),
            Some(&CompiledShortcutAction::SingleShortcut {
                mods: 0,
                vk: b'G' as u16
            })
        );
    }

    #[test]
    fn test_individual_toggle_disabled_rules_ignored() {
        let mut cfg = AppConfig::default();
        cfg.key_remaps.push(KeyRemap {
            from_vk: VK_CAPITAL.0,
            to_vk: VK_LCONTROL.0,
            enabled: false,
            ..Default::default()
        });
        cfg.key_macros.push(MacroBinding {
            trigger_mods: 2,
            trigger_vk: b'K' as u16,
            steps: vec![MacroStep {
                mods: 0,
                vk: b'A' as u16,
            }],
            enabled: false,
            ..Default::default()
        });
        let eng = CompiledKmEngine::from_config(&cfg);
        assert!(eng.single_remaps.is_empty());
        assert!(eng.global_shortcuts.is_empty());
    }

    #[test]
    fn test_chords_and_single_remaps() {
        let mut cfg = AppConfig::default();
        cfg.key_remaps.push(KeyRemap {
            from_vk: VK_CAPITAL.0,
            disabled: true,
            ..Default::default()
        });
        cfg.key_remaps.push(KeyRemap {
            from_vk: 0x7C,
            to_text: Some("Hola 🚀".to_string()),
            ..Default::default()
        });
        cfg.key_macros.push(MacroBinding {
            trigger_mods: 2,
            trigger_vk: b'K' as u16,
            chord_mods: 2,
            chord_vk: b'C' as u16,
            output_text: Some("// ".to_string()),
            ..Default::default()
        });

        let eng = CompiledKmEngine::from_config(&cfg);
        assert_eq!(
            eng.single_remaps.get(&VK_CAPITAL.0),
            Some(&CompiledSingleAction::Disabled)
        );
        assert_eq!(
            eng.single_remaps.get(&0x7C),
            Some(&CompiledSingleAction::UnicodeText(
                "Hola 🚀".encode_utf16().collect()
            ))
        );
        assert!(eng.has_chord_prefix(None, 2, b'K' as u16));
        assert_eq!(
            eng.lookup_chord_second(None, 2, b'K' as u16, 2, b'C' as u16),
            Some(&CompiledShortcutAction::UnicodeText(
                "// ".encode_utf16().collect()
            ))
        );
    }

    #[test]
    fn test_atomic_shortcut_releases_unwanted_physical_mods() {
        let mut buf = Vec::new();
        let held = [VK_LCONTROL.0, VK_LMENU.0];
        let (pressed, released) = build_shortcut_down_inputs(4, b'B' as u16, &held, &mut buf);

        assert_eq!(released, vec![VK_LCONTROL.0, VK_LMENU.0]);
        assert_eq!(pressed, vec![VK_LSHIFT.0]);
        assert_eq!(buf.len(), 4);
        unsafe {
            assert_eq!(buf[0].Anonymous.ki.wVk, VK_LCONTROL);
            assert!((buf[0].Anonymous.ki.dwFlags.0 & KEYEVENTF_KEYUP.0) != 0);
            assert_eq!(buf[1].Anonymous.ki.wVk, VK_LMENU);
            assert!((buf[1].Anonymous.ki.dwFlags.0 & KEYEVENTF_KEYUP.0) != 0);
            assert_eq!(buf[2].Anonymous.ki.wVk, VK_LSHIFT);
            assert_eq!(buf[2].Anonymous.ki.dwFlags.0 & KEYEVENTF_KEYUP.0, 0);
            assert_eq!(buf[3].Anonymous.ki.wVk, VIRTUAL_KEY(b'B' as u16));
            assert_eq!(buf[3].Anonymous.ki.dwExtraInfo, REMAP_MAGIC_EXTRA);
        }
    }

    #[test]
    fn test_unicode_inputs_encoding() {
        let mut buf = Vec::new();
        let utf16: Vec<u16> = "Ñ".encode_utf16().collect();
        build_unicode_inputs(&utf16, &[VK_LCONTROL.0], &mut buf);
        assert_eq!(buf.len(), 4);
        unsafe {
            assert_eq!(buf[1].Anonymous.ki.wVk, VIRTUAL_KEY(0));
            assert_eq!(buf[1].Anonymous.ki.wScan, 'Ñ' as u16);
            assert_eq!(buf[1].Anonymous.ki.dwFlags, KEYEVENTF_UNICODE);
            assert_eq!(
                buf[2].Anonymous.ki.dwFlags,
                KEYEVENTF_UNICODE | KEYEVENTF_KEYUP
            );
        }
    }

    #[test]
    fn test_backwards_compat_config_json() {
        let old_json = r#"{
            "key_remaps": [{"from_vk": 20, "to_vk": 162}],
            "key_macros": [{"trigger_mods": 0, "trigger_vk": 124, "steps": [{"mods": 2, "vk": 67}]}]
        }"#;
        let cfg: AppConfig = serde_json::from_str(old_json).expect("v0.2.0 config must load");
        assert_eq!(cfg.key_remaps.len(), 1);
        assert!(cfg.key_remaps[0].enabled);
        assert!(!cfg.key_remaps[0].disabled);
        assert_eq!(cfg.key_remaps[0].to_vk, 162);
        assert_eq!(cfg.key_macros.len(), 1);
        assert!(cfg.key_macros[0].enabled);
        assert!(cfg.use_windows_accent);
    }
}
