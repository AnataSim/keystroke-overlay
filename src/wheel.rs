//! Visual Scroll Wheel Connect (VSWC) state machine.
//!
//! Menghubungkan tombol-tombol ke urutan Connect 1..=9 yang berputar tanpa batas:
//! - Scroll wheel BAWAH (delta negatif di Win32): MAJU  (1 -> 2 -> 3 -> ... -> N -> 1)
//! - Scroll wheel ATAS  (delta positif di Win32): MUNDUR (1 -> N -> ... -> 2 -> 1 -> N)
//! - Mendukung `sensitivity`, `delay_ms` (0..=5000 ms), dan `smart_reset`:
//!   - 1 guliran panjang terus-menerus (`scrollllllllll`, jeda antar notch < 95 ms)
//!     tetap dihitung 1 langkah lalu ditahan selama `delay_ms`.
//!   - Jika ada jeda singkat (>= 95 ms) lalu scroll lagi (`scrollll ... scrollll`),
//!     atau arah scroll dibalik, delay langsung di-reset agar langsung pindah.

pub const WHEEL_DELTA_PER_NOTCH: f32 = 120.0;
pub const MIN_WHEEL_SLOT: u8 = 1;
pub const MAX_WHEEL_SLOT: u8 = 9;
pub const MIN_SCROLL_SENS: f32 = 0.1;
pub const MAX_SCROLL_SENS: f32 = 5.0;
pub const DEFAULT_SCROLL_SENS: f32 = 1.0;
pub const MAX_SCROLL_DELAY_MS: u32 = 5_000;
/// Jeda minimal antar event wheel (ms) untuk mendeteksi dua gestur scroll terpisah.
pub const GESTURE_BREAK_MS: u64 = 95;

#[derive(Debug, Default)]
pub struct WheelConnectState {
    active_slot: Option<u8>,
    accum: f32,
    last_step_ms: Option<u64>,
    last_event_ms: Option<u64>,
    last_dir: i8,
}

