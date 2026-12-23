//! Render teks label dengan fontdue + cache glyph.
//!
//! Hemat RAM: font sistem dimuat hanya saat perlu me-rasterisasi glyph baru dan
//! dilepas setelah keluar mode edit. Glyph yang sudah dirasterisasi tetap di cache,
//! sehingga mode normal tidak perlu menyimpan seluruh font di memori.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use fontdue::{Font, FontSettings, Metrics};
use tiny_skia::{Pixmap, PremultipliedColorU8};

const MAX_GLYPHS: usize = 768;
const MAX_FONT_BYTES: u64 = 40 * 1024 * 1024;
const FONT_CANDIDATES: [&str; 6] = [
    "segoeuib.ttf",
    "seguisb.ttf",
    "segoeui.ttf",
    "arialbd.ttf",
    "arial.ttf",
    "tahoma.ttf",
];

struct Glyph {
    metrics: Metrics,
    coverage: Vec<u8>,
}

pub struct TextRenderer {
    font: Option<Font>,
    load_failed: bool,
    glyphs: HashMap<(char, u32), Glyph>,
}

fn size_key(px: f32) -> u32 {
    let px = if px.is_finite() { px } else { 12.0 };
    (px.clamp(4.0, 256.0) * 2.0).round() as u32
}

