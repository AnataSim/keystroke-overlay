//! Visual Scroll Wheel Connect (VSWC) state machine.
//!
//! Menghubungkan tombol-tombol ke urutan Connect 1..=9 yang berputar tanpa batas:
//! - Scroll wheel BAWAH (delta negatif di Win32): MAJU  (1 -> 2 -> 3 -> ... -> N -> 1)
//! - Scroll wheel ATAS  (delta positif di Win32): MUNDUR (1 -> N -> ... -> 2 -> 1 -> N)
//! - Mendukung `sensitivity` dan `delay_ms` (0..=5000 ms) agar scroll cepat bertubi-tubi
//!   tetap dihitung 1 langkah lalu menunggu cooldown sesuai delay di game.

pub const WHEEL_DELTA_PER_NOTCH: f32 = 120.0;
pub const MIN_WHEEL_SLOT: u8 = 1;
pub const MAX_WHEEL_SLOT: u8 = 9;
pub const MIN_SCROLL_SENS: f32 = 0.1;
pub const MAX_SCROLL_SENS: f32 = 5.0;
pub const DEFAULT_SCROLL_SENS: f32 = 1.0;
pub const MAX_SCROLL_DELAY_MS: u32 = 5_000;

#[derive(Debug, Default)]
pub struct WheelConnectState {
    active_slot: Option<u8>,
    accum: f32,
    last_step_ms: Option<u64>,
}

