//! Identitas tombol berdasarkan scan code fisik + prefix E0/E1 (bukan karakter),
//! serta kode khusus 0xF0xx untuk tombol mouse (LMB/RMB/MMB/MB4/MB5).
//!
//! Format `KeyId(u16)`:
//!   0x00SS  : scan code biasa (mis. W = 0x0011)
//!   0xE0SS  : scan code dengan prefix E0 (mis. Ctrl kanan = 0xE01D)
//!   0xE1SS  : scan code dengan prefix E1 (Pause = 0xE11D)
//!   0xF001..=0xF005 : tombol mouse (LMB, RMB, MMB, MB4, MB5)

use serde::{Deserialize, Serialize};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyNameTextW, MapVirtualKeyW, MAPVK_VSC_TO_VK_EX,
};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct KeyId(pub u16);

impl KeyId {
    pub const ESC: KeyId = KeyId(0x01);
    pub const W: KeyId = KeyId(0x11);
    pub const A: KeyId = KeyId(0x1E);
    pub const S: KeyId = KeyId(0x1F);
    pub const D: KeyId = KeyId(0x20);
    pub const RBRACKET: KeyId = KeyId(0x1B);
    pub const BACKSLASH: KeyId = KeyId(0x2B);
    pub const LSHIFT: KeyId = KeyId(0x2A);
    pub const RSHIFT: KeyId = KeyId(0x36);
    #[cfg(test)]
    pub const LCTRL: KeyId = KeyId(0x1D);
    #[cfg(test)]
    pub const RCTRL: KeyId = KeyId(0xE01D);
    #[cfg(test)]
    pub const LALT: KeyId = KeyId(0x38);
    #[cfg(test)]
    pub const RALT: KeyId = KeyId(0xE038);
    #[cfg(test)]
    pub const LWIN: KeyId = KeyId(0xE05B);
    #[cfg(test)]
    pub const RWIN: KeyId = KeyId(0xE05C);
    #[cfg(test)]
    pub const SPACE: KeyId = KeyId(0x39);
    pub const NUMLOCK: KeyId = KeyId(0x45);
    pub const PAUSE: KeyId = KeyId(0xE11D);

    // Tombol mouse (namespace 0xF0xx tidak bertabrakan dengan scan code keyboard).
    pub const MOUSE_LEFT: KeyId = KeyId(0xF001);
    pub const MOUSE_RIGHT: KeyId = KeyId(0xF002);
    pub const MOUSE_MIDDLE: KeyId = KeyId(0xF003);
    pub const MOUSE_X1: KeyId = KeyId(0xF004);
    pub const MOUSE_X2: KeyId = KeyId(0xF005);

    pub fn scan(self) -> u8 {
        (self.0 & 0xFF) as u8
    }
    pub fn is_e0(self) -> bool {
        self.0 & 0xFF00 == 0xE000
    }
    pub fn is_mouse(self) -> bool {
        matches!(
            self,
            KeyId::MOUSE_LEFT
                | KeyId::MOUSE_RIGHT
                | KeyId::MOUSE_MIDDLE
                | KeyId::MOUSE_X1
                | KeyId::MOUSE_X2
        )
    }
    pub fn is_valid(self) -> bool {
        if self.is_mouse() {
            return true;
        }
        let hi = self.0 & 0xFF00;
        let lo = self.0 & 0x00FF;
        lo != 0 && lo != 0xFF && (hi == 0 || hi == 0xE000 || hi == 0xE100)
    }
    pub fn is_wasd(self) -> bool {
        matches!(self, KeyId::W | KeyId::A | KeyId::S | KeyId::D)
    }
    pub fn is_shift(self) -> bool {
        matches!(self, KeyId::LSHIFT | KeyId::RSHIFT)
    }
    #[cfg(test)]
    pub fn is_modifier(self) -> bool {
        matches!(
            self,
            KeyId::LSHIFT
                | KeyId::RSHIFT
                | KeyId::LCTRL
                | KeyId::RCTRL
                | KeyId::LALT
                | KeyId::RALT
                | KeyId::LWIN
                | KeyId::RWIN
        )
    }
}

