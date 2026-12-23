//! Wrapper RAII untuk resource GDI. Setiap handle dilepas di `Drop`, sehingga jumlah
//! GDI object proses tetap stabil (cek kolom "GDI objects" di Task Manager).

use std::ffi::c_void;
use std::ptr::null_mut;

use tiny_skia::Pixmap;
use windows::Win32::Foundation::{BOOL, COLORREF, HWND, POINT, SIZE};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, GetDC,
    ReleaseDC, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, DestroyIcon, UpdateLayeredWindow, HICON, ICONINFO, ULW_ALPHA,
};

/// DC layar (GetDC(NULL)) – dilepas dengan ReleaseDC.
pub struct ScreenDc(HDC);

impl ScreenDc {
    pub fn get() -> Option<Self> {
        // SAFETY: GetDC(NULL) tanpa pointer; hasil divalidasi sebelum dipakai.
        let dc = unsafe { GetDC(None) };
        if dc.is_invalid() {
            None
        } else {
            Some(Self(dc))
        }
    }
    pub fn hdc(&self) -> HDC {
        self.0
    }
}

impl Drop for ScreenDc {
    fn drop(&mut self) {
        // SAFETY: DC ini didapat dari GetDC(NULL) dan hanya dilepas sekali.
        unsafe {
            ReleaseDC(None, self.0);
        }
    }
}

/// Memory DC – dihapus dengan DeleteDC.
pub struct MemDc(HDC);

impl MemDc {
    pub fn compatible(with: HDC) -> Option<Self> {
        // SAFETY: `with` adalah DC valid milik pemanggil.
        let dc = unsafe { CreateCompatibleDC(with) };
        if dc.is_invalid() {
            None
        } else {
            Some(Self(dc))
        }
    }
    pub fn hdc(&self) -> HDC {
        self.0
    }
}

impl Drop for MemDc {
    fn drop(&mut self) {
        // SAFETY: DC dibuat oleh CreateCompatibleDC dan hanya dihapus sekali.
        unsafe {
            let _ = DeleteDC(self.0);
        }
    }
}

/// HBITMAP milik sendiri – dihapus dengan DeleteObject.
pub struct GdiBitmap(HBITMAP);

impl GdiBitmap {
    pub fn handle(&self) -> HBITMAP {
        self.0
    }
}

impl Drop for GdiBitmap {
    fn drop(&mut self) {
        // SAFETY: bitmap milik wrapper ini dan sudah tidak terpilih di DC mana pun
        // (SelectGuard selalu di-drop lebih dulu).
        unsafe {
            let _ = DeleteObject(self.0);
        }
    }
}

/// DIB section 32bpp top-down dengan akses langsung ke piksel BGRA.
pub struct DibSection {
    bitmap: GdiBitmap,
    bits: *mut u8,
    width: u32,
    height: u32,
}

impl DibSection {
    pub fn new(dc: HDC, width: u32, height: u32) -> Result<Self, String> {
        let width = width.max(1);
        let height = height.max(1);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32), // negatif = top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = null_mut();
        // SAFETY: bmi dan bits adalah variabel lokal yang valid selama panggilan.
        let hbmp = unsafe { CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) }
            .map_err(|e| format!("CreateDIBSection: {e}"))?;
        let bitmap = GdiBitmap(hbmp);
        if bits.is_null() {
            return Err("CreateDIBSection mengembalikan buffer null".into());
        }
        Ok(Self {
            bitmap,
            bits: bits.cast::<u8>(),
            width,
            height,
        })
    }

    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn handle(&self) -> HBITMAP {
        self.bitmap.handle()
    }

    pub fn bits_mut(&mut self) -> &mut [u8] {
        let len = self.width as usize * self.height as usize * 4;
        // SAFETY: CreateDIBSection mengalokasikan tepat width*height*4 byte (32bpp, tanpa
        // padding baris) yang hidup selama HBITMAP ada; `&mut self` menjamin akses eksklusif.
        unsafe { std::slice::from_raw_parts_mut(self.bits, len) }
    }
}

/// Memilih object ke DC dan mengembalikan object lama saat drop.
pub struct SelectGuard {
    dc: HDC,
    old: HGDIOBJ,
}

impl SelectGuard {
    pub fn select(dc: HDC, obj: HGDIOBJ) -> Option<Self> {
        // SAFETY: dc dan obj valid milik pemanggil.
        let old = unsafe { SelectObject(dc, obj) };
        if old.is_invalid() {
            None
        } else {
            Some(Self { dc, old })
        }
    }
}

impl Drop for SelectGuard {
    fn drop(&mut self) {
        // SAFETY: mengembalikan object asli DC agar bitmap kita bisa dihapus.
        unsafe {
            SelectObject(self.dc, self.old);
        }
    }
}

/// HICON milik sendiri – dihancurkan dengan DestroyIcon.
pub struct OwnedIcon(HICON);

impl OwnedIcon {
    pub fn handle(&self) -> HICON {
        self.0
    }
}

impl Drop for OwnedIcon {
    fn drop(&mut self) {
        // SAFETY: ikon dibuat oleh CreateIconIndirect dan hanya dihancurkan sekali.
        unsafe {
            let _ = DestroyIcon(self.0);
        }
    }
}

/// tiny-skia menyimpan RGBA premultiplied; DIB untuk UpdateLayeredWindow butuh BGRA
/// premultiplied. Tukar kanal R dan B agar warna tidak tertukar.
pub fn rgba_to_bgra(src: &[u8], dst: &mut [u8]) {
    for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
        d[0] = s[2];
        d[1] = s[1];
        d[2] = s[0];
        d[3] = s[3];
    }
}

