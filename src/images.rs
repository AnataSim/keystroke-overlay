//! Pemuatan gambar PNG: validasi ukuran file & resolusi, decode sekali, cache di memori.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use tiny_skia::{BlendMode, FilterQuality, Pixmap, PixmapPaint, Transform};

use crate::config::is_valid_image_name;
use crate::keys::KeyId;
use crate::security;

/// Batas ukuran file sumber.
pub const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
/// Batas resolusi PNG yang mau di-decode.
pub const MAX_DIM: u32 = 2048;
/// Gambar disimpan di memori maksimal sebesar ini (sisi terpanjang) untuk menghemat RAM.
pub const CACHE_MAX_DIM: u32 = 384;

const PNG_SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];

/// Membaca lebar/tinggi dari header IHDR tanpa decode.
pub fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || bytes[..8] != PNG_SIGNATURE || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    Some((w, h))
}

pub fn validate_png(bytes: &[u8]) -> Result<(u32, u32), String> {
    let (w, h) = png_dimensions(bytes).ok_or_else(|| "bukan file PNG yang valid".to_string())?;
    if w == 0 || h == 0 {
        return Err("resolusi PNG 0".into());
    }
    if w > MAX_DIM || h > MAX_DIM {
        return Err(format!(
            "resolusi {w}x{h} melebihi batas {MAX_DIM}x{MAX_DIM}"
        ));
    }
    Ok((w, h))
}

fn resize(src: &Pixmap, nw: u32, nh: u32) -> Option<Pixmap> {
    let mut dst = Pixmap::new(nw.max(1), nh.max(1))?;
    let sx = dst.width() as f32 / src.width() as f32;
    let sy = dst.height() as f32 / src.height() as f32;
    let paint = PixmapPaint {
        opacity: 1.0,
        blend_mode: BlendMode::Source,
        quality: FilterQuality::Bilinear,
    };
    dst.draw_pixmap(0, 0, src.as_ref(), &paint, Transform::from_scale(sx, sy), None);
    Some(dst)
}

/// Memperkecil bertahap (setengah demi setengah) agar hasil tidak bergerigi.
fn shrink_to_fit(mut p: Pixmap, max: u32) -> Pixmap {
    while p.width() > max * 2 || p.height() > max * 2 {
        match resize(&p, p.width().div_ceil(2), p.height().div_ceil(2)) {
            Some(n) => p = n,
            None => return p,
        }
    }
    let longest = p.width().max(p.height());
    if longest > max {
        let f = max as f32 / longest as f32;
        let nw = ((p.width() as f32 * f).round() as u32).max(1);
        let nh = ((p.height() as f32 * f).round() as u32).max(1);
        if let Some(n) = resize(&p, nw, nh) {
            return n;
        }
    }
    p
}

pub fn decode_limited(bytes: &[u8]) -> Result<Pixmap, String> {
    validate_png(bytes)?;
    let p = Pixmap::decode_png(bytes).map_err(|e| format!("PNG rusak: {e}"))?;
    Ok(shrink_to_fit(p, CACHE_MAX_DIM))
}

fn read_limited(path: &Path) -> Result<Vec<u8>, String> {
    if security::is_reparse_point(path) {
        return Err("file adalah symbolic link / reparse point".into());
    }
    let meta = fs::metadata(path).map_err(|e| format!("file tidak bisa dibaca: {e}"))?;
    if !meta.is_file() {
        return Err("bukan file".into());
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(format!(
            "ukuran file {} KB melebihi batas {} KB",
            meta.len() / 1024,
            MAX_FILE_BYTES / 1024
        ));
    }
    fs::read(path).map_err(|e| format!("file tidak bisa dibaca: {e}"))
}

fn unique_suffix() -> String {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{ms}_{n}")
}

/// Cache gambar hasil decode. `None` = gagal dimuat (tidak dicoba ulang tiap frame).
pub struct ImageCache {
    dir: PathBuf,
    entries: HashMap<String, Option<Pixmap>>,
}

