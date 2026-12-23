//! State dan fisika visualisasi sensor mouse 1:1 + cursor trail.
//!
//! Logika murni (tanpa Win32) agar mudah diuji dan tetap ringan untuk mouse 1000–8000 Hz:
//! - Event `WM_INPUT` hanya memanggil `push_delta` (penjumlahan integer O(1), tanpa alokasi).
//! - Timer 60 Hz memanggil `tick` untuk memperbarui posisi sensor lingkaran + jejak garis.
//! - Ketika sensor sudah kembali ke pusat dan trail habis, `active` menjadi `false`
//!   sehingga timer dimatikan (CPU 0% saat mouse diam).

use std::collections::VecDeque;

/// Umur satu titik cursor trail sebelum memudar penuh.
pub const TRAIL_LIFE_MS: u64 = 320;
const MAX_TRAIL_POINTS: usize = 48;
/// Skala dasar: 120 raw counts pada sensitivitas 1.0 = jarak penuh radius kotak.
const COUNTS_TO_FULL_RADIUS: f32 = 120.0;
/// Waktu paruh kembalinya sensor ke tengah (ms).
const RETURN_HALF_LIFE_MS: f32 = 110.0;
const IDLE_EPSILON: f32 = 0.004;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrailPoint {
    /// Posisi ternormalisasi dalam lingkaran satuan `x^2 + y^2 <= 1.0`.
    pub x: f32,
    pub y: f32,
    pub time_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TickOutcome {
    /// `true` bila tampilan perlu digambar ulang.
    pub changed: bool,
    /// `true` selama sensor masih bergerak / belum kembali ke pusat / trail masih terlihat.
    pub active: bool,
}

#[derive(Debug, Default)]
pub struct MousePadState {
    x: f32,
    y: f32,
    pending_dx: i64,
    pending_dy: i64,
    last_abs: Option<(i32, i32)>,
    last_tick_ms: Option<u64>,
    trail: VecDeque<TrailPoint>,
}

impl MousePadState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Menampung delta mentah dari Raw Input (O(1), tanpa alokasi).
    /// Mengembalikan `true` jika ada gerakan non-nol.
    pub fn push_raw(&mut self, dx: i32, dy: i32, absolute: bool) -> bool {
        let (rdx, rdy) = if absolute {
            let prev = self.last_abs.replace((dx, dy));
            let Some((px, py)) = prev else {
                return false;
            };
            // Koordinat absolut Raw Input berada pada rentang 0..65535; skalakan agar wajar.
            ((dx.saturating_sub(px)) / 32, (dy.saturating_sub(py)) / 32)
        } else {
            self.last_abs = None;
            (dx, dy)
        };
        if rdx == 0 && rdy == 0 {
            return false;
        }
        self.pending_dx = self.pending_dx.saturating_add(i64::from(rdx));
        self.pending_dy = self.pending_dy.saturating_add(i64::from(rdy));
        true
    }

    pub fn pos(&self) -> (f32, f32) {
        (self.x, self.y)
    }

    pub fn trail(&self) -> &VecDeque<TrailPoint> {
        &self.trail
    }

    pub fn is_active(&self) -> bool {
        self.pending_dx != 0
            || self.pending_dy != 0
            || self.x.abs() > IDLE_EPSILON
            || self.y.abs() > IDLE_EPSILON
            || !self.trail.is_empty()
    }

    pub fn clear(&mut self) -> bool {
        let was_active = self.is_active();
        self.x = 0.0;
        self.y = 0.0;
        self.pending_dx = 0;
        self.pending_dy = 0;
        self.last_abs = None;
        self.last_tick_ms = None;
        self.trail.clear();
        was_active
    }

    /// Memajukan fisika sensor & jejak garis satu langkah (dipanggil maksimal ~60 Hz).
    pub fn tick(&mut self, now_ms: u64, sensitivity: f32) -> TickOutcome {
        let dt_ms = self
            .last_tick_ms
            .map(|prev| now_ms.saturating_sub(prev).min(100))
            .unwrap_or(16) as f32;
        self.last_tick_ms = Some(now_ms);

        let prev_x = self.x;
        let prev_y = self.y;
        let prev_trail_len = self.trail.len();

        let dx = self.pending_dx as f32;
        let dy = self.pending_dy as f32;
        self.pending_dx = 0;
        self.pending_dy = 0;

        let had_input = dx != 0.0 || dy != 0.0;

        // Tarikan elastis kembali ke pusat (0, 0).
        if dt_ms > 0.0 {
            let decay = 0.5_f32.powf(dt_ms / RETURN_HALF_LIFE_MS);
            self.x *= decay;
            self.y *= decay;
        }

        if had_input {
            let sens = if sensitivity.is_finite() {
                sensitivity.clamp(0.05, 4.0)
            } else {
                1.0
            };
            let scale = sens / COUNTS_TO_FULL_RADIUS;
            self.x += dx * scale;
            self.y += dy * scale;

            // Clamp ke dalam lingkaran radius 1.0 agar sensor tidak keluar dari kotak 1:1.
            let len_sq = self.x * self.x + self.y * self.y;
            if len_sq > 1.0 {
                let len = len_sq.sqrt();
                self.x /= len;
                self.y /= len;
            }
        }

        // Jika sudah sangat dekat dengan pusat dan tidak ada input, nolkan agar bisa idle.
        if !had_input && self.x.abs() <= IDLE_EPSILON && self.y.abs() <= IDLE_EPSILON {
            self.x = 0.0;
            self.y = 0.0;
        }

        // Buang titik jejak yang sudah kedaluwarsa.
        while let Some(front) = self.trail.front() {
            if now_ms.saturating_sub(front.time_ms) > TRAIL_LIFE_MS {
                self.trail.pop_front();
            } else {
                break;
            }
        }

        // Rekam titik jejak bila sensor berpindah atau baru bergerak dari pusat.
        let moved_from_last = self
            .trail
            .back()
            .map(|p| {
                let ddx = self.x - p.x;
                let ddy = self.y - p.y;
                ddx * ddx + ddy * ddy > 0.0004
            })
            .unwrap_or(had_input || self.x != 0.0 || self.y != 0.0);

        if moved_from_last && (had_input || !self.trail.is_empty()) {
            // Sisipkan titik asal (0,0) di awal gerakan agar garis mulai dari posisi awal.
            if self.trail.is_empty() && (prev_x != self.x || prev_y != self.y) {
                self.trail.push_back(TrailPoint {
                    x: prev_x,
                    y: prev_y,
                    time_ms: now_ms,
                });
            }
            if self.trail.len() >= MAX_TRAIL_POINTS {
                self.trail.pop_front();
            }
            self.trail.push_back(TrailPoint {
                x: self.x,
                y: self.y,
                time_ms: now_ms,
            });
        }

        let active = self.is_active();
        if !active {
            self.last_tick_ms = None;
        }
        // Saat trail masih ada, alpha memudar tiap frame -> perlu render ulang.
        let changed = had_input
            || (self.x - prev_x).abs() > 1e-4
            || (self.y - prev_y).abs() > 1e-4
            || self.trail.len() != prev_trail_len
            || !self.trail.is_empty();

        TickOutcome { changed, active }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn movement_clamps_to_unit_circle_and_creates_trail() {
        let mut s = MousePadState::new();
        assert!(!s.is_active());
        assert!(s.push_raw(500, 500, false));
        let out = s.tick(100, 1.0);
        assert!(out.changed && out.active);
        let (x, y) = s.pos();
        let r = (x * x + y * y).sqrt();
        assert!((0.99..=1.0001).contains(&r), "ter-clamp ke lingkaran satuan: {r}");
        assert!(s.trail().len() >= 2);
    }

    #[test]
    fn decays_back_to_center_and_becomes_idle() {
        let mut s = MousePadState::new();
        s.push_raw(60, 0, false);
        s.tick(0, 1.0);
        assert!(s.pos().0 > 0.3);

        let mut t = 16;
        let mut settled = false;
        for _ in 0..150 {
            let out = s.tick(t, 1.0);
            if !out.active {
                settled = true;
                break;
            }
            t += 16;
        }
        assert!(settled, "harus kembali idle agar timer bisa dimatikan");
        assert_eq!(s.pos(), (0.0, 0.0));
        assert!(s.trail().is_empty());
    }

    #[test]
    fn clear_resets_immediately() {
        let mut s = MousePadState::new();
        s.push_raw(80, -40, false);
        s.tick(10, 1.0);
        assert!(s.clear());
        assert!(!s.is_active());
        assert!(!s.clear());
    }
}
