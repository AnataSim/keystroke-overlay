//! Inti aplikasi Win32: jendela layered, message loop, mode edit, Smart Position,
//! resize drag, hotkey Shift+\ & Shift+], tombol mouse LMB/RMB, dan sensor mouse 1:1.
//!
//! Aturan penting:
//! - State disimpan di thread-local `RefCell<Option<AppState>>` (satu thread UI saja).
//! - Setiap operasi modal (`menu::track`, `dialogs::open_png`, `dialogs::message_box`)
//!   HANYA dijalankan di luar pinjaman `RefCell` agar re-entrancy `wndproc` aman 100%.
//! - Seluruh batas FFI (`wndproc`, `desktop_switch_proc`) dibungkus `catch_unwind`.

use std::cell::{Cell, RefCell};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;

use tiny_skia::Pixmap;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{
    WTSRegisterSessionNotification, WTSUnRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION,
};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos,
    GetForegroundWindow, GetMessageW, IsWindow, KillTimer, LoadCursorW, PostMessageW,
    PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, SetCursor, SetForegroundWindow,
    SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, CS_HREDRAW,
    CS_VREDRAW, EVENT_SYSTEM_DESKTOPSWITCH, GWL_EXSTYLE, HWND_TOPMOST, IDC_ARROW, IDC_SIZEALL,
    IDC_SIZENWSE, MSG, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SW_HIDE,
    SW_SHOWNOACTIVATE, WINEVENT_OUTOFCONTEXT, WINDOW_EX_STYLE, WM_APP, WM_CAPTURECHANGED,
    WM_CLOSE, WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_HOTKEY, WM_INPUT, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_POWERBROADCAST, WM_RBUTTONUP, WM_SETCURSOR,
    WM_TIMER, WM_WTSSESSION_CHANGE, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP, WTS_CONSOLE_DISCONNECT,
    WTS_REMOTE_DISCONNECT, WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
};

use crate::config::{self, Config, ItemRef, LoadSource, ProfileIndex};
use crate::dialogs::{self, MsgKind};
use crate::elevation;
use crate::gdi::LayeredSurface;
use crate::hotkey::{Hotkeys, HOTKEY_EDIT_ID, HOTKEY_TOGGLE_ID};
use crate::images::ImageCache;
use crate::keys::{self, KeyId};
use crate::keystate::KeyTracker;
use crate::layout::{self, px, RectI, SnapGuide};
use crate::menu::{self, MenuEntry};
use crate::monitor;
use crate::mousepad::MousePadState;
use crate::paths::AppPaths;
use crate::rawinput::{self, RawEvent};
use crate::render::{self, Banner, Scene};
use crate::security::CryptoSuite;
use crate::text::TextRenderer;
use crate::tray::Tray;
use crate::wheel::{self, WheelConnectState};

const WM_TRAY_ICON: u32 = WM_APP + 1;
const WM_APP_DESKTOP_SWITCH: u32 = WM_APP + 2;
const WM_APP_STARTUP_NOTICE: u32 = WM_APP + 3;

const TIMER_STUCK_ID: usize = 1;
const TIMER_TOPMOST_ID: usize = 2;
const TIMER_TRAIL_ID: usize = 3;
const TIMER_STUCK_MS: u32 = 100;
const TIMER_TOPMOST_MS: u32 = 2000;
const TIMER_TRAIL_MS: u32 = 16;

const STUCK_GRACE_MS: u64 = 60;
const VK_SHIFT_GENERIC: u16 = 0x10;
const VK_ALT_GENERIC: u16 = 0x12;

// ID perintah menu popup (tidak boleh 0 karena 0 = batal di TrackPopupMenu).
const CMD_ADD_KEY: u32 = 1001;
const CMD_DELETE_ITEM: u32 = 1002;
const CMD_RESET_POS: u32 = 1003;
const CMD_TOGGLE_EDIT: u32 = 1004;
const CMD_ELEVATE: u32 = 1005;
const CMD_EXIT: u32 = 1006;
const CMD_TOGGLE_ENABLED: u32 = 1007;
const CMD_ADD_LMB: u32 = 1008;
const CMD_ADD_RMB: u32 = 1009;
const CMD_ADD_MMB: u32 = 1010;
const CMD_ADD_MB4: u32 = 1011;
const CMD_ADD_MB5: u32 = 1012;
const CMD_TOGGLE_MOUSEPAD: u32 = 1013;

const CMD_IMG_NORMAL_TARGET: u32 = 1100;
const CMD_IMG_PRESSED_TARGET: u32 = 1101;
const CMD_CLR_NORMAL_TARGET: u32 = 1102;
const CMD_CLR_PRESSED_TARGET: u32 = 1103;

const CMD_WASD_IMG_NORMAL_BASE: u32 = 1110;
const CMD_WASD_IMG_PRESSED_BASE: u32 = 1120;
const CMD_WASD_CLR_NORMAL_BASE: u32 = 1130;
const CMD_WASD_CLR_PRESSED_BASE: u32 = 1140;

const CMD_SIZE_UP: u32 = 1201;
const CMD_SIZE_DOWN: u32 = 1202;
const CMD_SIZE_MATCH_WASD: u32 = 1203;
const CMD_SIZE_MATCH_NEAREST: u32 = 1204;
const CMD_SIZE_ALL_HEIGHT: u32 = 1205;
const CMD_SIZE_ALL_WH: u32 = 1206;
const CMD_WIDTH_UP: u32 = 1207;
const CMD_WIDTH_DOWN: u32 = 1208;
const CMD_HEIGHT_UP: u32 = 1209;
const CMD_HEIGHT_DOWN: u32 = 1210;

const CMD_SIZE_PRESET_BASE: u32 = 1220;
const CMD_MP_SIZE_PRESET_BASE: u32 = 1230;
const CMD_WIDTH_PRESET_BASE: u32 = 1240;
const CMD_OPACITY_BASE: u32 = 1250;
const CMD_MP_SENS_BASE: u32 = 1260;

// Multi-Config Profiles (slot 1..=99 dipetakan langsung ke 1300 + slot).
const CMD_PROFILE_SELECT_BASE: u32 = 1300;
const CMD_PROFILE_NEW: u32 = 1400;
const CMD_PROFILE_DUPLICATE: u32 = 1401;
const CMD_PROFILE_DELETE: u32 = 1402;

// Visual Scroll Wheel Connect (VSWC).
const CMD_WHEEL_CONNECT_BASE: u32 = 1410; // + slot (1..=9)
const CMD_WHEEL_UNSET_TARGET: u32 = 1425;
const CMD_WHEEL_CLEAR_ALL: u32 = 1426;
const CMD_WHEEL_RESET_POS: u32 = 1427;
const CMD_WHEEL_INVERT: u32 = 1428;
const CMD_WHEEL_SMART_RESET: u32 = 1429;
const CMD_WHEEL_SENS_BASE: u32 = 1430;
const CMD_WHEEL_DELAY_BASE: u32 = 1450;

const WHEEL_SENS_PRESETS: [(f32, &str); 10] = [
    (0.2, "0.2x (5 notch/langkah)"),
    (0.25, "0.25x (4 notch/langkah)"),
    (0.33, "0.33x (3 notch/langkah)"),
    (0.5, "0.5x (2 notch/langkah)"),
    (0.75, "0.75x"),
    (1.0, "1.0x (1 notch = 1 langkah)"),
    (1.5, "1.5x"),
    (2.0, "2.0x (2 langkah/notch)"),
    (3.0, "3.0x"),
    (4.0, "4.0x"),
];

/// Preset Delay Scroll: Off, milidetik (maks 500 ms), dan detik (maks 5 s).
const WHEEL_DELAY_PRESETS: [(u32, &str); 15] = [
    (0, "Off (0 ms)"),
    (50, "50 ms"),
    (100, "100 ms"),
    (150, "150 ms"),
    (200, "200 ms"),
    (250, "250 ms"),
    (300, "300 ms"),
    (400, "400 ms"),
    (500, "500 ms"),
    (1000, "1 s"),
    (1500, "1.5 s"),
    (2000, "2 s"),
    (3000, "3 s"),
    (4000, "4 s"),
    (5000, "5 s"),
];

const SIZE_PRESETS: [f32; 5] = [40.0, 56.0, 72.0, 96.0, 128.0];
const MP_SIZE_PRESETS: [f32; 5] = [80.0, 112.0, 144.0, 180.0, 220.0];
const WIDTH_PRESETS: [f32; 6] = [1.0, 1.25, 1.5, 2.0, 3.0, 4.0];
const OPACITY_PRESETS: [f32; 6] = [0.2, 0.4, 0.6, 0.8, 0.9, 1.0];
const MP_SENS_PRESETS: [(f32, &str); 9] = [
    (0.1, "0.1x"),
    (0.2, "0.2x"),
    (0.3, "0.3x"),
    (0.4, "0.4x"),
    (0.5, "0.5x"),
    (1.0, "Standar (1.0x)"),
    (1.5, "Sedang (1.5x)"),
    (2.5, "Tinggi (2.5x)"),
    (4.0, "Sangat Tinggi (4.0x)"),
];
const WASD_KEYS: [(KeyId, &str); 4] = [
    (KeyId::W, "W"),
    (KeyId::A, "A"),
    (KeyId::S, "S"),
    (KeyId::D, "D"),
];

thread_local! {
    static APP: RefCell<Option<AppState>> = const { RefCell::new(None) };
    static MAIN_HWND: Cell<isize> = const { Cell::new(0) };
    static TASKBAR_CREATED_MSG: Cell<u32> = const { Cell::new(0) };
    static MODAL_OPEN: Cell<bool> = const { Cell::new(false) };
}

enum DragMode {
    Move {
        item: ItemRef,
        start_cursor: [i32; 2],
        start_pos: [i32; 2],
    },
    Resize {
        item: ItemRef,
        start_cursor: [i32; 2],
        start_w: i32,
        start_h: i32,
        live_info: Option<String>,
    },
}

struct CaptureState {
    pending_shift: Option<KeyId>,
    alert: Option<String>,
}

struct DesktopHook(HWINEVENTHOOK);

impl Drop for DesktopHook {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: hook dibuat oleh SetWinEventHook di thread yang sama.
            unsafe {
                let _ = UnhookWinEvent(self.0);
            }
        }
    }
}

struct SessionNotif {
    hwnd: HWND,
    active: bool,
}

impl Drop for SessionNotif {
    fn drop(&mut self) {
        if self.active {
            // SAFETY: didaftarkan untuk hwnd ini dengan WTSRegisterSessionNotification.
            unsafe {
                let _ = WTSUnRegisterSessionNotification(self.hwnd);
            }
            self.active = false;
        }
    }
}

/// Aksi modal yang dijalankan DI LUAR pinjaman `RefCell<Option<AppState>>`.
enum ModalAction {
    EditMenu {
        pos: [i32; 2],
        target_item: ItemRef,
        target_key: Option<KeyId>,
        entries: Vec<MenuEntry>,
    },
    TrayMenu {
        pos: [i32; 2],
        entries: Vec<MenuEntry>,
    },
    PickImage {
        item: ItemRef,
        key: KeyId,
        pressed: bool,
        title: String,
    },
    ShowMessage {
        text: String,
        kind: MsgKind,
    },
}

