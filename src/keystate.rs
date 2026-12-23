//! Status tombol yang sedang ditekan. Logika murni (tanpa Win32) agar bisa diuji.

use crate::keys::KeyId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PressedKey {
    pub key: KeyId,
    /// Virtual-key untuk verifikasi GetAsyncKeyState (0 = tidak dipakai).
    pub vks: [u16; 2],
    pub since_ms: u64,
}

#[derive(Debug, Default)]
pub struct KeyTracker {
    pressed: Vec<PressedKey>,
}

impl KeyTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Mengembalikan `true` hanya bila tombol baru ditekan.
    /// Auto-repeat (key down berulang tanpa key up) mengembalikan `false`
    /// sehingga tidak memicu render/animasi ulang.
    pub fn press(&mut self, key: KeyId, vks: [u16; 2], now_ms: u64) -> bool {
        if self.is_pressed(key) {
            return false;
        }
        self.pressed.push(PressedKey {
            key,
            vks,
            since_ms: now_ms,
        });
        true
    }

    pub fn release(&mut self, key: KeyId) -> bool {
        let before = self.pressed.len();
        self.pressed.retain(|p| p.key != key);
        self.pressed.len() != before
    }

    pub fn is_pressed(&self, key: KeyId) -> bool {
        self.pressed.iter().any(|p| p.key == key)
    }

    pub fn any(&self) -> bool {
        !self.pressed.is_empty()
    }

    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.pressed.len()
    }

    /// Melepas semua tombol (lock screen, sleep, ganti desktop). `true` bila ada perubahan.
    pub fn clear(&mut self) -> bool {
        let had = !self.pressed.is_empty();
        self.pressed.clear();
        had
    }

    /// Mencocokkan status dengan keadaan fisik keyboard. Tombol yang tidak lagi
    /// ditekan menurut `is_down` dilepas. Tombol yang baru ditekan (< `grace_ms`)
    /// dilewati untuk menghindari balapan dengan pembaruan async key state.
    pub fn reconcile<F: FnMut(u16) -> bool>(
        &mut self,
        now_ms: u64,
        grace_ms: u64,
        mut is_down: F,
    ) -> bool {
        let before = self.pressed.len();
        self.pressed.retain(|p| {
            if now_ms.saturating_sub(p.since_ms) < grace_ms {
                return true;
            }
            p.vks.iter().any(|&vk| vk != 0 && is_down(vk))
        });
        self.pressed.len() != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VW: [u16; 2] = [0x57, 0];
    const VA: [u16; 2] = [0x41, 0];
    const VS: [u16; 2] = [0x53, 0];
    const VD: [u16; 2] = [0x44, 0];

    #[test]
    fn press_release_basic() {
        let mut t = KeyTracker::new();
        assert!(t.press(KeyId::W, VW, 0));
        assert!(t.is_pressed(KeyId::W));
        assert!(t.release(KeyId::W));
        assert!(!t.is_pressed(KeyId::W));
        assert!(!t.release(KeyId::W), "release kedua tidak mengubah apa pun");
    }

    #[test]
    fn auto_repeat_is_ignored() {
        let mut t = KeyTracker::new();
        assert!(t.press(KeyId::W, VW, 0));
        for i in 1..50 {
            assert!(!t.press(KeyId::W, VW, i * 33), "repeat tidak boleh memicu ulang");
        }
        assert_eq!(t.count(), 1);
    }

    #[test]
    fn wasd_simultaneously() {
        let mut t = KeyTracker::new();
        assert!(t.press(KeyId::W, VW, 0));
        assert!(t.press(KeyId::A, VA, 1));
        assert!(t.press(KeyId::S, VS, 2));
        assert!(t.press(KeyId::D, VD, 3));
        assert_eq!(t.count(), 4);
        assert!(t.release(KeyId::A));
        assert!(t.is_pressed(KeyId::W) && t.is_pressed(KeyId::S) && t.is_pressed(KeyId::D));
        assert!(!t.is_pressed(KeyId::A));
    }

    #[test]
    fn reconcile_releases_stuck_keys() {
        let mut t = KeyTracker::new();
        t.press(KeyId::W, VW, 0);
        t.press(KeyId::D, VD, 0);
        // Hanya D yang masih ditekan secara fisik (key up W hilang saat alt-tab).
        let changed = t.reconcile(500, 60, |vk| vk == 0x44);
        assert!(changed);
        assert!(!t.is_pressed(KeyId::W));
        assert!(t.is_pressed(KeyId::D));
        // Tidak ada perubahan bila status sudah cocok.
        assert!(!t.reconcile(600, 60, |vk| vk == 0x44));
    }

    #[test]
    fn reconcile_respects_grace_period() {
        let mut t = KeyTracker::new();
        t.press(KeyId::W, VW, 1000);
        assert!(!t.reconcile(1020, 60, |_| false), "masih dalam masa tenggang");
        assert!(t.reconcile(1100, 60, |_| false));
        assert!(!t.any());
    }

    #[test]
    fn reconcile_uses_any_candidate_vk() {
        let mut t = KeyTracker::new();
        t.press(KeyId(0x4F), [0x61, 0x23], 0); // Num1: VK_NUMPAD1 atau VK_END
        assert!(!t.reconcile(1000, 60, |vk| vk == 0x23));
        assert!(t.is_pressed(KeyId(0x4F)));
    }

    #[test]
    fn unknown_vk_is_released_to_avoid_stuck() {
        let mut t = KeyTracker::new();
        t.press(KeyId::W, [0, 0], 0);
        assert!(t.reconcile(1000, 60, |_| true));
        assert!(!t.any());
    }

    #[test]
    fn clear_resets_everything() {
        let mut t = KeyTracker::new();
        assert!(!t.clear());
        t.press(KeyId::W, VW, 0);
        t.press(KeyId::SPACE, [0x20, 0], 0);
        assert!(t.clear());
        assert!(!t.any());
    }
}
