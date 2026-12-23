//! MessageBox dan dialog buka file. Keduanya menjalankan modal loop:
//! JANGAN dipanggil saat borrow RefCell state aplikasi sedang dipegang.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use windows::core::{w, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_DONTADDTORECENT, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY,
    OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND,
    MB_TOPMOST, MESSAGEBOX_STYLE,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MsgKind {
    Info,
    Warning,
    Error,
}

pub fn message_box(owner: HWND, text: &str, kind: MsgKind) {
    let icon: MESSAGEBOX_STYLE = match kind {
        MsgKind::Info => MB_ICONINFORMATION,
        MsgKind::Warning => MB_ICONWARNING,
        MsgKind::Error => MB_ICONERROR,
    };
    let text = HSTRING::from(text);
    // SAFETY: string HSTRING hidup selama panggilan; owner boleh null.
    unsafe {
        MessageBoxW(
            owner,
            &text,
            w!("Keystroke Overlay"),
            MB_OK | icon | MB_TOPMOST | MB_SETFOREGROUND,
        );
    }
}

/// Dialog pilih file PNG. `None` bila dibatalkan.
pub fn open_png(owner: HWND, title: &str) -> Option<PathBuf> {
    let mut file_buf = vec![0u16; 1024];
    let filter: Vec<u16> = "Gambar PNG (*.png)\0*.png\0\0".encode_utf16().collect();
    let title: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        nFilterIndex: 1,
        lpstrFile: PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        lpstrTitle: PCWSTR(title.as_ptr()),
        Flags: OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_NOCHANGEDIR
            | OFN_HIDEREADONLY
            | OFN_EXPLORER
            | OFN_DONTADDTORECENT,
        ..Default::default()
    };
    // SAFETY: semua buffer (filter, title, file_buf) hidup sampai panggilan selesai,
    // dan nMaxFile sesuai panjang file_buf.
    let ok = unsafe { GetOpenFileNameW(&mut ofn) }.as_bool();
    if !ok {
        return None;
    }
    let len = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
    if len == 0 {
        return None;
    }
    Some(PathBuf::from(OsString::from_wide(&file_buf[..len])))
}