struct AppState {
    hwnd: HWND,
    paths: AppPaths,
    crypto: Option<CryptoSuite>,
    profiles: ProfileIndex,
    cfg: Config,
    scale: f32,
    enabled: bool,
    edit: bool,
    selected: Option<ItemRef>,
    drag: Option<DragMode>,
    guides: Vec<SnapGuide>,
    capture: Option<CaptureState>,
    prev_foreground: Option<HWND>,
    keys: KeyTracker,
    wheel: WheelConnectState,
    mouse_pad: MousePadState,
    stuck_timer_active: bool,
    trail_timer_active: bool,
    topmost_timer_active: bool,
    mouse_raw_registered: bool,
    images: ImageCache,
    text: TextRenderer,
    pixmap: Option<Pixmap>,
    surface: LayeredSurface,
    hotkeys: Hotkeys,
    tray: Tray,
    _session: SessionNotif,
    _desktop_hook: Option<DesktopHook>,
    startup_notices: Vec<(String, MsgKind)>,
    elevated: bool,
}

fn normal_ex_style() -> WINDOW_EX_STYLE {
    WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW
}

fn edit_ex_style() -> WINDOW_EX_STYLE {
    WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW
}

fn now_ms() -> u64 {
    // SAFETY: GetTickCount64 tanpa parameter.
    unsafe { GetTickCount64() }
}

fn cursor_screen_pos() -> Option<[i32; 2]> {
    let mut pt = POINT::default();
    // SAFETY: pt adalah struct lokal valid.
    unsafe { GetCursorPos(&mut pt) }.ok()?;
    Some([pt.x, pt.y])
}

fn window_dpi_scale(hwnd: HWND) -> f32 {
    // SAFETY: hwnd valid milik proses ini.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let dpi = if dpi == 0 { 96 } else { dpi.clamp(48, 480) };
    dpi as f32 / 96.0
}

fn apply_ex_style(hwnd: HWND, style: WINDOW_EX_STYLE) {
    // SAFETY: mengubah style jendela milik sendiri lalu menyegarkan frame tanpa aktivasi.
    unsafe {
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style.0 as isize);
        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
        );
    }
}

fn reinforce_topmost(hwnd: HWND) {
    // SAFETY: memasang ulang posisi topmost tanpa mengambil fokus atau mengubah ukuran.
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        );
    }
}

impl AppState {
    fn new(hwnd: HWND, paths: AppPaths, crypto: Option<CryptoSuite>) -> Result<Self, String> {
        let profiles = config::load_profile_index(&paths.profiles, crypto.as_ref());
        let cfg_path = paths.config_for_slot(profiles.active);
        let outcome = config::load_secured(&cfg_path, crypto.as_ref());
        let mut startup_notices = Vec::new();
        if let Some(problem) = outcome.problem {
            let msg = match outcome.source {
                LoadSource::Backup => format!(
                    "File Config {} rusak/dimodifikasi ({problem}). Pengaturan dipulihkan dari backup.",
                    profiles.active
                ),
                LoadSource::Default => format!(
                    "File Config {} rusak/dimodifikasi ({problem}) dan backup tidak tersedia. Memakai pengaturan bawaan.",
                    profiles.active
                ),
                LoadSource::Primary => String::new(),
            };
            if !msg.is_empty() {
                log_warn!("{msg}");
                startup_notices.push((msg, MsgKind::Warning));
            }
        }

        let scale = window_dpi_scale(hwnd);
        let cfg = outcome.config;
        let mut images = ImageCache::new(paths.images.clone());
        for (name, sha256) in cfg.all_image_entries() {
            images.ensure(&name, sha256.as_deref());
        }
        let mut wheel_state = WheelConnectState::new();
        wheel_state.ensure_valid(&cfg.wheel_slots_sorted());

        rawinput::register_keyboard(hwnd)?;

        let (hotkeys, hk_warnings) = Hotkeys::register_all(hwnd);
        for w in hk_warnings {
            log_warn!("{w}");
            startup_notices.push((w, MsgKind::Warning));
        }

        let mut tray = Tray::new(hwnd, WM_TRAY_ICON);
        if !tray.add() {
            log_warn!("gagal memasang ikon system tray");
        }

        // SAFETY: mendaftarkan notifikasi lock/unlock untuk sesi saat ini.
        let session_active =
            unsafe { WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) }.is_ok();
        if !session_active {
            log_warn!("WTSRegisterSessionNotification gagal; lock screen tidak terdeteksi langsung");
        }

        // SAFETY: WINEVENT_OUTOFCONTEXT berjalan di proses sendiri lewat message loop,
        // TANPA menyuntikkan DLL ke proses lain.
        let hook_raw = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_DESKTOPSWITCH,
                EVENT_SYSTEM_DESKTOPSWITCH,
                None,
                Some(desktop_switch_proc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        };
        let desktop_hook = if hook_raw.is_invalid() {
            log_warn!("SetWinEventHook(DESKTOPSWITCH) gagal");
            None
        } else {
            Some(DesktopHook(hook_raw))
        };

        let mut state = Self {
            hwnd,
            paths,
            crypto,
            profiles,
            cfg,
            scale,
            enabled: true,
            edit: false,
            selected: None,
            drag: None,
            guides: Vec::new(),
            capture: None,
            prev_foreground: None,
            keys: KeyTracker::new(),
            wheel: wheel_state,
            mouse_pad: MousePadState::new(),
            stuck_timer_active: false,
            trail_timer_active: false,
            topmost_timer_active: false,
            mouse_raw_registered: false,
            images,
            text: TextRenderer::new(),
            pixmap: None,
            surface: LayeredSurface::new(),
            hotkeys,
            tray,
            _session: SessionNotif {
                hwnd,
                active: session_active,
            },
            _desktop_hook: desktop_hook,
            startup_notices,
            elevated: elevation::is_elevated(),
        };

        state.set_topmost_timer(true);
        state.sync_mouse_raw_input();
        state.ensure_positions_visible();
        state.render();
        state.text.release_font();