// Flag RAWKEYBOARD.Flags (winuser.h)
pub const RI_KEY_BREAK: u16 = 0x01;
pub const RI_KEY_E0: u16 = 0x02;
pub const RI_KEY_E1: u16 = 0x04;

const VK_LBUTTON: u16 = 0x01;
const VK_RBUTTON: u16 = 0x02;
const VK_MBUTTON: u16 = 0x04;
const VK_XBUTTON1: u16 = 0x05;
const VK_XBUTTON2: u16 = 0x06;
const VK_SHIFT: u16 = 0x10;
const VK_CONTROL: u16 = 0x11;
const VK_MENU: u16 = 0x12;
const VK_PAUSE: u16 = 0x13;
const VK_NUMLOCK: u16 = 0x90;
const VK_LSHIFT: u16 = 0xA0;
const VK_RSHIFT: u16 = 0xA1;
const VK_LCONTROL: u16 = 0xA2;
const VK_RCONTROL: u16 = 0xA3;
const VK_LMENU: u16 = 0xA4;
const VK_RMENU: u16 = 0xA5;
/// VKey 0xFF = bagian "palsu" dari urutan escape (mis. potongan kedua Pause).
const VK_FAKE: u16 = 0xFF;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawKeyEvent {
    pub key: KeyId,
    pub down: bool,
    pub vkey: u16,
}

/// Mengubah data RAWKEYBOARD menjadi event tombol yang dinormalisasi.
/// Mengembalikan `None` untuk event palsu yang harus diabaikan.
pub fn normalize(make_code: u16, flags: u16, vkey: u16) -> Option<RawKeyEvent> {
    let down = flags & RI_KEY_BREAK == 0;
    if vkey == VK_FAKE {
        return None;
    }
    let key = if vkey == VK_PAUSE {
        KeyId::PAUSE
    } else if vkey == VK_NUMLOCK {
        KeyId::NUMLOCK
    } else {
        let scan = make_code & 0xFF;
        if scan == 0 || scan == 0xFF {
            return None;
        }
        if flags & RI_KEY_E1 != 0 {
            KeyId(0xE100 | scan)
        } else if flags & RI_KEY_E0 != 0 {
            if scan == 0x2A || scan == 0x36 {
                return None;
            }
            KeyId(0xE000 | scan)
        } else {
            KeyId(scan)
        }
    };
    Some(RawKeyEvent { key, down, vkey })
}

/// Raw input melaporkan VK_SHIFT/VK_CONTROL/VK_MENU generik; ubah menjadi versi kiri/kanan
/// agar GetAsyncKeyState bisa membedakan sisi.
pub fn refine_vk(key: KeyId, vk: u16) -> u16 {
    match key {
        KeyId::MOUSE_LEFT => return VK_LBUTTON,
        KeyId::MOUSE_RIGHT => return VK_RBUTTON,
        KeyId::MOUSE_MIDDLE => return VK_MBUTTON,
        KeyId::MOUSE_X1 => return VK_XBUTTON1,
        KeyId::MOUSE_X2 => return VK_XBUTTON2,
        _ => {}
    }
    match vk {
        VK_SHIFT => {
            if key == KeyId::RSHIFT {
                VK_RSHIFT
            } else {
                VK_LSHIFT
            }
        }
        VK_CONTROL => {
            if key.is_e0() {
                VK_RCONTROL
            } else {
                VK_LCONTROL
            }
        }
        VK_MENU => {
            if key.is_e0() {
                VK_RMENU
            } else {
                VK_LMENU
            }
        }
        VK_FAKE => 0,
        other => other,
    }
}

/// Dua kandidat virtual-key untuk verifikasi dengan GetAsyncKeyState.
pub fn poll_vks(key: KeyId, reported_vk: u16) -> [u16; 2] {
    if key.is_mouse() {
        return [refine_vk(key, reported_vk), 0];
    }
    let a = refine_vk(key, reported_vk);
    // SAFETY: MapVirtualKeyW hanya membaca tabel layout keyboard; tanpa pointer.
    let mapped = unsafe { MapVirtualKeyW(u32::from(key.0), MAPVK_VSC_TO_VK_EX) };
    let b = refine_vk(key, (mapped & 0xFFFF) as u16);
    [a, if b == a { 0 } else { b }]
}