impl ImageCache {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            entries: HashMap::new(),
        }
    }

    /// Memastikan gambar sudah dicoba dimuat (sekali saja), dengan verifikasi SHA-256 bila ada.
    pub fn ensure(&mut self, name: &str, expected_sha256: Option<&str>) {
        if self.entries.contains_key(name) {
            return;
        }
        let loaded = if is_valid_image_name(name) {
            read_limited(&self.dir.join(name)).and_then(|b| {
                if let Some(expected) = expected_sha256 {
                    let actual = security::sha256_hex(&b);
                    if !security::constant_time_hex_eq(&actual, expected) {
                        return Err("integritas SHA-256 gambar tidak cocok (file diubah)".into());
                    }
                }
                decode_limited(&b)
            })
        } else {
            Err("nama file tidak valid".into())
        };
        match loaded {
            Ok(p) => {
                self.entries.insert(name.to_string(), Some(p));
            }
            Err(e) => {
                log_warn!("gambar '{name}' tidak bisa dimuat, memakai kotak bawaan: {e}");
                self.entries.insert(name.to_string(), None);
            }
        }
    }

    pub fn get(&self, name: &str) -> Option<&Pixmap> {
        self.entries.get(name).and_then(|o| o.as_ref())
    }

    /// Validasi, salin ke folder AppData, dan cache. Mengembalikan `(nama_file, sha256_hex)`.
    pub fn import(&mut self, src: &Path, key: KeyId, pressed: bool) -> Result<(String, String), String> {
        let bytes = read_limited(src)?;
        let pixmap = decode_limited(&bytes)?;
        let hash = security::sha256_hex(&bytes);
        fs::create_dir_all(&self.dir).map_err(|e| format!("folder gambar: {e}"))?;
        let name = format!(
            "key_{:04x}_{}_{}.png",
            key.0,
            if pressed { "pressed" } else { "normal" },
            unique_suffix()
        );
        let dest = self.dir.join(&name);
        let tmp = dest.with_extension("png.tmp");
        if security::is_reparse_point(&dest) || security::is_reparse_point(&tmp) {
            return Err("tujuan gambar adalah reparse point".into());
        }
        if let Err(e) = fs::write(&tmp, &bytes).and_then(|_| fs::rename(&tmp, &dest)) {
            let _ = fs::remove_file(&tmp);
            return Err(format!("gagal menyalin gambar: {e}"));
        }
        self.entries.insert(name.clone(), Some(pixmap));
        Ok((name, hash))
    }

    /// Membuang dari cache dan menghapus salinan di AppData.
    pub fn forget_and_delete(&mut self, name: &str) {
        self.entries.remove(name);
        if is_valid_image_name(name) {
            if let Err(e) = fs::remove_file(self.dir.join(name)) {
                if e.kind() != std::io::ErrorKind::NotFound {
                    log_warn!("gagal menghapus gambar lama: {e}");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_header(w: u32, h: u32) -> Vec<u8> {
        let mut v = PNG_SIGNATURE.to_vec();
        v.extend_from_slice(&13u32.to_be_bytes());
        v.extend_from_slice(b"IHDR");
        v.extend_from_slice(&w.to_be_bytes());
        v.extend_from_slice(&h.to_be_bytes());
        v.extend_from_slice(&[8, 6, 0, 0, 0]);
        v
    }

    #[test]
    fn reads_dimensions() {
        assert_eq!(png_dimensions(&png_header(64, 32)), Some((64, 32)));
        assert_eq!(png_dimensions(b"GIF89a....................."), None);
        assert_eq!(png_dimensions(&[]), None);
    }

    #[test]
    fn rejects_oversized_and_corrupt() {
        assert!(validate_png(&png_header(4096, 10)).is_err());
        assert!(validate_png(&png_header(0, 10)).is_err());
        assert!(validate_png(&png_header(256, 256)).is_ok());
        // Header valid tapi data terpotong -> error, bukan panic.
        assert!(decode_limited(&png_header(16, 16)).is_err());
    }

    #[test]
    fn decode_real_png_and_shrink() {
        let mut p = Pixmap::new(1000, 500).unwrap();
        p.fill(tiny_skia::Color::from_rgba8(255, 0, 0, 255));
        let bytes = p.encode_png().unwrap();
        let d = decode_limited(&bytes).unwrap();
        assert_eq!(d.width(), CACHE_MAX_DIM);
        assert_eq!(d.height(), CACHE_MAX_DIM / 2);
    }

    #[test]
    fn missing_file_is_cached_as_failure() {
        let dir = std::env::temp_dir().join("keystroke-overlay-no-such-dir");
        let mut c = ImageCache::new(dir);
        c.ensure("tidak_ada.png", None);
        assert!(c.get("tidak_ada.png").is_none());
        c.ensure("../jahat.png", None);
        assert!(c.get("../jahat.png").is_none());
    }
}