        // SAFETY: tampilkan jendela tanpa mengambil fokus dari aplikasi/game yang sedang aktif.
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        reinforce_topmost(hwnd);
        Ok(state)
    }

    fn default_wasd_pos(&self, work: RectI) -> [i32; 2] {
        let b = layout::wasd_bounds(&self.cfg.wasd, self.scale);
        let margin = px(32.0, self.scale);
        let x = work.x + margin;
        let y = (work.bottom() - b.h - margin).max(work.y + margin);
        [x, y]
    }

    /// Memastikan WASD, tombol tambahan, dan kotak sensor mouse berada di monitor yang terlihat.
    fn ensure_positions_visible(&mut self) {
        let primary = monitor::primary_work_area();
        let wasd_ok = self.cfg.wasd.pos.is_some()
            && monitor::rect_visible(&layout::wasd_bounds(&self.cfg.wasd, self.scale));
        if !wasd_ok {
            let pos = self.default_wasd_pos(primary);
            self.cfg.wasd.pos = Some(pos);
        }

        let mut occupied = vec![layout::wasd_bounds(&self.cfg.wasd, self.scale)];
        let gap = px(self.cfg.wasd.gap.max(6.0), self.scale);
        let anchor = occupied[0];
        let target_work = if monitor::rect_visible(&anchor) {
            let (cx, cy) = anchor.center();
            monitor::work_area_near(cx, cy)
        } else {
            primary
        };

        let mut need_place = Vec::new();
        for (i, k) in self.cfg.keys.iter().enumerate() {
            let rect = layout::custom_rect(k, self.scale);
            if k.pos.is_some() && monitor::rect_visible(&rect) {
                occupied.push(rect);
            } else {
                need_place.push(i);
            }
        }
        for i in need_place {
            let k = &self.cfg.keys[i];
            let w = px(k.width, self.scale);
            let h = px(k.height, self.scale);
            let pos = layout::find_free_spot(&occupied, anchor, w, h, gap, target_work);
            self.cfg.keys[i].pos = Some(pos);
            occupied.push(RectI::new(pos[0], pos[1], w, h));
        }

        if self.cfg.mouse_pad.enabled {
            let mp_ok = self.cfg.mouse_pad.pos.is_some()
                && layout::mousepad_rect(&self.cfg.mouse_pad, self.scale)
                    .is_some_and(|r| monitor::rect_visible(&r));
            if !mp_ok {
                let side = px(self.cfg.mouse_pad.size, self.scale);
                let pos = layout::find_free_spot(&occupied, anchor, side, side, gap, target_work);
                self.cfg.mouse_pad.pos = Some(pos);
            }
        }
    }

    fn reset_all_positions(&mut self) {
        let primary = monitor::primary_work_area();
        self.cfg.wasd.pos = Some(self.default_wasd_pos(primary));
        for k in &mut self.cfg.keys {
            k.pos = None;
        }
        self.cfg.mouse_pad.pos = None;
        self.ensure_positions_visible();
        self.render();
    }

    fn set_topmost_timer(&mut self, on: bool) {
        if on && !self.topmost_timer_active {
            // SAFETY: timer 2 detik menjaga z-order topmost; overhead CPU ~0%.
            self.topmost_timer_active =
                unsafe { SetTimer(self.hwnd, TIMER_TOPMOST_ID, TIMER_TOPMOST_MS, None) } != 0;
        } else if !on && self.topmost_timer_active {
            // SAFETY: matikan timer saat overlay nonaktif.
            unsafe {
                let _ = KillTimer(self.hwnd, TIMER_TOPMOST_ID);
            }
            self.topmost_timer_active = false;
        }
    }

    fn sync_stuck_timer(&mut self) {
        let want = self.enabled && self.keys.any();
        if want && !self.stuck_timer_active {
            // SAFETY: timer 100 ms hanya aktif selama ada tombol tertekan.
            self.stuck_timer_active =
                unsafe { SetTimer(self.hwnd, TIMER_STUCK_ID, TIMER_STUCK_MS, None) } != 0;
        } else if !want && self.stuck_timer_active {
            // SAFETY: mematikan timer saat idle agar CPU mendekati 0%.
            unsafe {
                let _ = KillTimer(self.hwnd, TIMER_STUCK_ID);
            }
            self.stuck_timer_active = false;
        }
    }

    fn set_trail_timer(&mut self, on: bool) {
        if on && !self.trail_timer_active {
            // SAFETY: timer ~60 Hz hanya aktif selama mouse bergerak/trail memudar.
            self.trail_timer_active =
                unsafe { SetTimer(self.hwnd, TIMER_TRAIL_ID, TIMER_TRAIL_MS, None) } != 0;
        } else if !on && self.trail_timer_active {
            // SAFETY: mematikan timer segera setelah sensor kembali ke tengah (CPU 0%).
            unsafe {
                let _ = KillTimer(self.hwnd, TIMER_TRAIL_ID);
            }
            self.trail_timer_active = false;
        }
    }

    fn active_config_path(&self) -> PathBuf {
        self.paths.config_for_slot(self.profiles.active)
    }

    fn save_active_config(&self) -> std::io::Result<()> {
        config::save_secured(&self.active_config_path(), &self.cfg, self.crypto.as_ref())?;
        config::save_profile_index(&self.paths.profiles, &self.profiles, self.crypto.as_ref())
    }

    /// Mendaftarkan Raw Input mouse hanya ketika overlay aktif DAN ada tombol mouse, Mouse Sensor, atau VSWC.
    fn sync_mouse_raw_input(&mut self) {
        let want = self.enabled
            && (self.cfg.mouse_pad.enabled
                || self.cfg.has_wheel_connect()
                || self.cfg.keys.iter().any(|k| k.code.is_mouse()));
        if want == self.mouse_raw_registered {
            return;
        }
        match rawinput::set_mouse_registered(self.hwnd, want) {
            Ok(()) => self.mouse_raw_registered = want,
            Err(e) => log_warn!("gagal mengatur Raw Input mouse: {e}"),
        }
    }

    fn clear_all_inputs(&mut self) {
        let k_changed = self.keys.clear();
        let m_changed = self.mouse_pad.clear();
        self.sync_stuck_timer();
        self.set_trail_timer(false);
        if self.enabled && (k_changed || m_changed) {
            self.render();
        }
    }

    fn render(&mut self) {
        if !self.enabled {
            return;
        }
        let banner_buf: Option<(String, bool)> = if let Some(cap) = &self.capture {
            if let Some(alert) = &cap.alert {
                Some((format!("{alert} — Tekan tombol lain atau Esc untuk batal"), true))
            } else {
                Some(("Tekan tombol... (Esc untuk batal)".to_string(), false))
            }
        } else if let Some(DragMode::Resize {
            live_info: Some(info),
            ..
        }) = &self.drag
        {
            Some((info.clone(), false))
        } else if self.edit {
            let slot = self.profiles.active;
            let hint = if self.hotkeys.edit_registered() {
                format!(
                    "[Config {slot}] Mode Edit — Drag (Alt=bebas snap) | Tarik sudut=ukuran | Klik kanan=menu | Shift+\\ selesai"
                )
            } else {
                format!(
                    "[Config {slot}] Mode Edit — Drag (Alt=bebas snap) | Tarik sudut=ukuran | Klik kanan=menu"
                )
            };
            Some((hint, false))
        } else {
            None
        };

        let banner = banner_buf
            .as_ref()
            .map(|(t, a)| Banner { text: t, alert: *a });
        let active_wheel_key = self
            .wheel
            .active_slot()
            .and_then(|s| self.cfg.key_for_wheel_slot(s));
        let scene = Scene {
            cfg: &self.cfg,
            scale: self.scale,
            edit: self.edit,
            selected: self.selected,
            guides: &self.guides,
            banner,
            keys: &self.keys,
            active_wheel_key,
            mouse_pad: &self.mouse_pad,
            now_ms: now_ms(),
        };

        let Some(origin) =
            render::draw_scene(&scene, &mut self.text, &self.images, &mut self.pixmap)
        else {
            return;
        };
        if let Some(pm) = &self.pixmap {
            if let Err(e) = self.surface.present(self.hwnd, origin, pm) {
                log_error!("render gagal: {e}");
            }
        }
    }

    fn toggle_enabled(&mut self) -> Option<ModalAction> {
        if self.enabled {
            let modal = if self.edit {
                self.exit_edit_mode()
            } else {
                None
            };
            self.enabled = false;
            self.keys.clear();
            self.mouse_pad.clear();
            self.sync_stuck_timer();
            self.set_trail_timer(false);
            self.set_topmost_timer(false);
            self.sync_mouse_raw_input();
            // SAFETY: menyembunyikan jendela overlay tanpa mengubah fokus aplikasi lain.
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            modal
        } else {
            self.enabled = true;
            self.scale = window_dpi_scale(self.hwnd);
            self.ensure_positions_visible();
            self.render();
            self.text.release_font();
            // SAFETY: menampilkan kembali jendela tanpa mengambil fokus dari game/aplikasi.
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
            reinforce_topmost(self.hwnd);
            self.set_topmost_timer(true);
            self.sync_mouse_raw_input();
            None
        }
    }

    fn enter_edit_mode(&mut self) {
        if !self.enabled {
            let _ = self.toggle_enabled();
        }
        if self.edit {
            return;
        }
        // SAFETY: GetForegroundWindow tidak menerima pointer.
        let fg = unsafe { GetForegroundWindow() };
        self.prev_foreground = if !fg.is_invalid() && fg != self.hwnd {
            Some(fg)
        } else {
            None
        };

        self.edit = true;
        self.selected = Some(ItemRef::Wasd);
        self.drag = None;
        self.guides.clear();
        self.capture = None;

        apply_ex_style(self.hwnd, edit_ex_style());
        // SAFETY: membawa jendela ke depan agar siap menerima klik & menu di mode edit.
        unsafe {
            let _ = SetForegroundWindow(self.hwnd);
        }
        self.render();
    }

    fn exit_edit_mode(&mut self) -> Option<ModalAction> {
        if !self.edit {
            return None;
        }
        self.finish_drag();
        self.edit = false;
        self.selected = None;
        self.guides.clear();
        self.capture = None;

        let save_err = self.save_active_config().err();
        if let Some(ref e) = save_err {
            log_error!("gagal menyimpan config: {e}");
        }

        apply_ex_style(self.hwnd, normal_ex_style());
        self.render();
        self.text.release_font();

        if let Some(prev) = self.prev_foreground.take() {
            // SAFETY: cek IsWindow dulu agar tidak memanggil SetForegroundWindow pada handle mati.
            unsafe {
                if IsWindow(prev).as_bool() {
                    let _ = SetForegroundWindow(prev);
                }
            }
        }
        reinforce_topmost(self.hwnd);

        save_err.map(|e| ModalAction::ShowMessage {
            text: format!("Gagal menyimpan pengaturan: {e}"),
            kind: MsgKind::Error,
        })
    }

    fn toggle_edit_mode(&mut self) -> Option<ModalAction> {
        if self.edit {
            self.exit_edit_mode()
        } else {
            self.enter_edit_mode();
            None
        }
    }

    fn handle_hotkey(&mut self, id: i32) -> Option<ModalAction> {
        match id {
            HOTKEY_EDIT_ID => {
                if let Some(cap) = self.capture.as_mut() {
                    cap.pending_shift = None;
                    cap.alert =
                        Some("Kombinasi Shift + \\ dicadangkan untuk mode edit".to_string());
                    self.render();
                    return None;
                }
                self.toggle_edit_mode()
            }
            HOTKEY_TOGGLE_ID => {
                if let Some(cap) = self.capture.as_mut() {
                    cap.pending_shift = None;
                    cap.alert = Some(
                        "Kombinasi Shift + ] dicadangkan untuk enable/disable overlay".to_string(),
                    );
                    self.render();
                    return None;
                }
                self.toggle_enabled()
            }
            _ => None,
        }
    }

    fn add_and_place_key(&mut self, key: KeyId) -> Result<usize, config::AddKeyError> {
        self.cfg.can_add(key)?;
        let label = keys::key_label(key);
        let h_dip = self.cfg.wasd.key_size;
        let w_dip = h_dip * layout::default_width_factor(key);
        let idx = self.cfg.add_key(key, &label, w_dip, h_dip)?;

        let anchor = layout::wasd_bounds(&self.cfg.wasd, self.scale);
        let mut occupied = vec![anchor];
        for (i, k) in self.cfg.keys.iter().enumerate() {
            if i != idx && k.pos.is_some() {
                occupied.push(layout::custom_rect(k, self.scale));
            }
        }
        if let Some(mp) = layout::mousepad_rect(&self.cfg.mouse_pad, self.scale) {
            occupied.push(mp);
        }
        let (cx, cy) = anchor.center();
        let work = monitor::work_area_near(cx, cy);
        let gap = px(self.cfg.wasd.gap.max(6.0), self.scale);
        let w = px(w_dip, self.scale);
        let h = px(h_dip, self.scale);
        let pos = layout::find_free_spot(&occupied, anchor, w, h, gap, work);
        self.cfg.keys[idx].pos = Some(pos);
        self.selected = Some(ItemRef::Custom(idx));
        self.sync_mouse_raw_input();
        Ok(idx)
    }

    fn try_capture_add_key(&mut self, key: KeyId) {
        match self.add_and_place_key(key) {
            Ok(_) => {
                self.capture = None;
                self.render();
            }
            Err(e) => {
                if let Some(cap) = self.capture.as_mut() {
                    cap.alert = Some(e.message().to_string());
                }
                self.render();
            }
        }
    }

    fn handle_raw_input(&mut self, lparam: LPARAM) {
        if !self.enabled {
            return;
        }
        let Some(event) = rawinput::read_event(lparam) else {
            return;
        };

        match event {
            RawEvent::Keyboard(ev) => {
                // 1. Jika sedang mode "Tambah tombol...", tangkap tombol berikutnya di sini.
                if self.edit && self.capture.is_some() {
                    if ev.down {
                        if ev.key == KeyId::ESC {
                            self.capture = None;
                            self.render();
                            return;
                        }
                        if ev.key.is_shift() {
                            if let Some(cap) = self.capture.as_mut() {
                                if cap.pending_shift.is_none() {
                                    cap.pending_shift = Some(ev.key);
                                }
                            }
                            return;
                        }
                        let shift_held = self
                            .capture
                            .as_ref()
                            .is_some_and(|c| c.pending_shift.is_some())
                            || rawinput::is_vk_down(VK_SHIFT_GENERIC);
                        if shift_held && ev.key == KeyId::BACKSLASH {
                            if let Some(cap) = self.capture.as_mut() {
                                cap.pending_shift = None;
                                cap.alert = Some(
                                    "Kombinasi Shift + \\ dicadangkan untuk mode edit".to_string(),
                                );
                            }
                            self.render();
                            return;
                        }
                        if shift_held && ev.key == KeyId::RBRACKET {
                            if let Some(cap) = self.capture.as_mut() {
                                cap.pending_shift = None;
                                cap.alert = Some(
                                    "Kombinasi Shift + ] dicadangkan untuk enable/disable overlay"
                                        .to_string(),
                                );
                            }
                            self.render();
                            return;
                        }
                        if let Some(cap) = self.capture.as_mut() {
                            cap.pending_shift = None;
                        }
                        self.try_capture_add_key(ev.key);
                    } else {
                        let commit = self
                            .capture
                            .as_ref()
                            .and_then(|c| c.pending_shift)
                            .filter(|&s| s == ev.key);
                        if let Some(shift_key) = commit {
                            if let Some(cap) = self.capture.as_mut() {
                                cap.pending_shift = None;
                            }
                            self.try_capture_add_key(shift_key);
                        }
                    }
                    return;
                }

                // 2. Mode visualisasi keyboard: hanya lacak tombol yang ditampilkan.
                if !self.cfg.contains_key(ev.key) {
                    return;
                }
                let mut wheel_changed = false;
                let changed = if ev.down {
                    if let Some(slot) = self.cfg.wheel_slot_for_key(ev.key) {
                        let slots = self.cfg.wheel_slots_sorted();
                        wheel_changed = self.wheel.sync_to_slot(slot, &slots);
                    }
                    let vks = keys::poll_vks(ev.key, ev.vkey);
                    self.keys.press(ev.key, vks, now_ms())
                } else {
                    self.keys.release(ev.key)
                };
                if changed || wheel_changed {
                    self.sync_stuck_timer();
                    self.render();
                }
            }
            RawEvent::Mouse {
                buttons,
                dx,
                dy,
                wheel,
                absolute,
            } => {
                // 1. Klik tombol mouse (LMB/RMB/MMB/MB4/MB5): respon instan bila tombol ada di overlay.
                let mut key_changed = false;
                let mut wheel_changed = false;
                for ev in buttons.as_slice().iter().flatten() {
                    if !self.cfg.contains_key(ev.key) {
                        continue;
                    }
                    let c = if ev.down {
                        if let Some(slot) = self.cfg.wheel_slot_for_key(ev.key) {
                            let slots = self.cfg.wheel_slots_sorted();
                            wheel_changed |= self.wheel.sync_to_slot(slot, &slots);
                        }
                        let vks = keys::poll_vks(ev.key, ev.vkey);
                        self.keys.press(ev.key, vks, now_ms())
                    } else {
                        self.keys.release(ev.key)
                    };
                    key_changed |= c;
                }

                // 2. Visual Scroll Wheel Connect (VSWC).
                if wheel != 0 && self.cfg.has_wheel_connect() {
                    let slots = self.cfg.wheel_slots_sorted();
                    wheel_changed |= self.wheel.apply_scroll(
                        wheel,
                        &slots,
                        self.cfg.wheel.sensitivity,
                        self.cfg.wheel.invert,
                        self.cfg.wheel.delay_ms,
                        self.cfg.wheel.smart_delay_reset,
                        now_ms(),
                    );
                }

                if key_changed || wheel_changed {
                    self.sync_stuck_timer();
                    self.render();
                }

                // 3. Gerakan sensor mouse 1:1: hanya akumulasi delta O(1) di sini,
                // render digabung pada timer 60 Hz agar mouse 1000-8000 Hz tetap super ringan.
                if self.cfg.mouse_pad.enabled
                    && (dx != 0 || dy != 0)
                    && self.mouse_pad.push_raw(dx, dy, absolute)
                {
                    self.set_trail_timer(true);
                }
            }
        }
    }

    fn handle_timer(&mut self, id: usize) {
        if !self.enabled {
            return;
        }
        match id {
            TIMER_STUCK_ID => {
                if self.keys.reconcile(now_ms(), STUCK_GRACE_MS, rawinput::is_vk_down) {
                    self.render();
                }
                self.sync_stuck_timer();
            }
            TIMER_TRAIL_ID => {
                if !self.cfg.mouse_pad.enabled {
                    self.mouse_pad.clear();
                    self.set_trail_timer(false);
                    return;
                }
                let out = self.mouse_pad.tick(now_ms(), self.cfg.mouse_pad.sensitivity);
                if out.changed {
                    self.render();
                }
                if !out.active {
                    self.set_trail_timer(false);
                }
            }
            TIMER_TOPMOST_ID if !MODAL_OPEN.get() => {
                reinforce_topmost(self.hwnd);
            }
            _ => {}
        }
    }

    fn handle_lbutton_down(&mut self) {
        if !self.edit || self.capture.is_some() {
            return;
        }
        let Some([x, y]) = cursor_screen_pos() else {
            return;
        };

        // 1. Cek handle resize di sudut kanan-bawah item terpilih terlebih dahulu.
        if let Some(item) = layout::hit_resize_handle(&self.cfg, self.scale, self.selected, x, y) {
            if let Some(rect) = layout::item_rect(&self.cfg, item, self.scale) {
                self.drag = Some(DragMode::Resize {
                    item,
                    start_cursor: [x, y],
                    start_w: rect.w,
                    start_h: rect.h,
                    live_info: None,
                });
                self.guides.clear();
                // SAFETY: mengambil capture mouse selama drag resize di mode edit.
                unsafe {
                    SetCapture(self.hwnd);
                }
                self.render();
                return;
            }
        }

        // 2. Cek klik pada item untuk dipindah (drag).
        if let Some((item, _)) = layout::hit_test(&self.cfg, self.scale, x, y) {
            let start_pos = self.cfg.item_pos(item).unwrap_or([0, 0]);
            self.selected = Some(item);
            self.guides.clear();
            self.drag = Some(DragMode::Move {
                item,
                start_cursor: [x, y],
                start_pos,
            });
            // SAFETY: mengambil capture mouse selama drag di mode edit.
            unsafe {
                SetCapture(self.hwnd);
            }
            self.render();
        } else if self.selected.is_some() {
            self.selected = None;
            self.guides.clear();
            self.render();
        }
    }

    fn handle_mouse_move(&mut self) {
        let Some([x, y]) = cursor_screen_pos() else {
            return;
        };
        let alt_bypass = rawinput::is_vk_down(VK_ALT_GENERIC);

        match &mut self.drag {
            Some(DragMode::Move {
                item,
                start_cursor,
                start_pos,
            }) => {
                let item = *item;
                let dx = x.saturating_sub(start_cursor[0]);
                let dy = y.saturating_sub(start_cursor[1]);
                let raw_pos = [
                    start_pos[0].saturating_add(dx),
                    start_pos[1].saturating_add(dy),
                ];

                let (final_pos, guides) = if alt_bypass {
                    (raw_pos, Vec::new())
                } else if let Some(cur) = layout::item_rect(&self.cfg, item, self.scale) {
                    let moving = RectI::new(raw_pos[0], raw_pos[1], cur.w, cur.h);
                    let others = layout::other_item_rects(&self.cfg, item, self.scale);
                    let default_gap = px(self.cfg.wasd.gap.max(6.0), self.scale);
                    let threshold = px(9.0, self.scale);
                    let res = layout::snap_position(moving, &others, default_gap, threshold);
                    (res.pos, res.guides)
                } else {
                    (raw_pos, Vec::new())
                };

                if self.cfg.item_pos(item) != Some(final_pos) || self.guides != guides {
                    self.cfg.set_item_pos(item, final_pos);
                    self.guides = guides;
                    self.render();
                }
            }
            Some(DragMode::Resize {
                item,
                start_cursor,
                start_w,
                start_h,
                live_info,
            }) => {
                let item = *item;
                let dx = x.saturating_sub(start_cursor[0]);
                let dy = y.saturating_sub(start_cursor[1]);
                let min_px = px(config::MIN_KEY_SIZE, self.scale);
                let raw_w = start_w.saturating_add(dx).max(min_px);
                let raw_h = start_h.saturating_add(dy).max(min_px);

                let (w_px, h_px, mw, mh) = if alt_bypass {
                    (raw_w, raw_h, false, false)
                } else {
                    let others = layout::other_item_rects(&self.cfg, item, self.scale);
                    let wasd_u = px(self.cfg.wasd.key_size, self.scale);
                    let threshold = px(8.0, self.scale);
                    layout::snap_size(raw_w, raw_h, &others, wasd_u, threshold)
                };

                let s = self.scale.max(0.25);
                let (w_dip, h_dip) = (w_px as f32 / s, h_px as f32 / s);
                self.cfg.set_item_wh(item, w_dip, h_dip);

                // Tampilkan ukuran aktif + status snap di banner mode edit.
                let actual = layout::item_rect(&self.cfg, item, self.scale)
                    .unwrap_or(RectI::new(0, 0, w_px, h_px));
                let snap_tag = match (mw, mh) {
                    (true, true) => " — Lebar & tinggi disamakan!",
                    (true, false) => " — Lebar disamakan!",
                    (false, true) => " — Tinggi disamakan!",
                    (false, false) => "",
                };
                *live_info = Some(format!(
                    "Resize: {} x {} px{snap_tag} (tahan Alt untuk bebas snap)",
                    (actual.w as f32 / s).round() as i32,
                    (actual.h as f32 / s).round() as i32
                ));
                self.render();
            }
            None => {}
        }
    }

    fn finish_drag(&mut self) {
        if let Some(drag) = self.drag.take() {
            // SAFETY: melepas mouse capture setelah drag/resize selesai.
            unsafe {
                let _ = ReleaseCapture();
            }
            self.guides.clear();
            if let DragMode::Move {
                item, start_pos, ..
            } = drag
            {
                if let Some(rect) = layout::item_rect(&self.cfg, item, self.scale) {
                    if !monitor::rect_visible(&rect) {
                        self.cfg.set_item_pos(item, start_pos);
                    }
                }
            }
            self.scale = window_dpi_scale(self.hwnd);
            self.render();
        }
    }

    fn is_over_resize_handle(&self) -> bool {
        if !self.edit {
            return false;
        }
        if matches!(self.drag, Some(DragMode::Resize { .. })) {
            return true;
        }
        let Some([x, y]) = cursor_screen_pos() else {
            return false;
        };
        layout::hit_resize_handle(&self.cfg, self.scale, self.selected, x, y).is_some()
    }

    fn handle_rbutton_up(&mut self) -> Option<ModalAction> {
        if !self.edit {
            return None;
        }
        self.finish_drag();
        if self.capture.is_some() {
            self.capture = None;
            self.render();
            return None;
        }
        let pos = cursor_screen_pos()?;
        let hit = layout::hit_test(&self.cfg, self.scale, pos[0], pos[1]);
        let (target_item, target_key) = match hit {
            Some((item, key)) => {
                self.selected = Some(item);
                self.render();
                (item, key)
            }
            None => (self.selected.unwrap_or(ItemRef::Wasd), None),
        };
        let entries = self.build_edit_menu(target_item, target_key);
        Some(ModalAction::EditMenu {
            pos,
            target_item,
            target_key,
            entries,
        })
    }

    fn build_profiles_submenu(&self) -> MenuEntry {
        let mut items = Vec::new();
        for &slot in &self.profiles.slots {
            let label = if slot == 1 {
                "Config 1 (Utama)".to_string()
            } else {
                format!("Config {slot}")
            };
            items.push(MenuEntry::item_ex(
                CMD_PROFILE_SELECT_BASE + slot,
                &label,
                true,
                slot == self.profiles.active,
            ));
        }
        items.push(MenuEntry::Separator);
        let can_add = self.profiles.slots.len() < config::MAX_PROFILES;
        items.push(MenuEntry::item_ex(
            CMD_PROFILE_NEW,
            "Buat Config baru (Default WASD)",
            can_add,
            false,
        ));
        items.push(MenuEntry::item_ex(
            CMD_PROFILE_DUPLICATE,
            "Duplikat Config aktif ke baru",
            can_add,
            false,
        ));
        let can_delete = self.profiles.active > 1 && self.profiles.slots.len() > 1;
        items.push(MenuEntry::item_ex(
            CMD_PROFILE_DELETE,
            &format!("Hapus Config {}", self.profiles.active),
            can_delete,
            false,
        ));
        MenuEntry::Submenu {
            text: format!("Config (Aktif: Config {})", self.profiles.active),
            enabled: true,
            items,
        }
    }

    fn build_wheel_sens_submenu(&self) -> MenuEntry {
        let cur = self.cfg.wheel.sensitivity;
        let items = WHEEL_SENS_PRESETS
            .iter()
            .enumerate()
            .map(|(i, &(val, label))| {
                MenuEntry::item_ex(
                    CMD_WHEEL_SENS_BASE + i as u32,
                    label,
                    true,
                    (cur - val).abs() < 0.04,
                )
            })
            .collect();
        MenuEntry::Submenu {
            text: format!("Sens Scroll ({:.2}x)", cur),
            enabled: true,
            items,
        }
    }

    fn build_wheel_delay_submenu(&self) -> MenuEntry {
        let cur = self.cfg.wheel.delay_ms;
        let mut items = Vec::with_capacity(WHEEL_DELAY_PRESETS.len() + 4);
        items.push(MenuEntry::item_ex(
            CMD_WHEEL_SMART_RESET,
            "Auto-reset delay (deteksi scroll baru)",
            true,
            self.cfg.wheel.smart_delay_reset,
        ));
        items.push(MenuEntry::Separator);
        for (i, &(ms, label)) in WHEEL_DELAY_PRESETS.iter().enumerate() {
            if i == 1 || i == 9 {
                items.push(MenuEntry::Separator);
            }
            items.push(MenuEntry::item_ex(
                CMD_WHEEL_DELAY_BASE + i as u32,
                label,
                true,
                cur == ms,
            ));
        }
        let cur_label = if cur == 0 {
            "Off".to_string()
        } else if cur < 1000 {
            format!("{cur} ms")
        } else if cur % 1000 == 0 {
            format!("{} s", cur / 1000)
        } else {
            format!("{:.1} s", cur as f32 / 1000.0)
        };
        MenuEntry::Submenu {
            text: format!("Delay Scroll ({cur_label})"),
            enabled: true,
            items,
        }
    }

    fn build_edit_menu(&self, target: ItemRef, hit_key: Option<KeyId>) -> Vec<MenuEntry> {
        let mut entries = Vec::new();
        entries.push(MenuEntry::item(CMD_ADD_KEY, "Tambah tombol keyboard..."));

        // Tambah tombol mouse + kotak sensor 1:1.
        let has_lmb = self.cfg.contains_key(KeyId::MOUSE_LEFT);
        let has_rmb = self.cfg.contains_key(KeyId::MOUSE_RIGHT);
        entries.push(MenuEntry::item_ex(
            CMD_ADD_LMB,
            if has_lmb {
                "Mouse Kiri (LMB) — sudah ada"
            } else {
                "Tambah Mouse Kiri (LMB)"
            },
            !has_lmb,
            has_lmb,
        ));
        entries.push(MenuEntry::item_ex(
            CMD_ADD_RMB,
            if has_rmb {
                "Mouse Kanan (RMB) — sudah ada"
            } else {
                "Tambah Mouse Kanan (RMB)"
            },
            !has_rmb,
            has_rmb,
        ));
        let has_mmb = self.cfg.contains_key(KeyId::MOUSE_MIDDLE);
        let has_mb4 = self.cfg.contains_key(KeyId::MOUSE_X1);
        let has_mb5 = self.cfg.contains_key(KeyId::MOUSE_X2);
        entries.push(MenuEntry::Submenu {
            text: "Tombol mouse lain".to_string(),
            enabled: true,
            items: vec![
                MenuEntry::item_ex(CMD_ADD_MMB, "Middle Click (MMB)", !has_mmb, has_mmb),
                MenuEntry::item_ex(CMD_ADD_MB4, "Side Back (MB4)", !has_mb4, has_mb4),
                MenuEntry::item_ex(CMD_ADD_MB5, "Side Forward (MB5)", !has_mb5, has_mb5),
            ],
        });
        entries.push(MenuEntry::item_ex(
            CMD_TOGGLE_MOUSEPAD,
            if self.cfg.mouse_pad.enabled {
                "Sembunyikan Mouse Sensor (1:1)"
            } else {
                "Tampilkan Mouse Sensor (1:1)"
            },
            true,
            self.cfg.mouse_pad.enabled,
        ));

        match target {
            ItemRef::Custom(idx) => {
                let label = self
                    .cfg
                    .keys
                    .get(idx)
                    .map(|k| k.visual.label.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("tombol");
                entries.push(MenuEntry::item(CMD_DELETE_ITEM, &format!("Hapus \"{label}\"")));
            }
            ItemRef::MousePad => {
                entries.push(MenuEntry::item(
                    CMD_DELETE_ITEM,
                    "Hapus Mouse Sensor (1:1)",
                ));
            }
            ItemRef::Wasd => {
                entries.push(MenuEntry::item_ex(
                    CMD_DELETE_ITEM,
                    "Hapus (grup WASD tidak bisa dihapus)",
                    false,
                    false,
                ));
            }
        }
        entries.push(MenuEntry::Separator);

        // Visual Scroll Wheel Connect (VSWC).
        if let ItemRef::Custom(idx) = target {
            let cur_slot = self.cfg.keys.get(idx).and_then(|k| k.wheel_slot);
            let mut witems = Vec::new();
            for slot in wheel::MIN_WHEEL_SLOT..=wheel::MAX_WHEEL_SLOT {
                let text = match self.cfg.wheel_slot_owner(slot) {
                    Some((owner_idx, _)) if owner_idx == idx => {
                        format!("Connect {slot} (Tombol ini)")
                    }
                    Some((_, lbl)) if !lbl.is_empty() => format!("Connect {slot} ({lbl})"),
                    _ => format!("Connect {slot}"),
                };
                witems.push(MenuEntry::item_ex(
                    CMD_WHEEL_CONNECT_BASE + u32::from(slot),
                    &text,
                    true,
                    cur_slot == Some(slot),
                ));
            }
            if cur_slot.is_some() {
                witems.push(MenuEntry::Separator);
                witems.push(MenuEntry::item(
                    CMD_WHEEL_UNSET_TARGET,
                    "Lepas dari Visual Wheel",
                ));
            }
            witems.push(MenuEntry::Separator);
            witems.push(self.build_wheel_sens_submenu());
            witems.push(self.build_wheel_delay_submenu());
            witems.push(MenuEntry::item_ex(
                CMD_WHEEL_INVERT,
                "Balik arah scroll",
                true,
                self.cfg.wheel.invert,
            ));
            if self.cfg.has_wheel_connect() {
                witems.push(MenuEntry::item(CMD_WHEEL_RESET_POS, "Reset ke Connect 1"));
                witems.push(MenuEntry::item(
                    CMD_WHEEL_CLEAR_ALL,
                    "Hapus semua Visual Wheel",
                ));
            }
            let title = match cur_slot {
                Some(s) => format!("Set Visual Wheel (Connect {s})"),
                None => "Set Visual Wheel".to_string(),
            };
            entries.push(MenuEntry::Submenu {
                text: title,
                enabled: true,
                items: witems,
            });
            entries.push(MenuEntry::Separator);
        } else if self.cfg.has_wheel_connect() {
            entries.push(MenuEntry::Submenu {
                text: "Visual Scroll Wheel".to_string(),
                enabled: true,
                items: vec![
                    self.build_wheel_sens_submenu(),
                    self.build_wheel_delay_submenu(),
                    MenuEntry::item_ex(
                        CMD_WHEEL_INVERT,
                        "Balik arah scroll",
                        true,
                        self.cfg.wheel.invert,
                    ),
                    MenuEntry::item(CMD_WHEEL_RESET_POS, "Reset ke Connect 1"),
                    MenuEntry::item(CMD_WHEEL_CLEAR_ALL, "Hapus semua Visual Wheel"),
                ],
            });
            entries.push(MenuEntry::Separator);
        }

        // Gambar normal & ditekan (atau Sensitivitas jika target adalah Mouse Sensor).
        match target {
            ItemRef::MousePad => {
                let cur_s = self.cfg.mouse_pad.sensitivity;
                let sens_items = MP_SENS_PRESETS
                    .iter()
                    .enumerate()
                    .map(|(i, &(val, label))| {
                        MenuEntry::item_ex(
                            CMD_MP_SENS_BASE + i as u32,
                            label,
                            true,
                            (cur_s - val).abs() < 0.04,
                        )
                    })
                    .collect();
                entries.push(MenuEntry::Submenu {
                    text: "Sensitivitas Mouse Sensor".to_string(),
                    enabled: true,
                    items: sens_items,
                });
            }
            ItemRef::Custom(idx) => {
                let vis = self.cfg.keys.get(idx).map(|k| &k.visual);
                entries.push(MenuEntry::item(CMD_IMG_NORMAL_TARGET, "Ganti gambar normal..."));
                entries.push(MenuEntry::item(CMD_IMG_PRESSED_TARGET, "Ganti gambar ditekan..."));
                if vis.is_some_and(|v| v.has_image()) {
                    let mut clr = Vec::new();
                    if vis.is_some_and(|v| v.image_normal.is_some()) {
                        clr.push(MenuEntry::item(CMD_CLR_NORMAL_TARGET, "Hapus gambar normal"));
                    }
                    if vis.is_some_and(|v| v.image_pressed.is_some()) {
                        clr.push(MenuEntry::item(CMD_CLR_PRESSED_TARGET, "Hapus gambar ditekan"));
                    }
                    entries.push(MenuEntry::Submenu {
                        text: "Hapus gambar".to_string(),
                        enabled: true,
                        items: clr,
                    });
                }
            }
            ItemRef::Wasd => {
                if let Some(k) = hit_key.filter(|k| k.is_wasd()) {
                    let lbl = self
                        .cfg
                        .wasd
                        .visual(k)
                        .map(|v| v.label.as_str())
                        .unwrap_or("WASD");
                    entries.push(MenuEntry::item(
                        CMD_IMG_NORMAL_TARGET,
                        &format!("Ganti gambar normal ({lbl})..."),
                    ));
                    entries.push(MenuEntry::item(
                        CMD_IMG_PRESSED_TARGET,
                        &format!("Ganti gambar ditekan ({lbl})..."),
                    ));
                } else {
                    entries.push(MenuEntry::Submenu {
                        text: "Ganti gambar normal (WASD)".to_string(),
                        enabled: true,
                        items: WASD_KEYS
                            .iter()
                            .enumerate()
                            .map(|(i, (_, name))| {
                                MenuEntry::item(
                                    CMD_WASD_IMG_NORMAL_BASE + i as u32,
                                    &format!("Tombol {name}..."),
                                )
                            })
                            .collect(),
                    });
                    entries.push(MenuEntry::Submenu {
                        text: "Ganti gambar ditekan (WASD)".to_string(),
                        enabled: true,
                        items: WASD_KEYS
                            .iter()
                            .enumerate()
                            .map(|(i, (_, name))| {
                                MenuEntry::item(
                                    CMD_WASD_IMG_PRESSED_BASE + i as u32,
                                    &format!("Tombol {name}..."),
                                )
                            })
                            .collect(),
                    });
                }

                let mut clr = Vec::new();
                for (i, (k, name)) in WASD_KEYS.iter().enumerate() {
                    if let Some(v) = self.cfg.wasd.visual(*k) {
                        if v.image_normal.is_some() {
                            clr.push(MenuEntry::item(
                                CMD_WASD_CLR_NORMAL_BASE + i as u32,
                                &format!("Hapus normal {name}"),
                            ));
                        }
                        if v.image_pressed.is_some() {
                            clr.push(MenuEntry::item(
                                CMD_WASD_CLR_PRESSED_BASE + i as u32,
                                &format!("Hapus ditekan {name}"),
                            ));
                        }
                    }
                }
                if !clr.is_empty() {
                    entries.push(MenuEntry::Submenu {
                        text: "Hapus gambar (WASD)".to_string(),
                        enabled: true,
                        items: clr,
                    });
                }
            }
        }

        entries.push(MenuEntry::Separator);

        // Submenu Ukuran (+ aksi Samakan ukuran).
        let cur_h = self.cfg.item_height(target);
        let mut size_items = vec![
            MenuEntry::item(CMD_SIZE_UP, "Perbesar (+15%)"),
            MenuEntry::item(CMD_SIZE_DOWN, "Perkecil (-15%)"),
        ];

        match target {
            ItemRef::Custom(idx) => {
                size_items.push(MenuEntry::Separator);
                size_items.push(MenuEntry::item(CMD_SIZE_MATCH_NEAREST, "Samakan ukuran ke tombol terdekat"));
                size_items.push(MenuEntry::item(CMD_SIZE_MATCH_WASD, "Samakan ukuran ke WASD"));
                size_items.push(MenuEntry::item(
                    CMD_SIZE_ALL_HEIGHT,
                    "Samakan tinggi semua tombol ke ini",
                ));
                size_items.push(MenuEntry::item(
                    CMD_SIZE_ALL_WH,
                    "Samakan lebar & tinggi semua tombol ke ini",
                ));
                size_items.push(MenuEntry::Separator);
                size_items.push(MenuEntry::item(CMD_WIDTH_UP, "Lebar +10%"));
                size_items.push(MenuEntry::item(CMD_WIDTH_DOWN, "Lebar -10%"));
                size_items.push(MenuEntry::item(CMD_HEIGHT_UP, "Tinggi +10%"));
                size_items.push(MenuEntry::item(CMD_HEIGHT_DOWN, "Tinggi -10%"));
                size_items.push(MenuEntry::Separator);
                for (i, &preset) in SIZE_PRESETS.iter().enumerate() {
                    size_items.push(MenuEntry::item_ex(
                        CMD_SIZE_PRESET_BASE + i as u32,
                        &format!("Tinggi {} px", preset as i32),
                        true,
                        (cur_h - preset).abs() < 1.5,
                    ));
                }
                if let Some(wf) = self.cfg.width_factor(idx) {
                    size_items.push(MenuEntry::Separator);
                    for (i, &f) in WIDTH_PRESETS.iter().enumerate() {
                        size_items.push(MenuEntry::item_ex(
                            CMD_WIDTH_PRESET_BASE + i as u32,
                            &format!("Lebar {f}x"),
                            true,
                            (wf - f).abs() < 0.08,
                        ));
                    }
                }
            }
            ItemRef::Wasd => {
                size_items.push(MenuEntry::Separator);
                size_items.push(MenuEntry::item(
                    CMD_SIZE_ALL_HEIGHT,
                    "Samakan tinggi semua tombol ke WASD",
                ));
                size_items.push(MenuEntry::Separator);
                for (i, &preset) in SIZE_PRESETS.iter().enumerate() {
                    size_items.push(MenuEntry::item_ex(
                        CMD_SIZE_PRESET_BASE + i as u32,
                        &format!("{} px", preset as i32),
                        true,
                        (cur_h - preset).abs() < 1.5,
                    ));
                }
            }
            ItemRef::MousePad => {
                size_items.push(MenuEntry::Separator);
                for (i, &preset) in MP_SIZE_PRESETS.iter().enumerate() {
                    size_items.push(MenuEntry::item_ex(
                        CMD_MP_SIZE_PRESET_BASE + i as u32,
                        &format!("{} x {} px", preset as i32, preset as i32),
                        true,
                        (cur_h - preset).abs() < 2.0,
                    ));
                }
            }
        }
        let size_label = match target {
            ItemRef::Wasd => "Ukuran (Grup WASD)",
            ItemRef::Custom(_) => "Ukuran",
            ItemRef::MousePad => "Ukuran (Mouse Sensor 1:1)",
        };
        entries.push(MenuEntry::Submenu {
            text: size_label.to_string(),
            enabled: true,
            items: size_items,
        });

        // Submenu Opacity.
        let cur_op = self.cfg.item_opacity(target);
        let opacity_items = OPACITY_PRESETS
            .iter()
            .enumerate()
            .map(|(i, &op)| {
                MenuEntry::item_ex(
                    CMD_OPACITY_BASE + i as u32,
                    &format!("{}%", (op * 100.0).round() as i32),
                    true,
                    (cur_op - op).abs() < 0.03,
                )
            })
            .collect();
        entries.push(MenuEntry::Submenu {
            text: "Opacity".to_string(),
            enabled: true,
            items: opacity_items,
        });

        entries.push(MenuEntry::item(CMD_RESET_POS, "Reset posisi"));
        entries.push(self.build_profiles_submenu());
        entries.push(MenuEntry::Separator);
        entries.push(MenuEntry::item(CMD_TOGGLE_EDIT, "Selesai edit (Shift+\\)"));
        entries.push(MenuEntry::item(
            CMD_TOGGLE_ENABLED,
            "Nonaktifkan overlay (Shift+])",
        ));
        if !self.elevated {
            entries.push(MenuEntry::item(
                CMD_ELEVATE,
                "Jalankan ulang sebagai administrator",
            ));
        }
        entries.push(MenuEntry::item(CMD_EXIT, "Keluar aplikasi"));
        entries
    }

    fn build_tray_menu(&self) -> Vec<MenuEntry> {
        let mut entries = Vec::new();
        entries.push(MenuEntry::item_ex(
            CMD_TOGGLE_ENABLED,
            if self.enabled {
                "Nonaktifkan overlay (Shift+])"
            } else {
                "Aktifkan overlay (Shift+])"
            },
            true,
            self.enabled,
        ));
        entries.push(MenuEntry::item(
            CMD_TOGGLE_EDIT,
            if self.edit {
                "Selesai edit (Shift+\\)"
            } else {
                "Mode edit (Shift+\\)"
            },
        ));
        entries.push(self.build_profiles_submenu());
        entries.push(MenuEntry::item(CMD_RESET_POS, "Reset posisi"));
        if !self.elevated {
            entries.push(MenuEntry::item(
                CMD_ELEVATE,
                "Jalankan ulang sebagai administrator",
            ));
        }
        entries.push(MenuEntry::Separator);
        entries.push(MenuEntry::item(CMD_EXIT, "Keluar aplikasi"));
        entries
    }

    fn handle_tray_event(&mut self, lparam: LPARAM) -> Option<ModalAction> {
        let msg = (lparam.0 & 0xFFFF) as u32;
        match msg {
            WM_LBUTTONDBLCLK => self.toggle_edit_mode(),
            WM_RBUTTONUP => {
                let pos = cursor_screen_pos()?;
                Some(ModalAction::TrayMenu {
                    pos,
                    entries: self.build_tray_menu(),
                })
            }
            _ => None,
        }
    }

    fn any_other_profile_uses_image(&self, name: &str) -> bool {
        for &slot in &self.profiles.slots {
            if slot == self.profiles.active {
                continue;
            }
            let out =
                config::load_secured(&self.paths.config_for_slot(slot), self.crypto.as_ref());
            if out.config.image_in_use(name) {
                return true;
            }
        }
        false
    }

    fn cleanup_unused_image(&mut self, old: Option<String>) {
        if let Some(name) = old {
            if !self.cfg.image_in_use(&name) && !self.any_other_profile_uses_image(&name) {
                self.images.forget_and_delete(&name);
            }
        }
    }

    fn reload_active_profile_state(&mut self) {
        self.finish_drag();
        self.capture = None;
        self.keys.clear();
        self.mouse_pad.clear();
        self.sync_stuck_timer();
        self.set_trail_timer(false);

        for (name, sha256) in self.cfg.all_image_entries() {
            self.images.ensure(&name, sha256.as_deref());
        }
        self.wheel.reset(&self.cfg.wheel_slots_sorted());
        self.selected = if self.edit { Some(ItemRef::Wasd) } else { None };
        self.ensure_positions_visible();
        self.sync_mouse_raw_input();
        self.render();
        if !self.edit {
            self.text.release_font();
        }
    }

    fn switch_profile(&mut self, target_slot: u32) -> Option<ModalAction> {
        if target_slot == self.profiles.active || !self.profiles.slots.contains(&target_slot) {
            return None;
        }
        if let Err(e) = self.save_active_config() {
            log_warn!("gagal menyimpan Config {} sebelum berpindah: {e}", self.profiles.active);
        }
        let path = self.paths.config_for_slot(target_slot);
        let outcome = config::load_secured(&path, self.crypto.as_ref());
        self.profiles.active = target_slot;
        self.cfg = outcome.config;
        if let Err(e) =
            config::save_profile_index(&self.paths.profiles, &self.profiles, self.crypto.as_ref())
        {
            log_warn!("gagal menyimpan profiles.json: {e}");
        }
        self.reload_active_profile_state();
        outcome.problem.map(|p| ModalAction::ShowMessage {
            text: format!("Config {target_slot} rusak/dimodifikasi ({p}); dipulihkan ke backup/default."),
            kind: MsgKind::Warning,
        })
    }

    fn create_profile(&mut self, duplicate_current: bool) -> Option<ModalAction> {
        if let Err(e) = self.save_active_config() {
            log_warn!("gagal menyimpan Config {} sebelum membuat baru: {e}", self.profiles.active);
        }
        let Some(new_slot) = self.profiles.create_next() else {
            return Some(ModalAction::ShowMessage {
                text: format!("Jumlah config sudah mencapai batas maksimal ({}).", config::MAX_PROFILES),
                kind: MsgKind::Warning,
            });
        };
        // Config baru default-nya HANYA WASD saja (kecuali user memilih Duplikat).
        self.cfg = if duplicate_current {
            self.cfg.clone()
        } else {
            Config::default()
        };
        self.reload_active_profile_state();
        if let Err(e) = self.save_active_config() {
            log_error!("gagal menyimpan Config {new_slot}: {e}");
            return Some(ModalAction::ShowMessage {
                text: format!("Config {new_slot} dibuat, tetapi gagal disimpan ke disk: {e}"),
                kind: MsgKind::Error,
            });
        }
        None
    }

    fn delete_active_profile(&mut self) -> Option<ModalAction> {
        let old_slot = self.profiles.active;
        if !self.profiles.remove_slot(old_slot) {
            return None;
        }
        config::delete_config_files(&self.paths.config_for_slot(old_slot));
        let next_slot = self.profiles.active;
        let outcome = config::load_secured(&self.paths.config_for_slot(next_slot), self.crypto.as_ref());
        self.cfg = outcome.config;
        if let Err(e) =
            config::save_profile_index(&self.paths.profiles, &self.profiles, self.crypto.as_ref())
        {
            log_warn!("gagal menyimpan profiles.json setelah hapus: {e}");
        }
        self.reload_active_profile_state();
        None
    }

    fn toggle_mousepad(&mut self) {
        self.cfg.mouse_pad.enabled = !self.cfg.mouse_pad.enabled;
        if self.cfg.mouse_pad.enabled {
            self.ensure_positions_visible();
            self.selected = Some(ItemRef::MousePad);
        } else {
            self.mouse_pad.clear();
            self.set_trail_timer(false);
            if self.selected == Some(ItemRef::MousePad) {
                self.selected = Some(ItemRef::Wasd);
            }
        }
        self.sync_mouse_raw_input();
        self.render();
    }

    fn apply_menu_command(
        &mut self,
        cmd: u32,
        target_item: ItemRef,
        target_key: Option<KeyId>,
    ) -> Option<ModalAction> {
        if cmd == 0 {
            return None;
        }
        let target_item = if self.cfg.item_exists(target_item) {
            target_item
        } else {
            ItemRef::Wasd
        };

        match cmd {
            CMD_ADD_KEY => {
                self.capture = Some(CaptureState {
                    pending_shift: None,
                    alert: None,
                });
                self.render();
                None
            }
            CMD_ADD_LMB | CMD_ADD_RMB | CMD_ADD_MMB | CMD_ADD_MB4 | CMD_ADD_MB5 => {
                let key = match cmd {
                    CMD_ADD_LMB => KeyId::MOUSE_LEFT,
                    CMD_ADD_RMB => KeyId::MOUSE_RIGHT,
                    CMD_ADD_MMB => KeyId::MOUSE_MIDDLE,
                    CMD_ADD_MB4 => KeyId::MOUSE_X1,
                    _ => KeyId::MOUSE_X2,
                };
                if self.add_and_place_key(key).is_ok() {
                    self.render();
                }
                None
            }
            CMD_TOGGLE_MOUSEPAD => {
                self.toggle_mousepad();
                None
            }
            CMD_DELETE_ITEM => {
                match target_item {
                    ItemRef::Custom(idx) => {
                        if let Some(removed) = self.cfg.remove_key(idx) {
                            self.keys.release(removed.code);
                            self.sync_stuck_timer();
                            self.cleanup_unused_image(removed.visual.image_normal);
                            self.cleanup_unused_image(removed.visual.image_pressed);
                            self.selected = Some(ItemRef::Wasd);
                            self.wheel.ensure_valid(&self.cfg.wheel_slots_sorted());
                            self.sync_mouse_raw_input();
                            self.render();
                        }
                    }
                    ItemRef::MousePad => {
                        if self.cfg.mouse_pad.enabled {
                            self.toggle_mousepad();
                        }
                    }
                    ItemRef::Wasd => {}
                }
                None
            }
            CMD_IMG_NORMAL_TARGET | CMD_IMG_PRESSED_TARGET => {
                let pressed = cmd == CMD_IMG_PRESSED_TARGET;
                let key = match target_item {
                    ItemRef::Wasd => target_key.filter(|k| k.is_wasd()).unwrap_or(KeyId::W),
                    ItemRef::Custom(idx) => self.cfg.keys.get(idx)?.code,
                    ItemRef::MousePad => return None,
                };
                let lbl = self
                    .cfg
                    .visual(target_item, key)
                    .map(|v| v.label.as_str())
                    .unwrap_or("Tombol");
                let state_str = if pressed { "ditekan" } else { "normal" };
                Some(ModalAction::PickImage {
                    item: target_item,
                    key,
                    pressed,
                    title: format!("Pilih gambar PNG {state_str} untuk {lbl}"),
                })
            }
            CMD_CLR_NORMAL_TARGET | CMD_CLR_PRESSED_TARGET => {
                let pressed = cmd == CMD_CLR_PRESSED_TARGET;
                if let ItemRef::Custom(idx) = target_item {
                    let old = self.cfg.keys.get_mut(idx).and_then(|k| {
                        if pressed {
                            k.visual.image_pressed_sha256 = None;
                            k.visual.image_pressed.take()
                        } else {
                            k.visual.image_normal_sha256 = None;
                            k.visual.image_normal.take()
                        }
                    });
                    self.cleanup_unused_image(old);
                    self.render();
                }
                None
            }
            c if (CMD_WASD_IMG_NORMAL_BASE..CMD_WASD_IMG_NORMAL_BASE + 4).contains(&c) => {
                let (key, name) = WASD_KEYS[(c - CMD_WASD_IMG_NORMAL_BASE) as usize];
                Some(ModalAction::PickImage {
                    item: ItemRef::Wasd,
                    key,
                    pressed: false,
                    title: format!("Pilih gambar PNG normal untuk {name}"),
                })
            }
            c if (CMD_WASD_IMG_PRESSED_BASE..CMD_WASD_IMG_PRESSED_BASE + 4).contains(&c) => {
                let (key, name) = WASD_KEYS[(c - CMD_WASD_IMG_PRESSED_BASE) as usize];
                Some(ModalAction::PickImage {
                    item: ItemRef::Wasd,
                    key,
                    pressed: true,
                    title: format!("Pilih gambar PNG ditekan untuk {name}"),
                })
            }
            c if (CMD_WASD_CLR_NORMAL_BASE..CMD_WASD_CLR_NORMAL_BASE + 4).contains(&c) => {
                let (key, _) = WASD_KEYS[(c - CMD_WASD_CLR_NORMAL_BASE) as usize];
                let old = self.cfg.wasd.visual_mut(key).and_then(|v| {
                    v.image_normal_sha256 = None;
                    v.image_normal.take()
                });
                self.cleanup_unused_image(old);
                self.render();
                None
            }
            c if (CMD_WASD_CLR_PRESSED_BASE..CMD_WASD_CLR_PRESSED_BASE + 4).contains(&c) => {
                let (key, _) = WASD_KEYS[(c - CMD_WASD_CLR_PRESSED_BASE) as usize];
                let old = self.cfg.wasd.visual_mut(key).and_then(|v| {
                    v.image_pressed_sha256 = None;
                    v.image_pressed.take()
                });
                self.cleanup_unused_image(old);
                self.render();
                None
            }
            CMD_SIZE_UP => {
                self.cfg.scale_item(target_item, 1.15);
                self.render();
                None
            }
            CMD_SIZE_DOWN => {
                self.cfg.scale_item(target_item, 1.0 / 1.15);
                self.render();
                None
            }
            CMD_SIZE_MATCH_WASD => {
                let u = self.cfg.wasd.key_size;
                self.cfg.set_item_wh(target_item, u, u);
                self.render();
                None
            }
            CMD_SIZE_MATCH_NEAREST => {
                if let Some((w, h)) = layout::nearest_other_key_dip(&self.cfg, target_item, self.scale)
                {
                    self.cfg.set_item_wh(target_item, w, h);
                    self.render();
                }
                None
            }
            CMD_SIZE_ALL_HEIGHT => {
                let h = self.cfg.item_height(target_item);
                self.cfg.match_all_custom_height(h);
                self.render();
                None
            }
            CMD_SIZE_ALL_WH => {
                if let ItemRef::Custom(idx) = target_item {
                    if let Some(k) = self.cfg.keys.get(idx) {
                        let (w, h) = (k.width, k.height);
                        self.cfg.match_all_custom_wh(w, h);
                        self.render();
                    }
                }
                None
            }
            CMD_WIDTH_UP => {
                if let ItemRef::Custom(idx) = target_item {
                    self.cfg.adjust_custom_wh(idx, 1.10, 1.0);
                    self.render();
                }
                None
            }
            CMD_WIDTH_DOWN => {
                if let ItemRef::Custom(idx) = target_item {
                    self.cfg.adjust_custom_wh(idx, 1.0 / 1.10, 1.0);
                    self.render();
                }
                None
            }
            CMD_HEIGHT_UP => {
                if let ItemRef::Custom(idx) = target_item {
                    self.cfg.adjust_custom_wh(idx, 1.0, 1.10);
                    self.render();
                }
                None
            }
            CMD_HEIGHT_DOWN => {
                if let ItemRef::Custom(idx) = target_item {
                    self.cfg.adjust_custom_wh(idx, 1.0, 1.0 / 1.10);
                    self.render();
                }
                None
            }
            c if (CMD_SIZE_PRESET_BASE..CMD_SIZE_PRESET_BASE + SIZE_PRESETS.len() as u32)
                .contains(&c) =>
            {
                let h = SIZE_PRESETS[(c - CMD_SIZE_PRESET_BASE) as usize];
                self.cfg.set_item_height(target_item, h);
                self.render();
                None
            }
            c if (CMD_MP_SIZE_PRESET_BASE..CMD_MP_SIZE_PRESET_BASE + MP_SIZE_PRESETS.len() as u32)
                .contains(&c) =>
            {
                let side = MP_SIZE_PRESETS[(c - CMD_MP_SIZE_PRESET_BASE) as usize];
                self.cfg.set_item_height(ItemRef::MousePad, side);
                self.render();
                None
            }
            c if (CMD_WIDTH_PRESET_BASE..CMD_WIDTH_PRESET_BASE + WIDTH_PRESETS.len() as u32)
                .contains(&c) =>
            {
                if let ItemRef::Custom(idx) = target_item {
                    let f = WIDTH_PRESETS[(c - CMD_WIDTH_PRESET_BASE) as usize];
                    self.cfg.set_width_factor(idx, f);
                    self.render();
                }
                None
            }
            c if (CMD_OPACITY_BASE..CMD_OPACITY_BASE + OPACITY_PRESETS.len() as u32)
                .contains(&c) =>
            {
                let op = OPACITY_PRESETS[(c - CMD_OPACITY_BASE) as usize];
                self.cfg.set_item_opacity(target_item, op);
                self.render();
                None
            }
            c if (CMD_MP_SENS_BASE..CMD_MP_SENS_BASE + MP_SENS_PRESETS.len() as u32)
                .contains(&c) =>
            {
                let (sens, _) = MP_SENS_PRESETS[(c - CMD_MP_SENS_BASE) as usize];
                self.cfg.set_mousepad_sensitivity(sens);
                None
            }
            c if (CMD_PROFILE_SELECT_BASE + 1..=CMD_PROFILE_SELECT_BASE + 99).contains(&c) => {
                let slot = c - CMD_PROFILE_SELECT_BASE;
                self.switch_profile(slot)
            }
            CMD_PROFILE_NEW => self.create_profile(false),
            CMD_PROFILE_DUPLICATE => self.create_profile(true),
            CMD_PROFILE_DELETE => self.delete_active_profile(),
            c if (CMD_WHEEL_CONNECT_BASE + u32::from(wheel::MIN_WHEEL_SLOT)
                ..=CMD_WHEEL_CONNECT_BASE + u32::from(wheel::MAX_WHEEL_SLOT))
                .contains(&c) =>
            {
                if let ItemRef::Custom(idx) = target_item {
                    let slot = (c - CMD_WHEEL_CONNECT_BASE) as u8;
                    self.cfg.set_wheel_slot(idx, Some(slot));
                    self.wheel.ensure_valid(&self.cfg.wheel_slots_sorted());
                    self.sync_mouse_raw_input();
                    self.render();
                }
                None
            }
            CMD_WHEEL_UNSET_TARGET => {
                if let ItemRef::Custom(idx) = target_item {
                    self.cfg.set_wheel_slot(idx, None);
                    self.wheel.ensure_valid(&self.cfg.wheel_slots_sorted());
                    self.sync_mouse_raw_input();
                    self.render();
                }
                None
            }
            CMD_WHEEL_CLEAR_ALL => {
                self.cfg.clear_all_wheel_slots();
                self.wheel.ensure_valid(&[]);
                self.sync_mouse_raw_input();
                self.render();
                None
            }
            CMD_WHEEL_RESET_POS => {
                self.wheel.reset(&self.cfg.wheel_slots_sorted());
                self.render();
                None
            }
            CMD_WHEEL_INVERT => {
                self.cfg.wheel.invert = !self.cfg.wheel.invert;
                None
            }
            CMD_WHEEL_SMART_RESET => {
                self.cfg.wheel.smart_delay_reset = !self.cfg.wheel.smart_delay_reset;
                None
            }
            c if (CMD_WHEEL_SENS_BASE..CMD_WHEEL_SENS_BASE + WHEEL_SENS_PRESETS.len() as u32)
                .contains(&c) =>
            {
                let (sens, _) = WHEEL_SENS_PRESETS[(c - CMD_WHEEL_SENS_BASE) as usize];
                self.cfg.set_wheel_sensitivity(sens);
                None
            }
            c if (CMD_WHEEL_DELAY_BASE..CMD_WHEEL_DELAY_BASE + WHEEL_DELAY_PRESETS.len() as u32)
                .contains(&c) =>
            {
                let (ms, _) = WHEEL_DELAY_PRESETS[(c - CMD_WHEEL_DELAY_BASE) as usize];
                self.cfg.set_wheel_delay_ms(ms);
                None
            }
            CMD_RESET_POS => {
                self.reset_all_positions();
                if !self.edit {
                    if let Err(e) = self.save_active_config() {
                        log_error!("gagal menyimpan config setelah reset posisi: {e}");
                    }
                }
                None
            }
            CMD_TOGGLE_EDIT => self.toggle_edit_mode(),
            CMD_TOGGLE_ENABLED => self.toggle_enabled(),
            CMD_ELEVATE => self.request_elevate(),
            CMD_EXIT => {
                self.save_and_quit();
                None
            }
            _ => None,
        }
    }

    fn apply_picked_image(
        &mut self,
        item: ItemRef,
        key: KeyId,
        pressed: bool,
        path: PathBuf,
    ) -> Option<ModalAction> {
        if !self.cfg.item_exists(item) {
            return None;
        }
        match self.images.import(&path, key, pressed) {
            Ok((new_name, sha256)) => {
                let old = self.cfg.visual_mut(item, key).and_then(|v| {
                    if pressed {
                        v.image_pressed_sha256 = Some(sha256);
                        v.image_pressed.replace(new_name)
                    } else {
                        v.image_normal_sha256 = Some(sha256);
                        v.image_normal.replace(new_name)
                    }
                });
                self.cleanup_unused_image(old);
                self.render();
                None
            }
            Err(e) => {
                log_warn!("gagal impor gambar: {e}");
                Some(ModalAction::ShowMessage {
                    text: format!("Gambar tidak bisa dipakai: {e}"),
                    kind: MsgKind::Warning,
                })
            }
        }
    }

    fn request_elevate(&mut self) -> Option<ModalAction> {
        if let Err(e) = self.save_active_config() {
            log_warn!("gagal menyimpan config sebelum restart admin: {e}");
        }
        match elevation::restart_elevated(self.crypto.as_ref()) {
            Ok(()) => {
                log_info!("meluncurkan ulang sebagai administrator");
                // SAFETY: menutup jendela utama agar mutex segera dilepas untuk instance baru.
                unsafe {
                    let _ = DestroyWindow(self.hwnd);
                }
                None
            }
            Err(e) => {
                log_warn!("gagal jalankan ulang sebagai administrator: {e}");
                Some(ModalAction::ShowMessage {
                    text: format!("Tidak bisa menjalankan ulang sebagai administrator:\n{e}"),
                    kind: MsgKind::Warning,
                })
            }
        }
    }

    fn save_and_quit(&mut self) {
        if let Err(e) = self.save_active_config() {
            log_error!("gagal menyimpan config saat keluar: {e}");
        }
        // SAFETY: menghancurkan jendela milik sendiri -> WM_DESTROY -> PostQuitMessage(0).
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }

    fn handle_dpi_changed(&mut self, wparam: WPARAM) {
        let new_dpi = (wparam.0 & 0xFFFF) as u32;
        if new_dpi > 0 {
            self.scale = new_dpi.clamp(48, 480) as f32 / 96.0;
        } else {
            self.scale = window_dpi_scale(self.hwnd);
        }
        self.ensure_positions_visible();
        self.render();
        if !self.edit {
            self.text.release_font();
        }
    }

    fn handle_display_change(&mut self) {
        self.scale = window_dpi_scale(self.hwnd);
        self.ensure_positions_visible();
        self.render();
        if self.enabled {
            reinforce_topmost(self.hwnd);
        }
        if !self.edit {
            self.text.release_font();
        }
    }

    fn handle_taskbar_created(&mut self) {
        if self.tray.readd() {
            log_info!("ikon tray dipulihkan setelah Explorer restart");
        }
    }

    fn pop_startup_notice(&mut self) -> Option<ModalAction> {
        if self.startup_notices.is_empty() {
            None
        } else {
            let (text, kind) = self.startup_notices.remove(0);
            Some(ModalAction::ShowMessage { text, kind })
        }
    }
}

