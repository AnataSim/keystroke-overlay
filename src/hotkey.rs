//! Pendaftaran hotkey global:
//! - Shift + \ (scan code 0x2B): masuk/keluar mode edit
//! - Shift + ] (scan code 0x1B): aktifkan/nonaktifkan (tampil/sembunyi) overlay

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MapVirtualKeyW, RegisterHotKey, UnregisterHotKey, MAPVK_VSC_TO_VK_EX, MOD_NOREPEAT, MOD_SHIFT,
};

use crate::keys::KeyId;

pub const HOTKEY_EDIT_ID: i32 = 1;
pub const HOTKEY_TOGGLE_ID: i32 = 2;

const VK_OEM_5_FALLBACK: u32 = 0xDC; // '\'
const VK_OEM_6_FALLBACK: u32 = 0xDD; // ']'

fn resolve_vk(key: KeyId, fallback: u32) -> u32 {
    // SAFETY: MapVirtualKeyW membaca tabel layout aktif, tanpa pointer.
    let vk = unsafe { MapVirtualKeyW(u32::from(key.0), MAPVK_VSC_TO_VK_EX) };
    if vk != 0 {
        vk
    } else {
        fallback
    }
}

/// Kedua hotkey global dengan RAII unregister saat drop.
pub struct Hotkeys {
    hwnd: HWND,
    edit_registered: bool,
    toggle_registered: bool,
}

impl Hotkeys {
    /// Mendaftarkan `Shift + \` dan `Shift + ]`. Mengembalikan daftar pesan peringatan
    /// untuk hotkey yang gagal didaftarkan (mis. sudah dipakai aplikasi lain).
    pub fn register_all(hwnd: HWND) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();

        let vk_edit = resolve_vk(KeyId::BACKSLASH, VK_OEM_5_FALLBACK);
        // SAFETY: hwnd valid milik thread ini; ID unik dalam thread.
        let edit_ok = match unsafe {
            RegisterHotKey(hwnd, HOTKEY_EDIT_ID, MOD_SHIFT | MOD_NOREPEAT, vk_edit)
        } {
            Ok(()) => true,
            Err(e) => {
                warnings.push(format!(
                    "Gagal mendaftarkan hotkey Shift + \\ (VK 0x{vk_edit:02X}): {e}. \
                     Anda tetap bisa masuk mode edit lewat ikon system tray."
                ));
                false
            }
        };

        let vk_toggle = resolve_vk(KeyId::RBRACKET, VK_OEM_6_FALLBACK);
        // SAFETY: hwnd valid milik thread ini; ID unik dalam thread.
        let toggle_ok = match unsafe {
            RegisterHotKey(hwnd, HOTKEY_TOGGLE_ID, MOD_SHIFT | MOD_NOREPEAT, vk_toggle)
        } {
            Ok(()) => true,
            Err(e) => {
                warnings.push(format!(
                    "Gagal mendaftarkan hotkey Shift + ] (VK 0x{vk_toggle:02X}): {e}. \
                     Anda tetap bisa mengaktifkan/menonaktifkan overlay lewat ikon system tray."
                ));
                false
            }
        };

        (
            Self {
                hwnd,
                edit_registered: edit_ok,
                toggle_registered: toggle_ok,
            },
            warnings,
        )
    }

    pub fn edit_registered(&self) -> bool {
        self.edit_registered
    }
}

impl Drop for Hotkeys {
    fn drop(&mut self) {
        if self.edit_registered {
            // SAFETY: hotkey didaftarkan untuk hwnd ini di thread yang sama.
            unsafe {
                let _ = UnregisterHotKey(self.hwnd, HOTKEY_EDIT_ID);
            }
            self.edit_registered = false;
        }
        if self.toggle_registered {
            // SAFETY: hotkey didaftarkan untuk hwnd ini di thread yang sama.
            unsafe {
                let _ = UnregisterHotKey(self.hwnd, HOTKEY_TOGGLE_ID);
            }
            self.toggle_registered = false;
        }
    }
}