fn load_system_font() -> Option<Font> {
    let windir = std::env::var_os("WINDIR")
        .or_else(|| std::env::var_os("SystemRoot"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let fonts = windir.join("Fonts");
    for name in FONT_CANDIDATES {
        let path = fonts.join(name);
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta.len() > MAX_FONT_BYTES {
            continue;
        }
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        let settings = FontSettings {
            scale: 40.0,
            load_substitutions: false,
            ..FontSettings::default()
        };
        match Font::from_bytes(bytes, settings) {
            Ok(f) => return Some(f),
            Err(e) => log_warn!("font {name} gagal dimuat: {e}"),
        }
    }
    None
}

impl TextRenderer {
    pub fn new() -> Self {
        Self {
            font: None,
            load_failed: false,
            glyphs: HashMap::new(),
        }
    }

    /// Melepas font dari memori (glyph cache tetap).
    pub fn release_font(&mut self) {
        self.font = None;
    }

    fn ensure_font(&mut self) -> bool {
        if self.font.is_none() && !self.load_failed {
            match load_system_font() {
                Some(f) => self.font = Some(f),
                None => {
                    self.load_failed = true;
                    log_warn!("tidak ada font sistem yang bisa dimuat; label tidak digambar");
                }
            }
        }
        self.font.is_some()
    }

    fn glyph(&mut self, ch: char, key: u32) -> Option<&Glyph> {
        if !self.glyphs.contains_key(&(ch, key)) {
            if !self.ensure_font() {
                return None;
            }
            let font = self.font.as_ref()?;
            let (metrics, coverage) = font.rasterize(ch, key as f32 / 2.0);
            if self.glyphs.len() >= MAX_GLYPHS {
                self.glyphs.clear();
            }
            self.glyphs.insert((ch, key), Glyph { metrics, coverage });
        }
        self.glyphs.get(&(ch, key))
    }

    pub fn measure(&mut self, text: &str, px: f32) -> f32 {
        let key = size_key(px);
        let mut w = 0.0;
        for ch in text.chars() {
            if let Some(g) = self.glyph(ch, key) {
                w += g.metrics.advance_width;
            }
        }
        w
    }

    /// Ukuran font terbesar (<= max_h) yang membuat teks muat di max_w.
    pub fn fit_size(&mut self, text: &str, max_w: f32, max_h: f32) -> f32 {
        let mut px = max_h.max(6.0);
        let w = self.measure(text, px);
        if w > max_w && w > 0.0 {
            px = (px * max_w / w).max(6.0);
        }
        px
    }

    /// Menggambar teks dengan pusat tinta (ink) tepat di (cx, cy).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_centered(
        &mut self,
        pm: &mut Pixmap,
        text: &str,
        cx: f32,
        cy: f32,
        px: f32,
        rgb: [u8; 3],
        alpha: f32,
    ) {
        let key = size_key(px);
        // Ukur lebar dan batas vertikal tinta relatif baseline.
        let mut width = 0.0f32;
        let mut top = f32::MAX;
        let mut bottom = f32::MIN;
        for ch in text.chars() {
            if let Some(g) = self.glyph(ch, key) {
                width += g.metrics.advance_width;
                if g.metrics.height > 0 {
                    let gt = -(g.metrics.height as f32 + g.metrics.ymin as f32);
                    let gb = -(g.metrics.ymin as f32);
                    top = top.min(gt);
                    bottom = bottom.max(gb);
                }
            }
        }
        if width <= 0.0 || top > bottom {
            return;
        }
        let baseline = cy - (top + bottom) / 2.0;
        let mut pen = cx - width / 2.0;
        for ch in text.chars() {
            let Some(g) = self.glyph(ch, key) else {
                continue;
            };
            let gx = (pen + g.metrics.xmin as f32).round() as i32;
            let gy = (baseline - g.metrics.height as f32 - g.metrics.ymin as f32).round() as i32;
            blend_coverage(pm, gx, gy, g.metrics.width, g.metrics.height, &g.coverage, rgb, alpha);
            pen += g.metrics.advance_width;
        }
    }
}

/// Mencampur bitmap coverage (0..255) berwarna `rgb` ke pixmap premultiplied (src-over).
#[allow(clippy::too_many_arguments)]
fn blend_coverage(
    pm: &mut Pixmap,
    gx: i32,
    gy: i32,
    w: usize,
    h: usize,
    coverage: &[u8],
    rgb: [u8; 3],
    alpha: f32,
) {
    let pw = pm.width() as i32;
    let ph = pm.height() as i32;
    let a_mul = (alpha.clamp(0.0, 1.0) * 255.0).round() as u32;
    if a_mul == 0 || coverage.len() < w * h {
        return;
    }
    let pixels = pm.pixels_mut();
    for row in 0..h {
        let y = gy + row as i32;
        if y < 0 || y >= ph {
            continue;
        }
        for col in 0..w {
            let x = gx + col as i32;
            if x < 0 || x >= pw {
                continue;
            }
            let c = u32::from(coverage[row * w + col]);
            let a = c * a_mul / 255;
            if a == 0 {
                continue;
            }
            let idx = (y * pw + x) as usize;
            let Some(dst) = pixels.get_mut(idx) else {
                continue;
            };
            let inv = 255 - a;
            let r = u32::from(rgb[0]) * a / 255 + u32::from(dst.red()) * inv / 255;
            let g = u32::from(rgb[1]) * a / 255 + u32::from(dst.green()) * inv / 255;
            let b = u32::from(rgb[2]) * a / 255 + u32::from(dst.blue()) * inv / 255;
            let na = a + u32::from(dst.alpha()) * inv / 255;
            if let Some(p) = PremultipliedColorU8::from_rgba(
                r.min(255) as u8,
                g.min(255) as u8,
                b.min(255) as u8,
                na.min(255) as u8,
            ) {
                *dst = p;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blend_full_coverage_gives_opaque_color() {
        let mut pm = Pixmap::new(2, 2).unwrap();
        blend_coverage(&mut pm, 0, 0, 2, 2, &[255, 0, 128, 255], [255, 255, 255], 1.0);
        let px = pm.pixels();
        assert_eq!(px[0].alpha(), 255);
        assert_eq!(px[1].alpha(), 0);
        assert!(px[2].alpha() > 100 && px[2].alpha() < 140);
        // Premultiplied: komponen warna tidak boleh melebihi alpha.
        assert!(px[2].red() <= px[2].alpha());
    }

    #[test]
    fn blend_clips_outside() {
        let mut pm = Pixmap::new(2, 2).unwrap();
        blend_coverage(&mut pm, -5, -5, 2, 2, &[255; 4], [255, 0, 0], 1.0);
        blend_coverage(&mut pm, 1, 1, 4, 4, &[255; 16], [255, 0, 0], 1.0);
        assert_eq!(pm.pixels()[3].alpha(), 255);
        assert_eq!(pm.pixels()[0].alpha(), 0);
    }
}