/// Meminjam state aplikasi secara singkat dan aman (tidak pernah panic jika re-entrant).
fn with_app<R>(f: impl FnOnce(&mut AppState) -> R) -> Option<R> {
    APP.with(|cell| {
        let Ok(mut borrow) = cell.try_borrow_mut() else {
            log_warn!("re-entrancy terdeteksi saat state sedang dipinjam; pesan dilewati");
            return None;
        };
        borrow.as_mut().map(f)
    })
}

/// Menjalankan aksi modal (menu, file picker, MessageBox) TANPA memegang borrow RefCell.
fn run_modal_chain(hwnd: HWND, initial: Option<ModalAction>) {
    let Some(mut next) = initial else {
        return;
    };
    if MODAL_OPEN.replace(true) {
        return;
    }
    loop {
        let follow_up = match next {
            ModalAction::EditMenu {
                pos,
                target_item,
                target_key,
                entries,
            } => {
                let cmd = menu::track(hwnd, &entries, pos[0], pos[1]);
                with_app(|app| app.apply_menu_command(cmd, target_item, target_key)).flatten()
            }
            ModalAction::TrayMenu { pos, entries } => {
                let cmd = menu::track(hwnd, &entries, pos[0], pos[1]);
                with_app(|app| app.apply_menu_command(cmd, ItemRef::Wasd, None)).flatten()
            }
            ModalAction::PickImage {
                item,
                key,
                pressed,
                title,
            } => {
                if let Some(path) = dialogs::open_png(hwnd, &title) {
                    with_app(|app| app.apply_picked_image(item, key, pressed, path)).flatten()
                } else {
                    None
                }
            }
            ModalAction::ShowMessage { text, kind } => {
                dialogs::message_box(hwnd, &text, kind);
                with_app(|app| app.pop_startup_notice()).flatten()
            }
        };
        match follow_up {
            Some(action) => next = action,
            None => break,
        }
    }
    MODAL_OPEN.set(false);
}

