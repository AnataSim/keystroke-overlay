#![windows_subsystem = "windows"]

#[macro_use]
mod log;
mod app;
mod config;
mod dialogs;
mod elevation;
mod gdi;
mod hotkey;
mod images;
mod instance;
mod keys;
mod keystate;
mod layout;
mod menu;
mod monitor;
mod mousepad;
mod paths;
mod rawinput;
mod render;
mod security;
mod text;
mod tray;
mod wheel;

#[cfg(test)]
mod security_sim;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};

use crate::dialogs::MsgKind;
use crate::instance::Acquire;
use crate::paths::AppPaths;
use crate::security::{CryptoSuite, ReplayGuard};

struct ComGuard(bool);

impl ComGuard {
    fn init() -> Self {
        // SAFETY: initialize COM STA for Explorer file picker (GetOpenFileNameW).
        let ok = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        Self(ok)
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: paired with successful CoInitializeEx on the same thread.
            unsafe {
                CoUninitialize();
            }
        }
    }
}

fn main() {
    // 1. Harden DLL search path immediately to prevent DLL hijacking/sideloading.
    security::harden_process();

    // 2. Manifest already sets PerMonitorV2; fallback call for extra safety.
    // SAFETY: value argument only; harmless error if already set by manifest.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let paths = AppPaths::resolve();
    let _ = paths.ensure();
    log::init(paths.log.clone());

    // 3. Load/create DPAPI-sealed 256-bit master key for AES-256-GCM + HMAC-SHA256.
    let crypto = match CryptoSuite::load_or_create(&paths.key) {
        Ok(c) => Some(c),
        Err(e) => {
            log_warn!("DPAPI crypto suite unavailable: {e}");
            None
        }
    };

    // 4. Verify HMAC-SHA256 authenticated restart request token (rejects spoofed CLI args).
    let mut replay_guard = ReplayGuard::new();
    let authenticated_restart = std::env::args()
        .find_map(|a| a.strip_prefix(elevation::RESTART_ARG_PREFIX).map(str::to_string))
        .is_some_and(|tok| match crypto.as_ref() {
            Some(suite) => match suite.verify_request(
                &tok,
                elevation::RESTART_ACTION,
                security::unix_timestamp(),
                &mut replay_guard,
            ) {
                Ok(()) => true,
                Err(e) => {
                    log_warn!("rejected invalid restart auth token: {e}");
                    false
                }
            },
            None => false,
        });

    let wait_ms = if authenticated_restart { 5000 } else { 0 };

    let _single = match instance::acquire(wait_ms) {
        Acquire::Acquired(guard) => guard,
        Acquire::AlreadyRunning => {
            dialogs::message_box(
                HWND::default(),
                "Keystroke Overlay sudah berjalan.\nGunakan Shift + \\ (edit) atau Shift + ] (aktif/nonaktif), atau ikon system tray.",
                MsgKind::Info,
            );
            return;
        }
        Acquire::Failed(e) => {
            log_error!("failed to acquire single-instance mutex: {e}");
            dialogs::message_box(
                HWND::default(),
                &format!("Gagal memeriksa instance aplikasi:\n{e}"),
                MsgKind::Error,
            );
            return;
        }
    };

    let _com = ComGuard::init();

    if let Err(e) = app::run(paths, crypto) {
        log_error!("fatal error: {e}");
        dialogs::message_box(
            HWND::default(),
            &format!("Keystroke Overlay gagal dijalankan:\n{e}"),
            MsgKind::Error,
        );
    }
}