impl WheelConnectState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn active_slot(&self) -> Option<u8> {
        self.active_slot
    }

    fn clear_timing(&mut self) {
        self.accum = 0.0;
        self.last_step_ms = None;
        self.last_event_ms = None;
        self.last_dir = 0;
    }

    pub fn reset(&mut self, sorted_slots: &[u8]) {
        self.clear_timing();
        self.active_slot = sorted_slots.first().copied();
    }

    /// Memastikan slot aktif tetap valid setelah user menambah/menghapus Connect.
    pub fn ensure_valid(&mut self, sorted_slots: &[u8]) {
        if sorted_slots.is_empty() {
            self.active_slot = None;
            self.clear_timing();
            return;
        }
        if self.active_slot.map_or(true, |s| !sorted_slots.contains(&s)) {
            self.active_slot = Some(sorted_slots[0]);
            self.clear_timing();
        }
    }

    /// Menyinkronkan slot aktif ketika user menekan langsung tombol yang terhubung ke Connect N.
    pub fn sync_to_slot(&mut self, slot: u8, sorted_slots: &[u8]) -> bool {
        if !sorted_slots.contains(&slot) {
            return false;
        }
        self.clear_timing();
        if self.active_slot != Some(slot) {
            self.active_slot = Some(slot);
            true
        } else {
            false
        }
    }

    /// Memproses delta scroll mentah dari Raw Input (`+120` = atas, `-120` = bawah).
    /// - Jika `delay_ms > 0`: scroll cepat terus-menerus dihitung 1 langkah lalu masuk cooldown.
    /// - Jika `smart_reset == true`: jeda >= `GESTURE_BREAK_MS` antar scroll (scroll terpisah)
    ///   atau pembalikan arah scroll langsung me-reset delay.
    #[allow(clippy::too_many_arguments)]
    pub fn apply_scroll(
        &mut self,
        raw_delta: i16,
        sorted_slots: &[u8],
        sensitivity: f32,
        invert: bool,
        delay_ms: u32,
        smart_reset: bool,
        now_ms: u64,
    ) -> bool {
        if raw_delta == 0 || sorted_slots.is_empty() {
            return false;
        }
        self.ensure_valid(sorted_slots);
        if sorted_slots.len() == 1 {
            return false;
        }

        // Win32: raw_delta < 0 adalah scroll BAWAH (maju +1), raw_delta > 0 adalah scroll ATAS (mundur -1).
        let dir: f32 = if invert { 1.0 } else { -1.0 };
        let dir_sign: i8 = if (raw_delta > 0) ^ invert { -1 } else { 1 };
        let delay = u64::from(delay_ms.min(MAX_SCROLL_DELAY_MS));

        if delay > 0 {
            if let Some(prev_step) = self.last_step_ms {
                let is_new_gesture = smart_reset
                    && (self
                        .last_event_ms
                        .is_some_and(|ev| now_ms.saturating_sub(ev) >= GESTURE_BREAK_MS)
                        || (self.last_dir != 0 && self.last_dir != dir_sign));

                if is_new_gesture {
                    // Gestur scroll baru terdeteksi -> reset delay langsung.
                    self.last_step_ms = None;
                    self.accum = 0.0;
                } else if now_ms.saturating_sub(prev_step) < delay {
                    // Masih dalam satu guliran panjang yang sama -> perbarui last_event_ms & tahan.
                    self.last_event_ms = Some(now_ms);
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

        let step_delta = (f32::from(raw_delta) / WHEEL_DELTA_PER_NOTCH) * dir * sens;

        if (self.accum > 0.0 && step_delta < 0.0) || (self.accum < 0.0 && step_delta > 0.0) {
            self.accum = 0.0;
        }
        self.accum = (self.accum + step_delta).clamp(-1000.0, 1000.0);
        self.last_event_ms = Some(now_ms);
        self.last_dir = dir_sign;

        let raw_steps = self.accum.trunc() as i32;
        if raw_steps == 0 {
            return false;
        }

        let steps = if delay > 0 {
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

        assert!(st.apply_scroll(120, &slots, 1.0, false, 0, true, 100));
        assert_eq!(st.active_slot(), Some(3));
        assert!(st.apply_scroll(120, &slots, 1.0, false, 0, true, 110));
        assert_eq!(st.active_slot(), Some(2));
        assert!(st.apply_scroll(120, &slots, 1.0, false, 0, true, 120));
        assert_eq!(st.active_slot(), Some(1));

        assert!(st.apply_scroll(-120, &slots, 1.0, false, 0, true, 130));
        assert_eq!(st.active_slot(), Some(2));
        assert!(st.apply_scroll(-120, &slots, 1.0, false, 0, true, 140));
        assert_eq!(st.active_slot(), Some(3));
        assert!(st.apply_scroll(-120, &slots, 1.0, false, 0, true, 150));
        assert_eq!(st.active_slot(), Some(1));
    }

    #[test]
    fn nine_slot_infinite_wrap_both_directions() {
        let slots = [1, 2, 3, 4, 5, 6, 7, 8, 9];
        let mut st = WheelConnectState::new();
        st.ensure_valid(&slots);

        let mut seq_down = vec![st.active_slot().unwrap()];
        for i in 0..10 {
            st.apply_scroll(-120, &slots, 1.0, false, 0, true, i * 10);
            seq_down.push(st.active_slot().unwrap());
        }
        assert_eq!(seq_down, vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 1, 2]);

        st.reset(&slots);
        let mut seq_up = vec![st.active_slot().unwrap()];
        for i in 0..11 {
            st.apply_scroll(120, &slots, 1.0, false, 0, true, i * 10);
            seq_up.push(st.active_slot().unwrap());
        }
        assert_eq!(seq_up, vec![1, 9, 8, 7, 6, 5, 4, 3, 2, 1, 9, 8]);
    }

    #[test]
    fn sensitivity_syncs_notch_rate_and_direction_reversal() {
        let slots = [1, 2, 3];
        let mut st = WheelConnectState::new();
        st.ensure_valid(&slots);

        assert!(!st.apply_scroll(-120, &slots, 0.5, false, 0, true, 10));
        assert_eq!(st.active_slot(), Some(1));
        assert!(st.apply_scroll(-120, &slots, 0.5, false, 0, true, 20));
        assert_eq!(st.active_slot(), Some(2));

        assert!(!st.apply_scroll(-120, &slots, 0.5, false, 0, true, 30));
        assert!(!st.apply_scroll(120, &slots, 0.5, false, 0, true, 40));
        assert!(st.apply_scroll(120, &slots, 0.5, false, 0, true, 50));
        assert_eq!(st.active_slot(), Some(1));

        assert!(st.apply_scroll(-120, &slots, 2.0, false, 0, true, 60));
        assert_eq!(st.active_slot(), Some(3));
    }

    #[test]
    fn continuous_long_scroll_obeys_delay_but_separate_flicks_reset_immediately() {
        let slots = [1, 2, 3];
        let mut st = WheelConnectState::new();
        st.ensure_valid(&slots);

        // 1. "scrolllllllllll": 20 notch berturut-turut tiap 20ms (total 400ms) dengan delay 1000ms.
        //    Harus tetap dihitung 1 langkah saja (1 -> 3).
        assert!(st.apply_scroll(120, &slots, 1.0, false, 1000, true, 1_000));
        assert_eq!(st.active_slot(), Some(3));
        for i in 1..20 {
            assert!(
                !st.apply_scroll(120, &slots, 1.0, false, 1000, true, 1_000 + i * 20),
                "guliran terus-menerus tidak boleh memicu langkah tambahan sebelum delay selesai"
            );
        }
        assert_eq!(st.active_slot(), Some(3));

        // 2. "scrollll [jeda 110ms] scrollll": meski delay 1000ms belum habis (baru 490ms sejak step 1),
        //    jeda 110ms sejak event terakhir (1380 -> 1490) memicu auto-reset delay dan langsung pindah (3 -> 2)!
        assert!(st.apply_scroll(120, &slots, 1.0, false, 1000, true, 1_490));
        assert_eq!(st.active_slot(), Some(2));
        // Lanjutan notch dari flick ke-2 (20ms kemudian) kembali ditahan.
        assert!(!st.apply_scroll(120, &slots, 1.0, false, 1000, true, 1_510));
        assert_eq!(st.active_slot(), Some(2));

        // 3. Balik arah scroll ke bawah segera (30ms kemudian) -> juga langsung reset delay (2 -> 3)!
        assert!(st.apply_scroll(-120, &slots, 1.0, false, 1000, true, 1_540));
        assert_eq!(st.active_slot(), Some(3));
    }

    #[test]
    fn strict_delay_when_smart_reset_disabled() {
        let slots = [1, 2, 3];
        let mut st = WheelConnectState::new();
        st.ensure_valid(&slots);

        assert!(st.apply_scroll(120, &slots, 1.0, false, 500, false, 1_000));
        assert_eq!(st.active_slot(), Some(3));
        // Jeda 200ms pun tetap ditahan bila smart_reset = false.
        assert!(!st.apply_scroll(120, &slots, 1.0, false, 500, false, 1_200));
        assert!(!st.apply_scroll(-120, &slots, 1.0, false, 500, false, 1_499));
        // Baru boleh setelah >= 500ms.
        assert!(st.apply_scroll(120, &slots, 1.0, false, 500, false, 1_500));
        assert_eq!(st.active_slot(), Some(2));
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

        st.apply_scroll(i16::MAX, &slots, f32::NAN, false, 500, true, 100);
        st.apply_scroll(i16::MIN, &slots, 5.0, true, 500, true, 700);
        assert!(slots.contains(&st.active_slot().unwrap()));
    }
}