unsafe extern "system" fn desktop_switch_proc(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _thread: u32,
    _time: u32,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let raw = MAIN_HWND.get();
        if raw != 0 {
            let hwnd = HWND(raw as *mut std::ffi::c_void);
            // SAFETY: PostMessageW aman dari callback hook; memproses di message loop utama.
            unsafe {
                let _ = PostMessageW(hwnd, WM_APP_DESKTOP_SWITCH, WPARAM(0), LPARAM(0));
            }
        }
    }));
}

fn dispatch_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let taskbar_msg = TASKBAR_CREATED_MSG.get();
    if taskbar_msg != 0 && msg == taskbar_msg {
        with_app(|app| app.handle_taskbar_created());
        return LRESULT(0);
    }

    match msg {
        WM_INPUT => {
            with_app(|app| app.handle_raw_input(lparam));
            // SAFETY: dokumentasi WM_INPUT menganjurkan meneruskan ke DefWindowProcW untuk cleanup.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_HOTKEY => {
            let modal = with_app(|app| app.handle_hotkey(wparam.0 as i32)).flatten();
            run_modal_chain(hwnd, modal);
            LRESULT(0)
        }
        WM_TIMER => {
            with_app(|app| app.handle_timer(wparam.0));
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            with_app(|app| app.handle_lbutton_down());
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            with_app(|app| app.handle_mouse_move());
            LRESULT(0)
        }
        WM_LBUTTONUP | WM_CAPTURECHANGED => {
            with_app(|app| app.finish_drag());
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let modal = with_app(|app| app.handle_rbutton_up()).flatten();
            run_modal_chain(hwnd, modal);
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let cursor_mode = with_app(|app| {
                if !app.edit {
                    0
                } else if app.is_over_resize_handle() {
                    2
                } else {
                    1
                }
            })
            .unwrap_or(0);
            if cursor_mode > 0 {
                let id = if cursor_mode == 2 {
                    IDC_SIZENWSE
                } else {
                    IDC_SIZEALL
                };
                // SAFETY: memuat kursor sistem standar (shared, tidak perlu di-destroy).
                if let Ok(cur) = unsafe { LoadCursorW(None, id) } {
                    // SAFETY: mengatur kursor untuk jendela saat ini.
                    unsafe {
                        SetCursor(cur);
                    }
                    return LRESULT(1);
                }
            }
            // SAFETY: default handler Win32.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_TRAY_ICON => {
            let modal = with_app(|app| app.handle_tray_event(lparam)).flatten();
            run_modal_chain(hwnd, modal);
            LRESULT(0)
        }
        WM_APP_STARTUP_NOTICE => {
            let modal = with_app(|app| app.pop_startup_notice()).flatten();
            run_modal_chain(hwnd, modal);
            LRESULT(0)
        }
        WM_APP_DESKTOP_SWITCH => {
            with_app(|app| {
                app.clear_all_inputs();
                if app.enabled {
                    reinforce_topmost(app.hwnd);
                }
            });
            LRESULT(0)
        }
        WM_WTSSESSION_CHANGE => {
            let ev = wparam.0 as u32;
            if matches!(
                ev,
                WTS_SESSION_LOCK
                    | WTS_SESSION_UNLOCK
                    | WTS_CONSOLE_DISCONNECT
                    | WTS_REMOTE_DISCONNECT
            ) {
                with_app(|app| app.clear_all_inputs());
            }
            LRESULT(0)
        }
        WM_POWERBROADCAST => {
            let ev = wparam.0 as u32;
            if matches!(
                ev,
                PBT_APMSUSPEND | PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND
            ) {
                with_app(|app| {
                    app.clear_all_inputs();
                    if app.enabled {
                        reinforce_topmost(app.hwnd);
                    }
                });
            }
            LRESULT(1)
        }
        WM_DPICHANGED => {
            with_app(|app| app.handle_dpi_changed(wparam));
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            with_app(|app| app.handle_display_change());
            LRESULT(0)
        }
        WM_CLOSE => {
            with_app(|app| app.save_and_quit());
            LRESULT(0)
        }
        WM_DESTROY => {
            rawinput::unregister();
            // SAFETY: menghentikan semua timer jendela.
            unsafe {
                let _ = KillTimer(hwnd, TIMER_STUCK_ID);
                let _ = KillTimer(hwnd, TIMER_TOPMOST_ID);
                let _ = KillTimer(hwnd, TIMER_TRAIL_ID);
            }
            APP.with(|cell| {
                if let Ok(mut b) = cell.try_borrow_mut() {
                    *b = None;
                }
            });
            MAIN_HWND.set(0);
            // SAFETY: mengakhiri GetMessageW loop di thread ini.
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => {
            // SAFETY: meneruskan pesan lain ke handler default Win32.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
    }
}

unsafe extern "system" fn wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match catch_unwind(AssertUnwindSafe(|| dispatch_wndproc(hwnd, msg, wparam, lparam))) {
        Ok(res) => res,
        Err(payload) => {
            let detail = payload
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                .unwrap_or("panic tidak diketahui");
            log_error!("panic tertangkap di batas FFI wndproc (msg=0x{msg:04X}): {detail}");
            // SAFETY: fallback aman agar tidak membiarkan unwind melewati FFI.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
    }
}

pub fn run(paths: AppPaths, crypto: Option<CryptoSuite>) -> Result<(), String> {
    // SAFETY: GetModuleHandleW(None) mengembalikan HMODULE executable saat ini.
    let hinst = unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
    let class_name = w!("KeystrokeOverlayWindowClass");

    // SAFETY: mendaftarkan pesan broadcast "TaskbarCreated" untuk pemulihan tray icon.
    let tb_msg = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    TASKBAR_CREATED_MSG.set(tb_msg);

    // SAFETY: memuat kursor panah standar sistem.
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wndproc),
        hInstance: hinst.into(),
        hCursor: cursor,
        lpszClassName: class_name,
        ..Default::default()
    };
    // SAFETY: `wc` lengkap dengan cbSize valid dan class_name literal statis.
    let atom = unsafe { RegisterClassExW(&wc) };
    if atom == 0 {
        return Err("RegisterClassExW gagal".into());
    }

    // SAFETY: membuat jendela popup layered, click-through, topmost, toolwindow, no-activate.
    let hwnd = unsafe {
        CreateWindowExW(
            normal_ex_style(),
            class_name,
            w!("Keystroke Overlay"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            hinst,
            None,
        )
    }
    .map_err(|e| format!("CreateWindowExW: {e}"))?;

    MAIN_HWND.set(hwnd.0 as isize);

    let state = match AppState::new(hwnd, paths, crypto) {
        Ok(s) => s,
        Err(e) => {
            // SAFETY: bersihkan jendela yang baru dibuat jika inisialisasi gagal.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            return Err(e);
        }
    };
    let has_notices = !state.startup_notices.is_empty();
    APP.with(|cell| {
        *cell.borrow_mut() = Some(state);
    });

    if has_notices {
        // SAFETY: tampilkan notifikasi startup lewat message loop.
        unsafe {
            let _ = PostMessageW(hwnd, WM_APP_STARTUP_NOTICE, WPARAM(0), LPARAM(0));
        }
    }

    log_info!("Keystroke Overlay berjalan");

    let mut msg = MSG::default();
    loop {
        // SAFETY: GetMessageW memblokir (tidur di kernel, ~0% CPU saat idle) hingga ada pesan.
        let status = unsafe { GetMessageW(&mut msg, None, 0, 0) }.0;
        if status <= 0 {
            if status < 0 {
                log_error!("GetMessageW mengembalikan error");
            }
            break;
        }
        // SAFETY: siklus pesan standar Win32.
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    APP.with(|cell| {
        if let Ok(mut b) = cell.try_borrow_mut() {
            *b = None;
        }
    });
    log_info!("Keystroke Overlay berhenti");
    Ok(())
}
