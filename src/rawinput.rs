//! Pembacaan input keyboard dan mouse lewat Windows Raw Input (RIDEV_INPUTSINK).
//!
//! Hanya membaca untuk visualisasi: tidak mengubah, memblokir, atau mengirim input,
//! tidak menyuntikkan DLL, dan tidak membaca memori proses lain.

use std::ffi::c_void;
use std::mem::{size_of, MaybeUninit};

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE,
    RAWINPUTHEADER, RIDEV_INPUTSINK, RIDEV_REMOVE, RID_INPUT, RIM_TYPEKEYBOARD, RIM_TYPEMOUSE,
};

use crate::keys::{self, KeyId, RawKeyEvent};

const HID_USAGE_PAGE_GENERIC: u16 = 0x01;
const HID_USAGE_GENERIC_MOUSE: u16 = 0x02;
const HID_USAGE_GENERIC_KEYBOARD: u16 = 0x06;

// Flag tombol mouse RAWMOUSE.usButtonFlags (winuser.h).
const RI_MOUSE_LEFT_BUTTON_DOWN: u16 = 0x0001;
const RI_MOUSE_LEFT_BUTTON_UP: u16 = 0x0002;
const RI_MOUSE_RIGHT_BUTTON_DOWN: u16 = 0x0004;
const RI_MOUSE_RIGHT_BUTTON_UP: u16 = 0x0008;
const RI_MOUSE_MIDDLE_BUTTON_DOWN: u16 = 0x0010;
const RI_MOUSE_MIDDLE_BUTTON_UP: u16 = 0x0020;
const RI_MOUSE_BUTTON_4_DOWN: u16 = 0x0040;
const RI_MOUSE_BUTTON_4_UP: u16 = 0x0080;
const RI_MOUSE_BUTTON_5_DOWN: u16 = 0x0100;
const RI_MOUSE_BUTTON_5_UP: u16 = 0x0200;
const RI_MOUSE_WHEEL: u16 = 0x0400;
const MOUSE_MOVE_ABSOLUTE: u16 = 0x0001;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseButtonsBatch {
    pub items: [Option<RawKeyEvent>; 5],
    pub len: usize,
}

