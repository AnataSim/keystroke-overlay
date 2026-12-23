//! Menu popup. Menu dibangun dari model data, ditampilkan dengan TrackPopupMenu
//! (TPM_RETURNCMD), lalu dihancurkan otomatis lewat Drop.
//!
//! PENTING: `track` menjalankan modal loop yang bisa memanggil ulang wndproc.
//! Pemanggil WAJIB tidak sedang memegang borrow RefCell state aplikasi.

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, PostMessageW, SetForegroundWindow, TrackPopupMenu,
    HMENU, MENU_ITEM_FLAGS, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING,
    TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_NULL,
};

#[derive(Debug, Clone, PartialEq)]
pub enum MenuEntry {
    Item {
        id: u32,
        text: String,
        enabled: bool,
        checked: bool,
    },
    Separator,
    Submenu {
        text: String,
        enabled: bool,
        items: Vec<MenuEntry>,
    },
}

impl MenuEntry {
    pub fn item(id: u32, text: &str) -> Self {
        MenuEntry::Item {
            id,
            text: text.to_string(),
            enabled: true,
            checked: false,
        }
    }
    pub fn item_ex(id: u32, text: &str, enabled: bool, checked: bool) -> Self {
        MenuEntry::Item {
            id,
            text: text.to_string(),
            enabled,
            checked,
        }
    }
}

struct OwnedMenu(HMENU);

impl Drop for OwnedMenu {
    fn drop(&mut self) {
        // SAFETY: menu milik wrapper; DestroyMenu juga menghancurkan submenu yang sudah
        // diserahkan kepemilikannya ke menu ini.
        unsafe {
            let _ = DestroyMenu(self.0);
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn build(entries: &[MenuEntry]) -> Option<OwnedMenu> {
    // SAFETY: tanpa argumen; handle langsung dibungkus wrapper.
    let menu = OwnedMenu(unsafe { CreatePopupMenu() }.ok()?);
    for e in entries {
        match e {
            MenuEntry::Item {
                id,
                text,
                enabled,
                checked,
            } => {
                let mut flags: MENU_ITEM_FLAGS = MF_STRING;
                if !enabled {
                    flags |= MF_GRAYED;
                }
                if *checked {
                    flags |= MF_CHECKED;
                }
                let t = wide(text);
                // SAFETY: `t` hidup sampai panggilan selesai; Windows menyalin string.
                let _ = unsafe { AppendMenuW(menu.0, flags, *id as usize, PCWSTR(t.as_ptr())) };
            }
            MenuEntry::Separator => {
                // SAFETY: separator tanpa string.
                let _ = unsafe { AppendMenuW(menu.0, MF_SEPARATOR, 0, PCWSTR::null()) };
            }
            MenuEntry::Submenu {
                text,
                enabled,
                items,
            } => {
                let Some(sub) = build(items) else {
                    continue;
                };
                let mut flags = MF_POPUP | MF_STRING;
                if !enabled {
                    flags |= MF_GRAYED;
                }
                let t = wide(text);
                // SAFETY: lihat di atas; handle submenu dikirim sebagai uIDNewItem (MF_POPUP).
                let ok = unsafe {
                    AppendMenuW(menu.0, flags, sub.0 .0 as usize, PCWSTR(t.as_ptr()))
                }
                .is_ok();
                if ok {
                    // Kepemilikan pindah ke menu induk; jangan DestroyMenu dua kali.
                    std::mem::forget(sub);
                }
            }
        }
    }
    Some(menu)
}

/// Menampilkan menu di (x, y) layar dan mengembalikan id perintah (0 = batal).
pub fn track(hwnd: HWND, entries: &[MenuEntry], x: i32, y: i32) -> u32 {
    let Some(menu) = build(entries) else {
        return 0;
    };
    // SAFETY: syarat dokumentasi TrackPopupMenu: jendela pemilik harus foreground agar
    // menu tertutup saat klik di luar; WM_NULL setelahnya mengakhiri modal loop dengan benar.
    let cmd = unsafe {
        let _ = SetForegroundWindow(hwnd);
        let r = TrackPopupMenu(
            menu.0,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
            x,
            y,
            0,
            hwnd,
            None,
        );
        let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        r
    };
    u32::try_from(cmd.0).unwrap_or(0)
}
