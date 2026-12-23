//! Ikon system tray (cadangan bila hotkey gagal). Dipasang ulang saat Explorer restart
//! (pesan "TaskbarCreated").

use tiny_skia::Pixmap;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{LoadIconW, HICON, IDI_APPLICATION};

use crate::gdi::{icon_from_pixmap, OwnedIcon};
use crate::render::fill_rrect;

const TRAY_UID: u32 = 1;
const TIP: &str = "Keystroke Overlay \u{2014} Shift+\\ edit | Shift+] aktif/nonaktif";

enum TrayIcon {
    Owned(OwnedIcon),
    Shared(HICON),
    None,
}

pub struct Tray {
    hwnd: HWND,
    callback_msg: u32,
    icon: TrayIcon,
    added: bool,
}

fn draw_icon_pixmap(size: u32) -> Option<Pixmap> {
    let mut pm = Pixmap::new(size, size)?;
    let s = size as f32 / 32.0;
    fill_rrect(&mut pm, 0.0, 2.0 * s, 32.0 * s, 28.0 * s, 6.0 * s, [28, 32, 42, 255]);
    let k = 8.0 * s;
    let g = 2.0 * s;
    let x0 = (32.0 * s - (3.0 * k + 2.0 * g)) / 2.0;
    let y0 = 7.0 * s;
    // Pola WASD: W menyala.
    fill_rrect(&mut pm, x0 + k + g, y0, k, k, 2.0 * s, [90, 200, 255, 255]);
    for i in 0..3 {
        let x = x0 + i as f32 * (k + g);
        fill_rrect(&mut pm, x, y0 + k + g, k, k, 2.0 * s, [235, 238, 245, 255]);
    }
    Some(pm)
}

fn copy_tip(dst: &mut [u16], text: &str) {
    let max = dst.len().saturating_sub(1);
    let mut n = 0;
    for (d, c) in dst.iter_mut().zip(text.encode_utf16().take(max)) {
        *d = c;
        n += 1;
    }
    if let Some(z) = dst.get_mut(n) {
        *z = 0;
    }
}

impl Tray {
    pub fn new(hwnd: HWND, callback_msg: u32) -> Self {
        let icon = match draw_icon_pixmap(32).and_then(|p| icon_from_pixmap(&p)) {
            Some(i) => TrayIcon::Owned(i),
            None => {
                log_warn!("gagal membuat ikon tray kustom, memakai ikon standar");
                // SAFETY: ikon sistem bersama; tidak boleh (dan tidak akan) di-DestroyIcon.
                match unsafe { LoadIconW(None, IDI_APPLICATION) } {
                    Ok(h) => TrayIcon::Shared(h),
                    Err(_) => TrayIcon::None,
                }
            }
        };
        Self {
            hwnd,
            callback_msg,
            icon,
            added: false,
        }
    }

    fn hicon(&self) -> HICON {
        match &self.icon {
            TrayIcon::Owned(i) => i.handle(),
            TrayIcon::Shared(h) => *h,
            TrayIcon::None => HICON::default(),
        }
    }

    fn base_data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_UID,
            ..Default::default()
        }
    }

    pub fn add(&mut self) -> bool {
        let mut d = self.base_data();
        d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        d.uCallbackMessage = self.callback_msg;
        d.hIcon = self.hicon();
        copy_tip(&mut d.szTip, TIP);
        // SAFETY: `d` adalah struct lokal lengkap dengan cbSize yang benar.
        self.added = unsafe { Shell_NotifyIconW(NIM_ADD, &d) }.as_bool();
        self.added
    }

    /// Dipanggil saat menerima "TaskbarCreated" (Explorer restart).
    pub fn readd(&mut self) -> bool {
        self.remove();
        self.add()
    }

    pub fn remove(&mut self) {
        if self.added {
            let d = self.base_data();
            // SAFETY: lihat `add`.
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &d);
            }
            self.added = false;
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        // Hapus ikon dari tray sebelum HICON dihancurkan oleh field `icon`.
        self.remove();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tip_is_truncated_and_terminated() {
        let mut buf = [0xFFFFu16; 8];
        copy_tip(&mut buf, "abcdefghijk");
        assert_eq!(&buf[..7], "abcdefg".encode_utf16().collect::<Vec<_>>().as_slice());
        assert_eq!(buf[7], 0);
    }

    #[test]
    fn icon_pixmap_is_drawn() {
        let p = draw_icon_pixmap(32).unwrap();
        assert!(p.pixels().iter().any(|px| px.alpha() == 255));
    }
}