impl MouseButtonsBatch {
    pub fn as_slice(&self) -> &[Option<RawKeyEvent>] {
        &self.items[..self.len]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RawEvent {
    Keyboard(RawKeyEvent),
    Mouse {
        buttons: MouseButtonsBatch,
        dx: i32,
        dy: i32,
        /// Signed vertical scroll wheel delta (+120 = 1 notch up, -120 = 1 notch down).
        wheel: i16,
        absolute: bool,
    },
}

/// Mendaftarkan jendela untuk menerima event keyboard global meski tidak fokus.
pub fn register_keyboard(hwnd: HWND) -> Result<(), String> {
    let rid = RAWINPUTDEVICE {
        usUsagePage: HID_USAGE_PAGE_GENERIC,
        usUsage: HID_USAGE_GENERIC_KEYBOARD,
        dwFlags: RIDEV_INPUTSINK,
        hwndTarget: hwnd,
    };
    // SAFETY: slice menunjuk ke struct lokal yang valid; ukuran sesuai RAWINPUTDEVICE.
    unsafe { RegisterRawInputDevices(&[rid], size_of::<RAWINPUTDEVICE>() as u32) }
        .map_err(|e| format!("RegisterRawInputDevices(keyboard): {e}"))
}

/// Mengaktifkan atau menonaktifkan Raw Input mouse secara dinamis.
/// Saat tidak ada tombol mouse dan Mouse Sensor nonaktif, mouse tidak didaftarkan
/// agar mouse 1000–8000 Hz tidak membangunkan message loop tanpa perlu.
pub fn set_mouse_registered(hwnd: HWND, enable: bool) -> Result<(), String> {
    let rid = RAWINPUTDEVICE {
        usUsagePage: HID_USAGE_PAGE_GENERIC,
        usUsage: HID_USAGE_GENERIC_MOUSE,
        dwFlags: if enable { RIDEV_INPUTSINK } else { RIDEV_REMOVE },
        hwndTarget: if enable { hwnd } else { HWND::default() },
    };
    // SAFETY: struct lokal valid; untuk RIDEV_REMOVE, hwndTarget == NULL sesuai dokumentasi.
    unsafe { RegisterRawInputDevices(&[rid], size_of::<RAWINPUTDEVICE>() as u32) }
        .map_err(|e| format!("RegisterRawInputDevices(mouse={enable}): {e}"))
}

/// Melepas pendaftaran Raw Input keyboard dan mouse sebelum jendela dihancurkan.
pub fn unregister() {
    let devices = [
        RAWINPUTDEVICE {
            usUsagePage: HID_USAGE_PAGE_GENERIC,
            usUsage: HID_USAGE_GENERIC_KEYBOARD,
            dwFlags: RIDEV_REMOVE,
            hwndTarget: HWND::default(),
        },
        RAWINPUTDEVICE {
            usUsagePage: HID_USAGE_PAGE_GENERIC,
            usUsage: HID_USAGE_GENERIC_MOUSE,
            dwFlags: RIDEV_REMOVE,
            hwndTarget: HWND::default(),
        },
    ];
    // SAFETY: RIDEV_REMOVE mengharuskan hwndTarget == NULL; array struct lokal valid.
    unsafe {
        let _ = RegisterRawInputDevices(&devices, size_of::<RAWINPUTDEVICE>() as u32);
    }
}

/// Membaca RAWKEYBOARD / RAWMOUSE dari LPARAM pesan WM_INPUT tanpa alokasi heap untuk kasus normal.
pub fn read_event(lparam: LPARAM) -> Option<RawEvent> {
    let handle = HRAWINPUT(lparam.0 as *mut c_void);
    let header_size = size_of::<RAWINPUTHEADER>() as u32;
    let mut size = 0u32;

    // SAFETY: panggilan pertama dengan pData = None hanya mengambil ukuran buffer.
    let rc = unsafe { GetRawInputData(handle, RID_INPUT, None, &mut size, header_size) };
    if rc == u32::MAX || size == 0 {
        return None;
    }

    if (size as usize) <= size_of::<RAWINPUT>() {
        let mut buf = MaybeUninit::<RAWINPUT>::zeroed();
        let mut out_size = size_of::<RAWINPUT>() as u32;
        // SAFETY: `buf` memiliki alignment dan ukuran >= `size` untuk RAWINPUT.
        let written = unsafe {
            GetRawInputData(
                handle,
                RID_INPUT,
                Some(buf.as_mut_ptr().cast::<c_void>()),
                &mut out_size,
                header_size,
            )
        };
        if written == u32::MAX || (written as usize) < size_of::<RAWINPUTHEADER>() {
            return None;
        }
        // SAFETY: header dan payload telah diisi oleh Windows (dan sisanya nol).
        let raw = unsafe { buf.assume_init() };
        extract_event(&raw)
    } else {
        let count = (size as usize).div_ceil(size_of::<u64>());
        let mut aligned = vec![0u64; count];
        let mut out_size = (count * size_of::<u64>()) as u32;
        // SAFETY: buffer heap ter-align 8 byte dengan kapasitas >= `size`.
        let written = unsafe {
            GetRawInputData(
                handle,
                RID_INPUT,
                Some(aligned.as_mut_ptr().cast::<c_void>()),
                &mut out_size,
                header_size,
            )
        };
        if written == u32::MAX || (written as usize) < size_of::<RAWINPUT>() {
            return None;
        }
        // SAFETY: buffer telah diisi Windows dan ukuran >= RAWINPUT.
        let raw = unsafe { std::ptr::read_unaligned(aligned.as_ptr().cast::<RAWINPUT>()) };
        extract_event(&raw)
    }
}

fn extract_event(raw: &RAWINPUT) -> Option<RawEvent> {
    if raw.header.dwType == RIM_TYPEKEYBOARD.0 {
        // SAFETY: `dwType == RIM_TYPEKEYBOARD` menjamin union `data.keyboard` aktif.
        let kb = unsafe { raw.data.keyboard };
        return keys::normalize(kb.MakeCode, kb.Flags, kb.VKey).map(RawEvent::Keyboard);
    }
    if raw.header.dwType == RIM_TYPEMOUSE.0 {
        // SAFETY: `dwType == RIM_TYPEMOUSE` menjamin union `data.mouse` aktif.
        let m = unsafe { raw.data.mouse };
        // SAFETY: mengakses sub-struct Anonymous (usButtonFlags/usButtonData) yang selalu valid di RAWMOUSE.
        let (btn_flags, btn_data) = unsafe {
            (
                m.Anonymous.Anonymous.usButtonFlags,
                m.Anonymous.Anonymous.usButtonData,
            )
        };
        let buttons = decode_mouse_buttons(btn_flags);
        let wheel = decode_wheel_delta(btn_flags, btn_data);
        let absolute = (m.usFlags.0 & MOUSE_MOVE_ABSOLUTE) != 0;
        return Some(RawEvent::Mouse {
            buttons,
            dx: m.lLastX,
            dy: m.lLastY,
            wheel,
            absolute,
        });
    }
    None
}

pub fn decode_wheel_delta(flags: u16, button_data: u16) -> i16 {
    if flags & RI_MOUSE_WHEEL != 0 {
        button_data as i16
    } else {
        0
    }
}

pub fn decode_mouse_buttons(flags: u16) -> MouseButtonsBatch {
    const TABLE: [(u16, u16, KeyId, u16); 5] = [
        (RI_MOUSE_LEFT_BUTTON_DOWN, RI_MOUSE_LEFT_BUTTON_UP, KeyId::MOUSE_LEFT, 0x01),
        (RI_MOUSE_RIGHT_BUTTON_DOWN, RI_MOUSE_RIGHT_BUTTON_UP, KeyId::MOUSE_RIGHT, 0x02),
        (RI_MOUSE_MIDDLE_BUTTON_DOWN, RI_MOUSE_MIDDLE_BUTTON_UP, KeyId::MOUSE_MIDDLE, 0x04),
        (RI_MOUSE_BUTTON_4_DOWN, RI_MOUSE_BUTTON_4_UP, KeyId::MOUSE_X1, 0x05),
        (RI_MOUSE_BUTTON_5_DOWN, RI_MOUSE_BUTTON_5_UP, KeyId::MOUSE_X2, 0x06),
    ];
    let mut batch = MouseButtonsBatch {
        items: [None; 5],
        len: 0,
    };
    for &(down_flag, up_flag, key, vkey) in &TABLE {
        if flags & down_flag != 0 {
            batch.items[batch.len] = Some(RawKeyEvent { key, down: true, vkey });
            batch.len += 1;
        } else if flags & up_flag != 0 {
            batch.items[batch.len] = Some(RawKeyEvent { key, down: false, vkey });
            batch.len += 1;
        }
    }
    batch
}

/// Memeriksa apakah virtual-key sedang ditekan secara fisik saat ini.
pub fn is_vk_down(vk: u16) -> bool {
    if vk == 0 {
        return false;
    }
    // SAFETY: GetAsyncKeyState tidak memakai pointer.
    let state = unsafe { GetAsyncKeyState(i32::from(vk)) };
    state < 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_mouse_buttons_simultaneously() {
        let b = decode_mouse_buttons(RI_MOUSE_LEFT_BUTTON_DOWN | RI_MOUSE_RIGHT_BUTTON_UP);
        assert_eq!(b.len, 2);
        assert_eq!(
            b.items[0],
            Some(RawKeyEvent {
                key: KeyId::MOUSE_LEFT,
                down: true,
                vkey: 0x01
            })
        );
        assert_eq!(
            b.items[1],
            Some(RawKeyEvent {
                key: KeyId::MOUSE_RIGHT,
                down: false,
                vkey: 0x02
            })
        );
    }

    #[test]
    fn zero_flags_yields_empty_batch() {
        assert_eq!(decode_mouse_buttons(0).len, 0);
        assert_eq!(decode_wheel_delta(0, 120), 0);
        assert_eq!(decode_wheel_delta(RI_MOUSE_WHEEL, 120), 120);
        assert_eq!(decode_wheel_delta(RI_MOUSE_WHEEL, (-120i16) as u16), -120);
    }
}