/// Mengubah premultiplied RGBA menjadi BGRA straight alpha (untuk ikon).
pub fn rgba_premul_to_bgra_straight(src: &[u8], dst: &mut [u8]) {
    for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
        let a = u32::from(s[3]);
        let un = |c: u8| -> u8 {
            (u32::from(c) * 255 + a / 2)
                .checked_div(a)
                .unwrap_or(0)
                .min(255) as u8
        };
        d[0] = un(s[2]);
        d[1] = un(s[1]);
        d[2] = un(s[0]);
        d[3] = s[3];
    }
}

/// Permukaan jendela layered: DIB dipakai ulang selama ukuran sama.
#[derive(Default)]
pub struct LayeredSurface {
    dib: Option<DibSection>,
}

impl LayeredSurface {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn present(&mut self, hwnd: HWND, origin: [i32; 2], pixmap: &Pixmap) -> Result<(), String> {
        let (w, h) = (pixmap.width(), pixmap.height());
        let screen = ScreenDc::get().ok_or("GetDC gagal")?;
        let mem = MemDc::compatible(screen.hdc()).ok_or("CreateCompatibleDC gagal")?;

        let reuse = matches!(&self.dib, Some(d) if d.width() == w && d.height() == h);
        if !reuse {
            self.dib = None; // hapus bitmap lama lebih dulu
            self.dib = Some(DibSection::new(screen.hdc(), w, h)?);
        }
        let dib = self.dib.as_mut().ok_or("DIB tidak tersedia")?;

        // SAFETY: memastikan antrian GDI selesai sebelum menulis memori bitmap langsung.
        unsafe {
            let _ = GdiFlush();
        }
        rgba_to_bgra(pixmap.data(), dib.bits_mut());

        let _sel = SelectGuard::select(mem.hdc(), dib.handle().into()).ok_or("SelectObject gagal")?;
        let pt_dst = POINT { x: origin[0], y: origin[1] };
        let size = SIZE { cx: w as i32, cy: h as i32 };
        let pt_src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // SAFETY: semua pointer menunjuk variabel lokal yang hidup selama panggilan;
        // DC dan bitmap valid dan dilepas oleh wrapper setelahnya.
        unsafe {
            UpdateLayeredWindow(
                hwnd,
                screen.hdc(),
                Some(&pt_dst),
                Some(&size),
                mem.hdc(),
                Some(&pt_src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
        }
        .map_err(|e| format!("UpdateLayeredWindow: {e}"))
        // Urutan drop: _sel (pulihkan bitmap DC) -> mem (DeleteDC) -> screen (ReleaseDC).
    }
}

/// Membuat HICON 32bpp dari pixmap (untuk ikon tray).
pub fn icon_from_pixmap(pm: &Pixmap) -> Option<OwnedIcon> {
    let (w, h) = (pm.width(), pm.height());
    let screen = ScreenDc::get()?;
    let mut color = DibSection::new(screen.hdc(), w, h).ok()?;
    // SAFETY: lihat LayeredSurface::present.
    unsafe {
        let _ = GdiFlush();
    }
    rgba_premul_to_bgra_straight(pm.data(), color.bits_mut());

    // Mask monokrom (diabaikan untuk ikon 32bpp ber-alpha, tetapi wajib ada).
    let stride = (w as usize).div_ceil(16) * 2;
    let mask_bits = vec![0u8; stride * h as usize];
    // SAFETY: mask_bits berukuran stride*h byte sesuai format bitmap 1bpp word-aligned.
    let hmask = unsafe {
        CreateBitmap(w as i32, h as i32, 1, 1, Some(mask_bits.as_ptr().cast::<c_void>()))
    };
    if hmask.is_invalid() {
        return None;
    }
    let mask = GdiBitmap(hmask);
    let info = ICONINFO {
        fIcon: BOOL::from(true),
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: mask.handle(),
        hbmColor: color.handle(),
    };
    // SAFETY: info valid; CreateIconIndirect menyalin bitmap, jadi wrapper boleh dihapus setelahnya.
    let icon = unsafe { CreateIconIndirect(&info) }.ok()?;
    Some(OwnedIcon(icon))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgba_to_bgra_swaps_red_and_blue() {
        let src = [10u8, 20, 30, 40, 255, 0, 0, 255];
        let mut dst = [0u8; 8];
        rgba_to_bgra(&src, &mut dst);
        assert_eq!(dst, [30, 20, 10, 40, 0, 0, 255, 255]);
    }

    #[test]
    fn tiny_skia_buffer_is_rgba_premultiplied() {
        // Memastikan asumsi urutan kanal tiny-skia: merah murni setengah transparan.
        let mut pm = Pixmap::new(1, 1).unwrap();
        pm.fill(tiny_skia::Color::from_rgba8(255, 0, 0, 128));
        let d = pm.data();
        assert_eq!(d[3], 128);
        assert!(d[0] >= 127 && d[0] <= 129, "R premultiplied");
        assert_eq!((d[1], d[2]), (0, 0));
        let mut out = [0u8; 4];
        rgba_to_bgra(d, &mut out);
        assert_eq!(out[2], d[0], "R pindah ke byte ke-3 (BGRA)");
    }

    #[test]
    fn unpremultiply_for_icon() {
        let src = [64u8, 0, 128, 128];
        let mut dst = [0u8; 4];
        rgba_premul_to_bgra_straight(&src, &mut dst);
        assert_eq!(dst, [255, 0, 128, 128]);
    }
}