/// Label pendek bawaan untuk tombol yang namanya tidak bergantung layout.
pub fn builtin_label(key: KeyId) -> Option<&'static str> {
    let s = match key.0 {
        0x01 => "Esc",
        0x02 => "1",
        0x03 => "2",
        0x04 => "3",
        0x05 => "4",
        0x06 => "5",
        0x07 => "6",
        0x08 => "7",
        0x09 => "8",
        0x0A => "9",
        0x0B => "0",
        0x0E => "Bksp",
        0x0F => "Tab",
        0x1C => "Enter",
        0x1D => "LCtrl",
        0x2A => "LShift",
        0x36 => "RShift",
        0x37 => "Num*",
        0x38 => "LAlt",
        0x39 => "Space",
        0x3A => "Caps",
        0x3B => "F1",
        0x3C => "F2",
        0x3D => "F3",
        0x3E => "F4",
        0x3F => "F5",
        0x40 => "F6",
        0x41 => "F7",
        0x42 => "F8",
        0x43 => "F9",
        0x44 => "F10",
        0x45 => "NumLk",
        0x46 => "ScrLk",
        0x47 => "Num7",
        0x48 => "Num8",
        0x49 => "Num9",
        0x4A => "Num-",
        0x4B => "Num4",
        0x4C => "Num5",
        0x4D => "Num6",
        0x4E => "Num+",
        0x4F => "Num1",
        0x50 => "Num2",
        0x51 => "Num3",
        0x52 => "Num0",
        0x53 => "Num.",
        0x57 => "F11",
        0x58 => "F12",
        0xE01C => "NumEnt",
        0xE01D => "RCtrl",
        0xE035 => "Num/",
        0xE037 => "PrtSc",
        0xE038 => "RAlt",
        0xE047 => "Home",
        0xE048 => "\u{2191}",
        0xE049 => "PgUp",
        0xE04B => "\u{2190}",
        0xE04D => "\u{2192}",
        0xE04F => "End",
        0xE050 => "\u{2193}",
        0xE051 => "PgDn",
        0xE052 => "Ins",
        0xE053 => "Del",
        0xE05B => "LWin",
        0xE05C => "RWin",
        0xE05D => "Menu",
        0xE11D => "Pause",
        0xF001 => "LMB",
        0xF002 => "RMB",
        0xF003 => "MMB",
        0xF004 => "MB4",
        0xF005 => "MB5",
        _ => return None,
    };
    Some(s)
}

