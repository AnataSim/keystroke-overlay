//! Elevation check & optional "Restart as administrator" with HMAC-SHA256 request auth
//! and executable path verification.

use std::ffi::c_void;

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::security::{self, CryptoSuite};

pub const RESTART_ARG_PREFIX: &str = "--after-restart=";
pub const RESTART_ACTION: &str = "restart-elevated";

struct TokenHandle(HANDLE);

impl Drop for TokenHandle {
    fn drop(&mut self) {
        // SAFETY: handle token dari OpenProcessToken, ditutup sekali.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

pub fn is_elevated() -> bool {
    let mut raw = HANDLE::default();
    // SAFETY: GetCurrentProcess mengembalikan pseudo-handle; `raw` adalah out-param lokal.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) }.is_err() {
        return false;
    }
    let token = TokenHandle(raw);
    let mut elevation = TOKEN_ELEVATION::default();
    let mut ret_len = 0u32;
    // SAFETY: buffer adalah struct TOKEN_ELEVATION lokal dengan ukuran yang diberikan.
    let ok = unsafe {
        GetTokenInformation(
            token.0,
            TokenElevation,
            Some((&mut elevation as *mut TOKEN_ELEVATION).cast::<c_void>()),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
    }
    .is_ok();
    ok && elevation.TokenIsElevated != 0
}

/// Relaunches this exact verified local executable with UAC ("runas") and an
/// HMAC-SHA256 authenticated one-time restart token.
pub fn restart_elevated(crypto: Option<&CryptoSuite>) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    security::verify_exe_safe_for_elevation(&exe)?;

    let arg_string = if let Some(suite) = crypto {
        let tok = suite.sign_request(RESTART_ACTION, security::unix_timestamp())?;
        format!("{RESTART_ARG_PREFIX}{tok}")
    } else {
        return Err("Cryptographic request authentication is unavailable".into());
    };

    let exe_w = HSTRING::from(exe.as_os_str());
    let args_w = HSTRING::from(arg_string);
    // SAFETY: semua string hidup selama panggilan.
    let r = unsafe {
        ShellExecuteW(None, w!("runas"), &exe_w, &args_w, PCWSTR::null(), SW_SHOWNORMAL)
    };
    let code = r.0 as isize;
    if code > 32 {
        Ok(())
    } else if code == 5 {
        Err("Access denied or UAC cancelled.".into())
    } else {
        Err(format!("ShellExecute failed (code {code})."))
    }
}