impl WheelConnectState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn active_slot(&self) -> Option<u8> {
        self.active_slot
    }

    pub fn reset(&mut self, sorted_slots: &[u8]) {
        self.accum = 0.0;
        self.last_step_ms = None;
        self.active_slot = sorted_slots.first().copied();
    }

    /// Memastikan slot aktif tetap valid setelah user menambah/menghapus Connect.
    pub fn ensure_valid(&mut self, sorted_slots: &[u8]) {
        if sorted_slots.is_empty() {
            self.active_slot = None;
            self.accum = 0.0;
            self.last_step_ms = None;
            return;
        }
        if self.active_slot.map_or(true, |s| !sorted_slots.contains(&s)) {
            self.active_slot = Some(sorted_slots[0]);
            self.accum = 0.0;
            self.last_step_ms = None;
        }
    }

    /// Menyinkronkan slot aktif ketika user menekan langsung tombol yang terhubung ke Connect N.
    pub fn sync_to_slot(&mut self, slot: u8, sorted_slots: &[u8]) -> bool {
        if !sorted_slots.contains(&slot) {
            return false;
        }
        self.accum = 0.0;
        self.last_step_ms = None;
        if self.active_slot != Some(slot) {
            self.active_slot = Some(slot);
            true
        } else {
            false
        }
    }

    /// Memproses delta scroll mentah dari Raw Input (`+120` = atas, `-120` = bawah).
    /// Jika `delay_ms > 0`, flick scroll cepat dihitung 1 langkah lalu masuk cooldown `delay_ms`.
    /// Mengembalikan `true` bila slot aktif berpindah.
    pub fn apply_scroll(
        &mut self,
        raw_delta: i16,
        sorted_slots: &[u8],
        sensitivity: f32,
        invert: bool,
        delay_ms: u32,
        now_ms: u64,
    ) -> bool {
        if raw_delta == 0 || sorted_slots.is_empty() {
            return false;
        }
        self.ensure_valid(sorted_slots);
        if sorted_slots.len() == 1 {
            return false;
        }

        let delay = u64::from(delay_ms.min(MAX_SCROLL_DELAY_MS));
        if delay > 0 {
            if let Some(prev) = self.last_step_ms {
                if now_ms.saturating_sub(prev) < delay {
                    // Masih dalam masa delay: abaikan scroll lanjutan dan buang sisa akumulasi.
                    self.accum = 0.0;
                    return false;
                }
            }
        }

        let sens = if sensitivity.is_finite() {
            sensitivity.clamp(MIN_SCROLL_SENS, MAX_SCROLL_SENS)
        } else {
            DEFAULT_SCROLL_SENS
        };

        // Win32: raw_delta < 0 adalah scroll BAWAH (maju +1), raw_delta > 0 adalah scroll ATAS (mundur -1).
        let dir = if invert { 1.0 } else { -1.0 };
        let step_delta = (f32::from(raw_delta) / WHEEL_DELTA_PER_NOTCH) * dir * sens;

        // Jika arah scroll berbalik, buang sisa pecahan lama agar respon balik arah instan.
        if (self.accum > 0.0 && step_delta < 0.0) || (self.accum < 0.0 && step_delta > 0.0) {
            self.accum = 0.0;
        }
        self.accum = (self.accum + step_delta).clamp(-1000.0, 1000.0);

        let raw_steps = self.accum.trunc() as i32;
        if raw_steps == 0 {
            return false;
        }

        let steps = if delay > 0 {
            // Saat delay aktif, scroll banyak sekaligus tetap dihitung tepat 1 langkah + mulai cooldown.
            self.accum = 0.0;
            self.last_step_ms = Some(now_ms);
            raw_steps.signum()
        } else {
            self.accum -= raw_steps as f32;
            raw_steps
        };

        let cur_idx = self
            .active_slot
            .and_then(|s| sorted_slots.iter().position(|&x| x == s))
            .unwrap_or(0);
        let n = sorted_slots.len() as i32;
        let next_idx = ((cur_idx as i32 + steps).rem_euclid(n)) as usize;
        let next_slot = sorted_slots[next_idx];
        let changed = self.active_slot != Some(next_slot);
        self.active_slot = Some(next_slot);
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_slot_cycle_matches_user_example() {
        let slots = [1, 2, 3];
        let mut st = WheelConnectState::new();
        st.ensure_valid(&slots);
        assert_eq!(st.active_slot(), Some(1));

        // Scroll atas (+120) -> mundur ke Connect 3 ("8") lalu Connect 2 ("9") lalu Connect 1 ("0").
        assert!(st.apply_scroll(120, &slots, 1.0, false, 0, 100));
        assert_eq!(st.active_slot(), Some(3));
        assert!(st.apply_scroll(120, &slots, 1.0, false, 0, 110));
        assert_eq!(st.active_slot(), Some(2));
        assert!(st.apply_scroll(120, &slots, 1.0, false, 0, 120));
        assert_eq!(st.active_slot(), Some(1));

        // Scroll bawah (-120) -> maju ke Connect 2 ("9") lalu Connect 3 ("8") lalu Connect 1 ("0").
        assert!(st.apply_scroll(-120, &slots, 1.0, false, 0, 130));
        assert_eq!(st.active_slot(), Some(2));
        assert!(st.apply_scroll(-120, &slots, 1.0, false, 0, 140));
        assert_eq!(st.active_slot(), Some(3));
        assert!(st.apply_scroll(-120, &slots, 1.0, false, 0, 150));
        assert_eq!(st.active_slot(), Some(1));
    }

    #[test]
    fn nine_slot_infinite_wrap_both_directions() {
        let slots = [1, 2, 3, 4, 5, 6, 7, 8, 9];
        let mut st = WheelConnectState::new();
        st.ensure_valid(&slots);

        let mut seq_down = vec![st.active_slot().unwrap()];
        for i in 0..10 {
            st.apply_scroll(-120, &slots, 1.0, false, 0, i * 10);
            seq_down.push(st.active_slot().unwrap());
        }
        assert_eq!(seq_down, vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 1, 2]);

        st.reset(&slots);
        let mut seq_up = vec![st.active_slot().unwrap()];
        for i in 0..11 {
            st.apply_scroll(120, &slots, 1.0, false, 0, i * 10);
            seq_up.push(st.active_slot().unwrap());
        }
        assert_eq!(seq_up, vec![1, 9, 8, 7, 6, 5, 4, 3, 2, 1, 9, 8]);
    }

    #[test]
    fn sensitivity_syncs_notch_rate_and_direction_reversal() {
        let slots = [1, 2, 3];
        let mut st = WheelConnectState::new();
        st.ensure_valid(&slots);

        assert!(!st.apply_scroll(-120, &slots, 0.5, false, 0, 10));
        assert_eq!(st.active_slot(), Some(1));
        assert!(st.apply_scroll(-120, &slots, 0.5, false, 0, 20));
        assert_eq!(st.active_slot(), Some(2));

        assert!(!st.apply_scroll(-120, &slots, 0.5, false, 0, 30));
        assert!(!st.apply_scroll(120, &slots, 0.5, false, 0, 40));
        assert!(st.apply_scroll(120, &slots, 0.5, false, 0, 50));
        assert_eq!(st.active_slot(), Some(1));

        assert!(st.apply_scroll(-120, &slots, 2.0, false, 0, 60));
        assert_eq!(st.active_slot(), Some(3));
    }

    #[test]
    fn scroll_delay_collapses_fast_flick_into_single_step() {
        let slots = [1, 2, 3];
        let mut st = WheelConnectState::new();
        st.ensure_valid(&slots);

        // Flick scroll atas 20x dalam 200ms dengan delay 300ms -> tetap hanya 1 langkah (1 -> 3).
        assert!(st.apply_scroll(600, &slots, 1.0, false, 300, 1_000));
        assert_eq!(st.active_slot(), Some(3));
        for i in 1..20 {
            assert!(
                !st.apply_scroll(120, &slots, 1.0, false, 300, 1_000 + i * 10),
                "scroll selama masa delay 300ms harus diabaikan"
            );
        }
        assert_eq!(st.active_slot(), Some(3));

        // Setelah >= 300ms (t = 1300), scroll berikutnya langsung dihitung 1 langkah lagi (3 -> 2).
        assert!(st.apply_scroll(120, &slots, 1.0, false, 300, 1_300));
        assert_eq!(st.active_slot(), Some(2));

        // Uji batas maksimal 5 detik (5000ms).
        assert!(!st.apply_scroll(120, &slots, 1.0, false, 99_999, 6_299));
        assert!(st.apply_scroll(120, &slots, 1.0, false, 99_999, 6_300));
        assert_eq!(st.active_slot(), Some(1));
    }

    #[test]
    fn sync_to_key_press_and_extreme_deltas() {
        let slots = [1, 2, 3];
        let mut st = WheelConnectState::new();
        st.ensure_valid(&slots);
        assert!(st.sync_to_slot(3, &slots));
        assert_eq!(st.active_slot(), Some(3));
        assert!(!st.sync_to_slot(3, &slots));
        assert!(!st.sync_to_slot(9, &slots));

        st.apply_scroll(i16::MAX, &slots, f32::NAN, false, 500, 100);
        st.apply_scroll(i16::MIN, &slots, 5.0, true, 500, 700);
        assert!(slots.contains(&st.active_slot().unwrap()));
    }
}