/// Label tampilan: tabel bawaan, lalu nama dari layout aktif (GetKeyNameTextW), lalu hex.
pub fn key_label(key: KeyId) -> String {
    if let Some(s) = builtin_label(key) {
        return s.to_string();
    }
    let lparam = (i32::from(key.scan()) << 16) | if key.is_e0() { 1 << 24 } else { 0 };
    let mut buf = [0u16; 64];
    // SAFETY: buffer lokal dengan panjang yang diketahui; Windows menulis maksimal buf.len().
    let n = unsafe { GetKeyNameTextW(lparam, &mut buf) };
    if n > 0 {
        let len = (n as usize).min(buf.len());
        let name = String::from_utf16_lossy(&buf[..len]);
        let name = name.trim();
        if !name.is_empty() {
            return name.to_uppercase().chars().take(12).collect();
        }
    }
    format!("SC{:04X}", key.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wasd_by_scan_code_ignores_layout_and_shift() {
        let ev = normalize(0x11, 0, 0x5A).unwrap();
        assert_eq!(ev.key, KeyId::W);
        assert!(ev.down);
        let up = normalize(0x11, RI_KEY_BREAK, 0x57).unwrap();
        assert_eq!(up.key, KeyId::W);
        assert!(!up.down);
    }

    #[test]
    fn left_and_right_modifiers_are_distinct() {
        assert_eq!(normalize(0x2A, 0, VK_SHIFT).unwrap().key, KeyId::LSHIFT);
        assert_eq!(normalize(0x36, 0, VK_SHIFT).unwrap().key, KeyId::RSHIFT);
        assert_eq!(normalize(0x1D, 0, VK_CONTROL).unwrap().key, KeyId::LCTRL);
        assert_eq!(normalize(0x1D, RI_KEY_E0, VK_CONTROL).unwrap().key, KeyId::RCTRL);
        assert_eq!(normalize(0x38, 0, VK_MENU).unwrap().key, KeyId::LALT);
        assert_eq!(normalize(0x38, RI_KEY_E0, VK_MENU).unwrap().key, KeyId::RALT);
    }

    #[test]
    fn top_row_digits_differ_from_numpad() {
        let top1 = normalize(0x02, 0, 0x31).unwrap().key;
        let num1 = normalize(0x4F, 0, 0x61).unwrap().key;
        assert_ne!(top1, num1);
        let enter = normalize(0x1C, 0, 0x0D).unwrap().key;
        let num_enter = normalize(0x1C, RI_KEY_E0, 0x0D).unwrap().key;
        assert_ne!(enter, num_enter);
        assert_eq!(builtin_label(num1), Some("Num1"));
        assert_eq!(builtin_label(top1), Some("1"));
    }

    #[test]
    fn fake_shift_and_escape_sequences_are_ignored() {
        assert!(normalize(0x2A, RI_KEY_E0, VK_SHIFT).is_none());
        assert!(normalize(0x36, RI_KEY_E0 | RI_KEY_BREAK, VK_SHIFT).is_none());
        assert!(normalize(0x45, 0, VK_FAKE).is_none());
        assert!(normalize(0, 0, 0x41).is_none());
        assert!(normalize(0xFF, 0, 0x41).is_none());
    }

    #[test]
    fn pause_and_numlock_are_normalized() {
        assert_eq!(normalize(0x1D, RI_KEY_E1, VK_PAUSE).unwrap().key, KeyId::PAUSE);
        assert_eq!(normalize(0x45, RI_KEY_E0, VK_NUMLOCK).unwrap().key, KeyId::NUMLOCK);
        assert_eq!(normalize(0x45, 0, VK_NUMLOCK).unwrap().key, KeyId::NUMLOCK);
    }

    #[test]
    fn refine_vk_splits_sides_and_maps_mouse() {
        assert_eq!(refine_vk(KeyId::LSHIFT, VK_SHIFT), VK_LSHIFT);
        assert_eq!(refine_vk(KeyId::RSHIFT, VK_SHIFT), VK_RSHIFT);
        assert_eq!(refine_vk(KeyId::RCTRL, VK_CONTROL), VK_RCONTROL);
        assert_eq!(refine_vk(KeyId::LALT, VK_MENU), VK_LMENU);
        assert_eq!(refine_vk(KeyId::W, 0x57), 0x57);
        assert_eq!(refine_vk(KeyId::W, VK_FAKE), 0);
        assert_eq!(poll_vks(KeyId::MOUSE_LEFT, 0), [VK_LBUTTON, 0]);
        assert_eq!(poll_vks(KeyId::MOUSE_RIGHT, 0), [VK_RBUTTON, 0]);
    }

    #[test]
    fn key_classification_and_mouse_keys() {
        assert!(KeyId::W.is_wasd() && KeyId::D.is_wasd());
        assert!(!KeyId::SPACE.is_wasd());
        assert!(KeyId::RSHIFT.is_shift() && KeyId::RSHIFT.is_modifier());
        assert!(!KeyId::BACKSLASH.is_modifier());
        assert!(KeyId(0xE048).is_valid());
        assert!(KeyId::MOUSE_LEFT.is_valid() && KeyId::MOUSE_LEFT.is_mouse());
        assert!(KeyId::MOUSE_RIGHT.is_valid() && KeyId::MOUSE_RIGHT.is_mouse());
        assert!(!KeyId(0xF009).is_valid());
        assert!(!KeyId(0).is_valid());
        assert!(!KeyId(0x1234).is_valid());
        assert_eq!(builtin_label(KeyId::MOUSE_LEFT), Some("LMB"));
        assert_eq!(builtin_label(KeyId::MOUSE_RIGHT), Some("RMB"));
    }
}
