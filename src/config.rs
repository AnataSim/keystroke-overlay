//! Model konfigurasi + baca/tulis atomik dengan backup.
//!
//! File: %AppData%\KeystrokeOverlay\config.json
//!   - ditulis ke config.json.tmp, di-flush ke disk, lalu di-rename (replace atomik)
//!   - versi lama yang valid disalin dulu ke config.json.bak (juga via tmp + rename)
//!   - bila config.json rusak: disalin ke config.json.corrupt, lalu pakai .bak, lalu default

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::keys::KeyId;
use crate::security::{self, CryptoSuite, EncryptedEnvelope, CONFIG_AAD, PROFILES_AAD};
use crate::wheel::{
    DEFAULT_SCROLL_SENS, MAX_SCROLL_DELAY_MS, MAX_SCROLL_SENS, MAX_WHEEL_SLOT, MIN_SCROLL_SENS,
    MIN_WHEEL_SLOT,
};

pub const CONFIG_VERSION: u32 = 1;
pub const MIN_KEY_SIZE: f32 = 16.0;
pub const MAX_KEY_SIZE: f32 = 320.0;
pub const MAX_KEY_WIDTH: f32 = 1200.0;
pub const MAX_GAP: f32 = 64.0;
pub const MIN_OPACITY: f32 = 0.1;
pub const DEFAULT_KEY_SIZE: f32 = 56.0;
pub const DEFAULT_GAP: f32 = 6.0;
pub const DEFAULT_OPACITY: f32 = 0.9;
pub const MAX_CUSTOM_KEYS: usize = 64;
pub const MAX_LABEL_CHARS: usize = 16;
pub const MAX_CONFIG_BYTES: u64 = 1024 * 1024;

pub const MIN_MOUSEPAD_SIZE: f32 = 48.0;
pub const MAX_MOUSEPAD_SIZE: f32 = 400.0;
pub const DEFAULT_MOUSEPAD_SIZE: f32 = 120.0;
pub const MIN_MOUSEPAD_SENS: f32 = 0.05;
pub const MAX_MOUSEPAD_SENS: f32 = 4.0;
pub const DEFAULT_MOUSEPAD_SENS: f32 = 1.0;
pub const MAX_PROFILES: usize = 12;

const POS_LIMIT: i32 = 100_000;

/// Menunjuk item yang bisa dipindah/diubah ukurannya: grup WASD, tombol tambahan, atau kotak sensor mouse.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ItemRef {
    Wasd,
    Custom(usize),
    MousePad,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyVisual {
    pub label: String,
    /// Filename inside the AppData images directory (never a full path).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_normal: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_normal_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_pressed: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_pressed_sha256: Option<String>,
}

impl KeyVisual {
    pub fn labeled(label: &str) -> Self {
        Self {
            label: label.to_string(),
            ..Self::default()
        }
    }
    pub fn has_image(&self) -> bool {
        self.image_normal.is_some() || self.image_pressed.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WasdGroup {
    /// Kiri-atas grup dalam piksel fisik layar virtual. `None` = posisi default.
    pub pos: Option<[i32; 2]>,
    /// Sisi satu tombol dalam DIP (96 DPI); dikali skala DPI saat digambar.
    pub key_size: f32,
    pub gap: f32,
    pub opacity: f32,
    pub w: KeyVisual,
    pub a: KeyVisual,
    pub s: KeyVisual,
    pub d: KeyVisual,
}

impl Default for WasdGroup {
    fn default() -> Self {
        Self {
            pos: None,
            key_size: DEFAULT_KEY_SIZE,
            gap: DEFAULT_GAP,
            opacity: DEFAULT_OPACITY,
            w: KeyVisual::labeled("W"),
            a: KeyVisual::labeled("A"),
            s: KeyVisual::labeled("S"),
            d: KeyVisual::labeled("D"),
        }
    }
}

impl WasdGroup {
    pub fn visual(&self, key: KeyId) -> Option<&KeyVisual> {
        match key {
            KeyId::W => Some(&self.w),
            KeyId::A => Some(&self.a),
            KeyId::S => Some(&self.s),
            KeyId::D => Some(&self.d),
            _ => None,
        }
    }
    pub fn visual_mut(&mut self, key: KeyId) -> Option<&mut KeyVisual> {
        match key {
            KeyId::W => Some(&mut self.w),
            KeyId::A => Some(&mut self.a),
            KeyId::S => Some(&mut self.s),
            KeyId::D => Some(&mut self.d),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomKey {
    pub code: KeyId,
    pub pos: Option<[i32; 2]>,
    pub width: f32,
    pub height: f32,
    pub opacity: f32,
    /// Visual Scroll Wheel Connect slot (1..=9), or `None` if not connected.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wheel_slot: Option<u8>,
    #[serde(flatten)]
    pub visual: KeyVisual,
}

impl Default for CustomKey {
    fn default() -> Self {
        Self {
            code: KeyId(0),
            pos: None,
            width: DEFAULT_KEY_SIZE,
            height: DEFAULT_KEY_SIZE,
            opacity: DEFAULT_OPACITY,
            wheel_slot: None,
            visual: KeyVisual::default(),
        }
    }
}

fn default_true() -> bool {
    true
}

/// Pengaturan Visual Scroll Wheel Connect (VSWC).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WheelConfig {
    /// Sensitivitas scroll (0.1..=5.0). 1.0 = 1 notch per langkah Connect.
    pub sensitivity: f32,
    /// Jeda/cooldown setelah 1 langkah scroll (0..=5000 ms). 0 = tanpa delay.
    pub delay_ms: u32,
    /// Jika `true`, jeda singkat antar gestur scroll (`scrollll ... scrollll`) atau balik arah
    /// otomatis me-reset delay agar langsung pindah; guliran terus-menerus tetap kena delay.
    #[serde(default = "default_true")]
    pub smart_delay_reset: bool,
    /// Jika `true`, membalik arah maju/mundur scroll wheel.
    pub invert: bool,
}

impl Default for WheelConfig {
    fn default() -> Self {
        Self {
            sensitivity: DEFAULT_SCROLL_SENS,
            delay_ms: 0,
            smart_delay_reset: true,
            invert: false,
        }
    }
}

/// Kotak 1:1 untuk memvisualisasikan pergerakan sensor mouse + cursor trail.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MousePadConfig {
    pub enabled: bool,
    pub pos: Option<[i32; 2]>,
    /// Sisi kotak persegi 1:1 dalam DIP.
    pub size: f32,
    pub opacity: f32,
    /// Pengali respons gerakan mouse (0.25..=4.0).
    pub sensitivity: f32,
}

impl Default for MousePadConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            pos: None,
            size: DEFAULT_MOUSEPAD_SIZE,
            opacity: DEFAULT_OPACITY,
            sensitivity: DEFAULT_MOUSEPAD_SENS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub version: u32,
    pub wasd: WasdGroup,
    pub keys: Vec<CustomKey>,
    pub mouse_pad: MousePadConfig,
    pub wheel: WheelConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            wasd: WasdGroup::default(),
            keys: Vec::new(),
            mouse_pad: MousePadConfig::default(),
            wheel: WheelConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddKeyError {
    Invalid,
    Wasd,
    Duplicate,
    TooMany,
}

impl AddKeyError {
    pub fn message(self) -> &'static str {
        match self {
            AddKeyError::Invalid => "Tombol tidak dikenali",
            AddKeyError::Wasd => "W/A/S/D sudah ada di grup WASD",
            AddKeyError::Duplicate => "Tombol itu sudah ada di overlay",
            AddKeyError::TooMany => "Jumlah tombol sudah maksimal",
        }
    }
}

fn clamp_f(v: f32, min: f32, max: f32, default: f32) -> f32 {
    if v.is_finite() {
        v.clamp(min, max)
    } else {
        default
    }
}

fn sanitize_pos(p: [i32; 2]) -> [i32; 2] {
    [p[0].clamp(-POS_LIMIT, POS_LIMIT), p[1].clamp(-POS_LIMIT, POS_LIMIT)]
}

/// Nama file gambar hanya boleh nama sederhana di folder images
/// (mencegah config menunjuk ke path lain di disk).
pub fn is_valid_image_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && !name.starts_with('.')
        && !name.contains("..")
        && name.to_ascii_lowercase().ends_with(".png")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
}

fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn sanitize_visual(v: &mut KeyVisual) {
    v.label = v
        .label
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_LABEL_CHARS)
        .collect();
    if v.image_normal.as_deref().is_some_and(|n| !is_valid_image_name(n)) {
        v.image_normal = None;
        v.image_normal_sha256 = None;
    }
    if v.image_normal_sha256.as_deref().is_some_and(|h| !is_valid_sha256_hex(h)) {
        v.image_normal_sha256 = None;
    }
    if v.image_pressed.as_deref().is_some_and(|n| !is_valid_image_name(n)) {
        v.image_pressed = None;
        v.image_pressed_sha256 = None;
    }
    if v.image_pressed_sha256.as_deref().is_some_and(|h| !is_valid_sha256_hex(h)) {
        v.image_pressed_sha256 = None;
    }
}

impl Config {
    /// Memperbaiki semua nilai agar berada dalam batas aman.
    pub fn sanitize(&mut self) {
        self.version = CONFIG_VERSION;
        let g = &mut self.wasd;
        g.key_size = clamp_f(g.key_size, MIN_KEY_SIZE, MAX_KEY_SIZE, DEFAULT_KEY_SIZE);
        g.gap = clamp_f(g.gap, 0.0, MAX_GAP, DEFAULT_GAP);
        g.opacity = clamp_f(g.opacity, MIN_OPACITY, 1.0, DEFAULT_OPACITY);
        g.pos = g.pos.map(sanitize_pos);
        for (vis, def) in [
            (&mut g.w, "W"),
            (&mut g.a, "A"),
            (&mut g.s, "S"),
            (&mut g.d, "D"),
        ] {
            sanitize_visual(vis);
            if vis.label.is_empty() {
                vis.label = def.to_string();
            }
        }

        let mut seen = HashSet::new();
        self.keys
            .retain(|k| k.code.is_valid() && !k.code.is_wasd() && seen.insert(k.code));
        self.keys.truncate(MAX_CUSTOM_KEYS);
        let mut seen_wheel = HashSet::new();
        for k in &mut self.keys {
            k.height = clamp_f(k.height, MIN_KEY_SIZE, MAX_KEY_SIZE, DEFAULT_KEY_SIZE);
            k.width = clamp_f(k.width, MIN_KEY_SIZE, MAX_KEY_WIDTH, k.height);
            k.opacity = clamp_f(k.opacity, MIN_OPACITY, 1.0, DEFAULT_OPACITY);
            k.pos = k.pos.map(sanitize_pos);
            if let Some(s) = k.wheel_slot {
                if !(MIN_WHEEL_SLOT..=MAX_WHEEL_SLOT).contains(&s) || !seen_wheel.insert(s) {
                    k.wheel_slot = None;
                }
            }
            sanitize_visual(&mut k.visual);
        }

        let mp = &mut self.mouse_pad;
        mp.size = clamp_f(mp.size, MIN_MOUSEPAD_SIZE, MAX_MOUSEPAD_SIZE, DEFAULT_MOUSEPAD_SIZE);
        mp.opacity = clamp_f(mp.opacity, MIN_OPACITY, 1.0, DEFAULT_OPACITY);
        mp.sensitivity = clamp_f(
            mp.sensitivity,
            MIN_MOUSEPAD_SENS,
            MAX_MOUSEPAD_SENS,
            DEFAULT_MOUSEPAD_SENS,
        );
        mp.pos = mp.pos.map(sanitize_pos);

        self.wheel.sensitivity = clamp_f(
            self.wheel.sensitivity,
            MIN_SCROLL_SENS,
            MAX_SCROLL_SENS,
            DEFAULT_SCROLL_SENS,
        );
        self.wheel.delay_ms = self.wheel.delay_ms.min(MAX_SCROLL_DELAY_MS);
    }

    pub fn contains_key(&self, key: KeyId) -> bool {
        key.is_wasd() || self.keys.iter().any(|k| k.code == key)
    }

    pub fn can_add(&self, key: KeyId) -> Result<(), AddKeyError> {
        if !key.is_valid() {
            return Err(AddKeyError::Invalid);
        }
        if key.is_wasd() {
            return Err(AddKeyError::Wasd);
        }
        if self.keys.iter().any(|k| k.code == key) {
            return Err(AddKeyError::Duplicate);
        }
        if self.keys.len() >= MAX_CUSTOM_KEYS {
            return Err(AddKeyError::TooMany);
        }
        Ok(())
    }

    pub fn add_key(
        &mut self,
        key: KeyId,
        label: &str,
        width: f32,
        height: f32,
    ) -> Result<usize, AddKeyError> {
        self.can_add(key)?;
        let height = clamp_f(height, MIN_KEY_SIZE, MAX_KEY_SIZE, DEFAULT_KEY_SIZE);
        let mut k = CustomKey {
            code: key,
            pos: None,
            width: clamp_f(width, MIN_KEY_SIZE, MAX_KEY_WIDTH, height),
            height,
            opacity: self.wasd.opacity,
            wheel_slot: None,
            visual: KeyVisual::labeled(label),
        };
        sanitize_visual(&mut k.visual);
        self.keys.push(k);
        Ok(self.keys.len() - 1)
    }

    pub fn remove_key(&mut self, idx: usize) -> Option<CustomKey> {
        if idx < self.keys.len() {
            Some(self.keys.remove(idx))
        } else {
            None
        }
    }

    pub fn visual(&self, item: ItemRef, key: KeyId) -> Option<&KeyVisual> {
        match item {
            ItemRef::Wasd => self.wasd.visual(key),
            ItemRef::Custom(i) => self.keys.get(i).map(|k| &k.visual),
            ItemRef::MousePad => None,
        }
    }

    pub fn visual_mut(&mut self, item: ItemRef, key: KeyId) -> Option<&mut KeyVisual> {
        match item {
            ItemRef::Wasd => self.wasd.visual_mut(key),
            ItemRef::Custom(i) => self.keys.get_mut(i).map(|k| &mut k.visual),
            ItemRef::MousePad => None,
        }
    }

    pub fn item_exists(&self, item: ItemRef) -> bool {
        match item {
            ItemRef::Wasd => true,
            ItemRef::Custom(i) => i < self.keys.len(),
            ItemRef::MousePad => self.mouse_pad.enabled,
        }
    }

    pub fn item_opacity(&self, item: ItemRef) -> f32 {
        match item {
            ItemRef::Wasd => self.wasd.opacity,
            ItemRef::Custom(i) => self.keys.get(i).map_or(DEFAULT_OPACITY, |k| k.opacity),
            ItemRef::MousePad => self.mouse_pad.opacity,
        }
    }

    pub fn set_item_opacity(&mut self, item: ItemRef, op: f32) {
        let op = clamp_f(op, MIN_OPACITY, 1.0, DEFAULT_OPACITY);
        match item {
            ItemRef::Wasd => self.wasd.opacity = op,
            ItemRef::Custom(i) => {
                if let Some(k) = self.keys.get_mut(i) {
                    k.opacity = op;
                }
            }
            ItemRef::MousePad => self.mouse_pad.opacity = op,
        }
    }

    pub fn item_pos(&self, item: ItemRef) -> Option<[i32; 2]> {
        match item {
            ItemRef::Wasd => self.wasd.pos,
            ItemRef::Custom(i) => self.keys.get(i).and_then(|k| k.pos),
            ItemRef::MousePad => self.mouse_pad.pos,
        }
    }

    pub fn set_item_pos(&mut self, item: ItemRef, pos: [i32; 2]) {
        let pos = sanitize_pos(pos);
        match item {
            ItemRef::Wasd => self.wasd.pos = Some(pos),
            ItemRef::Custom(i) => {
                if let Some(k) = self.keys.get_mut(i) {
                    k.pos = Some(pos);
                }
            }
            ItemRef::MousePad => self.mouse_pad.pos = Some(pos),
        }
    }

    /// Mengalikan ukuran item (Perbesar/Perkecil).
    pub fn scale_item(&mut self, item: ItemRef, factor: f32) {
        match item {
            ItemRef::Wasd => {
                self.wasd.key_size = clamp_f(
                    self.wasd.key_size * factor,
                    MIN_KEY_SIZE,
                    MAX_KEY_SIZE,
                    DEFAULT_KEY_SIZE,
                );
            }
            ItemRef::Custom(i) => {
                if let Some(k) = self.keys.get_mut(i) {
                    let ratio = k.width / k.height.max(1.0);
                    k.height =
                        clamp_f(k.height * factor, MIN_KEY_SIZE, MAX_KEY_SIZE, DEFAULT_KEY_SIZE);
                    k.width = clamp_f(k.height * ratio, MIN_KEY_SIZE, MAX_KEY_WIDTH, k.height);
                }
            }
            ItemRef::MousePad => {
                self.mouse_pad.size = clamp_f(
                    self.mouse_pad.size * factor,
                    MIN_MOUSEPAD_SIZE,
                    MAX_MOUSEPAD_SIZE,
                    DEFAULT_MOUSEPAD_SIZE,
                );
            }
        }
    }

    /// Mengatur tinggi tombol (preset ukuran); lebar tombol tambahan mengikuti rasio lama.
    pub fn set_item_height(&mut self, item: ItemRef, h: f32) {
        match item {
            ItemRef::Wasd => {
                self.wasd.key_size = clamp_f(h, MIN_KEY_SIZE, MAX_KEY_SIZE, DEFAULT_KEY_SIZE);
            }
            ItemRef::Custom(i) => {
                let h = clamp_f(h, MIN_KEY_SIZE, MAX_KEY_SIZE, DEFAULT_KEY_SIZE);
                if let Some(k) = self.keys.get_mut(i) {
                    let ratio = k.width / k.height.max(1.0);
                    k.height = h;
                    k.width = clamp_f(h * ratio, MIN_KEY_SIZE, MAX_KEY_WIDTH, h);
                }
            }
            ItemRef::MousePad => {
                self.mouse_pad.size =
                    clamp_f(h, MIN_MOUSEPAD_SIZE, MAX_MOUSEPAD_SIZE, DEFAULT_MOUSEPAD_SIZE);
            }
        }
    }

    /// Mengatur lebar dan tinggi item secara langsung (dalam DIP), dipakai untuk resize drag & samakan ukuran.
    pub fn set_item_wh(&mut self, item: ItemRef, w: f32, h: f32) {
        match item {
            ItemRef::Wasd => {
                // Grup WASD selalu proporsional: 3*u + 2*gap lebar, 2*u + gap tinggi.
                let u_from_w = (w - 2.0 * self.wasd.gap) / 3.0;
                let u_from_h = (h - self.wasd.gap) / 2.0;
                let u = u_from_w.max(u_from_h);
                self.wasd.key_size = clamp_f(u, MIN_KEY_SIZE, MAX_KEY_SIZE, DEFAULT_KEY_SIZE);
            }
            ItemRef::Custom(i) => {
                if let Some(k) = self.keys.get_mut(i) {
                    k.height = clamp_f(h, MIN_KEY_SIZE, MAX_KEY_SIZE, DEFAULT_KEY_SIZE);
                    k.width = clamp_f(w, MIN_KEY_SIZE, MAX_KEY_WIDTH, k.height);
                }
            }
            ItemRef::MousePad => {
                // Kotak sensor mouse selalu 1:1.
                let side = w.max(h);
                self.mouse_pad.size =
                    clamp_f(side, MIN_MOUSEPAD_SIZE, MAX_MOUSEPAD_SIZE, DEFAULT_MOUSEPAD_SIZE);
            }
        }
    }

    pub fn adjust_custom_wh(&mut self, idx: usize, dw_factor: f32, dh_factor: f32) {
        if let Some(k) = self.keys.get_mut(idx) {
            k.width = clamp_f(k.width * dw_factor, MIN_KEY_SIZE, MAX_KEY_WIDTH, k.width);
            k.height = clamp_f(k.height * dh_factor, MIN_KEY_SIZE, MAX_KEY_SIZE, k.height);
        }
    }

    /// Menyamakan tinggi semua tombol tambahan ke `h` (rasio lebar masing-masing tetap).
    pub fn match_all_custom_height(&mut self, h: f32) {
        let h = clamp_f(h, MIN_KEY_SIZE, MAX_KEY_SIZE, DEFAULT_KEY_SIZE);
        for k in &mut self.keys {
            let ratio = k.width / k.height.max(1.0);
            k.height = h;
            k.width = clamp_f(h * ratio, MIN_KEY_SIZE, MAX_KEY_WIDTH, h);
        }
    }

    /// Menyamakan lebar DAN tinggi semua tombol tambahan ke `(w, h)`.
    pub fn match_all_custom_wh(&mut self, w: f32, h: f32) {
        let h = clamp_f(h, MIN_KEY_SIZE, MAX_KEY_SIZE, DEFAULT_KEY_SIZE);
        let w = clamp_f(w, MIN_KEY_SIZE, MAX_KEY_WIDTH, h);
        for k in &mut self.keys {
            k.width = w;
            k.height = h;
        }
    }

    pub fn set_width_factor(&mut self, idx: usize, factor: f32) {
        if let Some(k) = self.keys.get_mut(idx) {
            k.width = clamp_f(k.height * factor, MIN_KEY_SIZE, MAX_KEY_WIDTH, k.height);
        }
    }

    pub fn set_mousepad_sensitivity(&mut self, sens: f32) {
        self.mouse_pad.sensitivity =
            clamp_f(sens, MIN_MOUSEPAD_SENS, MAX_MOUSEPAD_SENS, DEFAULT_MOUSEPAD_SENS);
    }

    // --- Visual Scroll Wheel Connect (VSWC) helpers ---

    pub fn has_wheel_connect(&self) -> bool {
        self.keys.iter().any(|k| k.wheel_slot.is_some())
    }

    pub fn wheel_slots_sorted(&self) -> Vec<u8> {
        let mut slots: Vec<u8> = self.keys.iter().filter_map(|k| k.wheel_slot).collect();
        slots.sort_unstable();
        slots.dedup();
        slots
    }

    pub fn key_for_wheel_slot(&self, slot: u8) -> Option<KeyId> {
        self.keys
            .iter()
            .find(|k| k.wheel_slot == Some(slot))
            .map(|k| k.code)
    }

    pub fn wheel_slot_for_key(&self, key: KeyId) -> Option<u8> {
        self.keys
            .iter()
            .find(|k| k.code == key)
            .and_then(|k| k.wheel_slot)
    }

    pub fn wheel_slot_owner(&self, slot: u8) -> Option<(usize, &str)> {
        self.keys
            .iter()
            .enumerate()
            .find(|(_, k)| k.wheel_slot == Some(slot))
            .map(|(i, k)| (i, k.visual.label.as_str()))
    }

    /// Menetapkan slot Connect (1..=9) pada tombol tambahan `idx`.
    /// Otomatis melepas slot tersebut dari tombol lain agar nomor Connect tetap unik.
    pub fn set_wheel_slot(&mut self, idx: usize, slot: Option<u8>) {
        if idx >= self.keys.len() {
            return;
        }
        let valid_slot = slot.filter(|s| (MIN_WHEEL_SLOT..=MAX_WHEEL_SLOT).contains(s));
        if let Some(s) = valid_slot {
            for k in &mut self.keys {
                if k.wheel_slot == Some(s) {
                    k.wheel_slot = None;
                }
            }
        }
        self.keys[idx].wheel_slot = valid_slot;
    }

    pub fn clear_all_wheel_slots(&mut self) {
        for k in &mut self.keys {
            k.wheel_slot = None;
        }
    }

    pub fn set_wheel_sensitivity(&mut self, sens: f32) {
        self.wheel.sensitivity =
            clamp_f(sens, MIN_SCROLL_SENS, MAX_SCROLL_SENS, DEFAULT_SCROLL_SENS);
    }

    pub fn set_wheel_delay_ms(&mut self, delay_ms: u32) {
        self.wheel.delay_ms = delay_ms.min(MAX_SCROLL_DELAY_MS);
    }

    pub fn item_height(&self, item: ItemRef) -> f32 {
        match item {
            ItemRef::Wasd => self.wasd.key_size,
            ItemRef::Custom(i) => self.keys.get(i).map_or(DEFAULT_KEY_SIZE, |k| k.height),
            ItemRef::MousePad => self.mouse_pad.size,
        }
    }

    pub fn width_factor(&self, idx: usize) -> Option<f32> {
        self.keys.get(idx).map(|k| k.width / k.height.max(1.0))
    }

    pub fn image_in_use(&self, name: &str) -> bool {
        self.all_image_names().iter().any(|n| n == name)
    }

    pub fn all_image_entries(&self) -> Vec<(String, Option<String>)> {
        let g = &self.wasd;
        [&g.w, &g.a, &g.s, &g.d]
            .into_iter()
            .chain(self.keys.iter().map(|k| &k.visual))
            .flat_map(|v| {
                [
                    v.image_normal
                        .as_ref()
                        .map(|n| (n.clone(), v.image_normal_sha256.clone())),
                    v.image_pressed
                        .as_ref()
                        .map(|n| (n.clone(), v.image_pressed_sha256.clone())),
                ]
            })
            .flatten()
            .collect()
    }

    pub fn all_image_names(&self) -> Vec<String> {
        self.all_image_entries()
            .into_iter()
            .map(|(n, _)| n)
            .collect()
    }
}

// ---------------------------------------------------------------------------
// Baca / tulis
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadSource {
    Primary,
    Backup,
    Default,
}

#[derive(Debug)]
pub struct LoadOutcome {
    pub config: Config,
    pub source: LoadSource,
    /// Alasan config utama tidak bisa dipakai (None bila belum pernah ada).
    pub problem: Option<String>,
}

#[derive(Debug)]
enum ReadError {
    Missing,
    Invalid(String),
}

pub fn backup_path(path: &Path) -> PathBuf {
    path.with_extension("json.bak")
}

fn tmp_path(path: &Path) -> PathBuf {
    path.with_extension("json.tmp")
}

fn corrupt_path(path: &Path) -> PathBuf {
    path.with_extension("json.corrupt")
}

fn read_config(path: &Path, crypto: Option<&CryptoSuite>) -> Result<Config, ReadError> {
    if security::is_reparse_point(path) {
        return Err(ReadError::Invalid(
            "config file is a symbolic link or reparse point".into(),
        ));
    }
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(ReadError::Missing),
        Err(e) => return Err(ReadError::Invalid(e.to_string())),
    };
    if meta.len() > MAX_CONFIG_BYTES {
        return Err(ReadError::Invalid(format!(
            "ukuran file {} byte melebihi batas",
            meta.len()
        )));
    }
    let bytes = fs::read(path).map_err(|e| ReadError::Invalid(e.to_string()))?;

    // 1. Jika berbentuk envelope terenkripsi (AES-256-GCM + HMAC-SHA256), WAJIB lolos verifikasi!
    if let Ok(env) = serde_json::from_slice::<EncryptedEnvelope>(&bytes) {
        let suite = crypto.ok_or_else(|| {
            ReadError::Invalid("encrypted config requires cryptographic suite".into())
        })?;
        let plain = suite
            .decrypt_payload(&env, CONFIG_AAD)
            .map_err(ReadError::Invalid)?;
        let mut cfg: Config =
            serde_json::from_slice(&plain).map_err(|e| ReadError::Invalid(e.to_string()))?;
        cfg.sanitize();
        return Ok(cfg);
    }

    // 2. Fallback migrasi sekali pakai untuk config plaintext versi lama (tanpa field "ciphertext").
    if bytes.windows(10).any(|w| w == b"ciphertext") {
        return Err(ReadError::Invalid(
            "corrupted or tampered encrypted envelope".into(),
        ));
    }
    let mut cfg: Config =
        serde_json::from_slice(&bytes).map_err(|e| ReadError::Invalid(e.to_string()))?;
    cfg.sanitize();
    Ok(cfg)
}

pub fn load_secured(path: &Path, crypto: Option<&CryptoSuite>) -> LoadOutcome {
    match read_config(path, crypto) {
        Ok(config) => LoadOutcome {
            config,
            source: LoadSource::Primary,
            problem: None,
        },
        Err(ReadError::Missing) => LoadOutcome {
            config: Config::default(),
            source: LoadSource::Default,
            problem: None,
        },
        Err(ReadError::Invalid(msg)) => {
            log_warn!("config.json rusak atau tidak valid: {msg}");
            if !security::is_reparse_point(path) {
                if let Err(e) = fs::copy(path, corrupt_path(path)) {
                    log_warn!("gagal menyalin config rusak: {e}");
                }
            }
            match read_config(&backup_path(path), crypto) {
                Ok(config) => LoadOutcome {
                    config,
                    source: LoadSource::Backup,
                    problem: Some(msg),
                },
                Err(_) => LoadOutcome {
                    config: Config::default(),
                    source: LoadSource::Default,
                    problem: Some(msg),
                },
            }
        }
    }
}

#[cfg(test)]
pub fn load(path: &Path) -> LoadOutcome {
    load_secured(path, None)
}

fn write_synced(path: &Path, data: &[u8]) -> io::Result<()> {
    if security::is_reparse_point(path) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "refusing to write through a symbolic link or reparse point",
        ));
    }
    let mut f = File::create(path)?;
    f.write_all(data)?;
    f.sync_all()
}

/// Menulis config secara atomik dengan AES-256-GCM + HMAC-SHA256 (jika `crypto` tersedia).
pub fn save_secured(path: &Path, cfg: &Config, crypto: Option<&CryptoSuite>) -> io::Result<()> {
    if security::is_reparse_point(path) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "refusing to overwrite symbolic link config",
        ));
    }
    let plain = serde_json::to_vec_pretty(cfg).map_err(io::Error::other)?;
    let data = if let Some(suite) = crypto {
        let env = suite
            .encrypt_payload(&plain, CONFIG_AAD)
            .map_err(io::Error::other)?;
        serde_json::to_vec_pretty(&env).map_err(io::Error::other)?
    } else {
        plain
    };
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }

    let tmp = tmp_path(path);
    if let Err(e) = write_synced(&tmp, &data) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }

    if read_config(path, crypto).is_ok() {
        let bak = backup_path(path);
        let bak_tmp = bak.with_extension("bak.tmp");
        let result = if security::is_reparse_point(&bak) || security::is_reparse_point(&bak_tmp) {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "backup path is a reparse point",
            ))
        } else {
            fs::copy(path, &bak_tmp).and_then(|_| fs::rename(&bak_tmp, &bak))
        };
        if let Err(e) = result {
            let _ = fs::remove_file(&bak_tmp);
            log_warn!("gagal membuat backup config: {e}");
        }
    }

    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

#[cfg(test)]
pub fn save(path: &Path, cfg: &Config) -> io::Result<()> {
    save_secured(path, cfg, None)
}

// ---------------------------------------------------------------------------
// Multi-Config Profiles (Config 1, Config 2, ...) disimpan lokal di AppData
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProfileIndex {
    pub active: u32,
    pub slots: Vec<u32>,
}

impl Default for ProfileIndex {
    fn default() -> Self {
        Self {
            active: 1,
            slots: vec![1],
        }
    }
}

impl ProfileIndex {
    pub fn sanitize(&mut self) {
        self.slots.retain(|&s| (1..=99).contains(&s));
        if !self.slots.contains(&1) {
            self.slots.push(1);
        }
        self.slots.sort_unstable();
        self.slots.dedup();
        self.slots.truncate(MAX_PROFILES);
        if !self.slots.contains(&self.active) {
            self.active = self.slots[0];
        }
    }

    /// Menambahkan nomor slot baru terkecil yang belum dipakai (mis. 2, 3, ...).
    pub fn create_next(&mut self) -> Option<u32> {
        if self.slots.len() >= MAX_PROFILES {
            return None;
        }
        let next = (1u32..=99).find(|s| !self.slots.contains(s))?;
        self.slots.push(next);
        self.slots.sort_unstable();
        self.active = next;
        Some(next)
    }

    /// Menghapus slot (>= 2); Config 1 tidak bisa dihapus. Mengembalikan `true` jika dihapus.
    pub fn remove_slot(&mut self, slot: u32) -> bool {
        if slot <= 1 || self.slots.len() <= 1 {
            return false;
        }
        let before = self.slots.len();
        self.slots.retain(|&s| s != slot);
        if self.slots.len() == before {
            return false;
        }
        if self.active == slot {
            self.active = self.slots[0];
        }
        true
    }
}

pub fn load_profile_index(path: &Path, crypto: Option<&CryptoSuite>) -> ProfileIndex {
    if security::is_reparse_point(path) {
        return ProfileIndex::default();
    }
    let Ok(meta) = fs::metadata(path) else {
        return ProfileIndex::default();
    };
    if meta.len() > 64 * 1024 {
        return ProfileIndex::default();
    }
    let Ok(bytes) = fs::read(path) else {
        return ProfileIndex::default();
    };
    let parsed = if let Ok(env) = serde_json::from_slice::<EncryptedEnvelope>(&bytes) {
        crypto
            .and_then(|s| s.decrypt_payload(&env, PROFILES_AAD).ok())
            .and_then(|plain| serde_json::from_slice::<ProfileIndex>(&plain).ok())
    } else if !bytes.windows(10).any(|w| w == b"ciphertext") {
        serde_json::from_slice::<ProfileIndex>(&bytes).ok()
    } else {
        None
    };
    let mut idx = parsed.unwrap_or_default();
    idx.sanitize();
    idx
}

pub fn save_profile_index(
    path: &Path,
    idx: &ProfileIndex,
    crypto: Option<&CryptoSuite>,
) -> io::Result<()> {
    if security::is_reparse_point(path) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "refusing to write profiles index through reparse point",
        ));
    }
    let plain = serde_json::to_vec_pretty(idx).map_err(io::Error::other)?;
    let data = if let Some(suite) = crypto {
        let env = suite
            .encrypt_payload(&plain, PROFILES_AAD)
            .map_err(io::Error::other)?;
        serde_json::to_vec_pretty(&env).map_err(io::Error::other)?
    } else {
        plain
    };
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    if let Err(e) = write_synced(&tmp, &data) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// Menghapus file config (beserta .bak/.tmp/.corrupt) saat user menghapus Config N (>= 2).
pub fn delete_config_files(path: &Path) {
    for p in [
        path.to_path_buf(),
        backup_path(path),
        tmp_path(path),
        corrupt_path(path),
    ] {
        if !security::is_reparse_point(&p) {
            let _ = fs::remove_file(&p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            static N: AtomicU32 = AtomicU32::new(0);
            let n = N.fetch_add(1, Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!(
                "keystroke-overlay-test-{}-{}-{}",
                std::process::id(),
                tag,
                n
            ));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            TempDir(p)
        }
        fn file(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn sample() -> Config {
        let mut c = Config::default();
        c.wasd.pos = Some([100, 200]);
        c.add_key(KeyId::SPACE, "Space", 224.0, 56.0).unwrap();
        c.add_key(KeyId::LSHIFT, "LShift", 112.0, 56.0).unwrap();
        c.keys[0].pos = Some([400, 300]);
        c
    }

    #[test]
    fn default_roundtrip() {
        let c = Config::default();
        let json = serde_json::to_string(&c).unwrap();
        let back: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(c, back);
    }

    #[test]
    fn missing_file_gives_default_without_problem() {
        let d = TempDir::new("missing");
        let out = load(&d.file("config.json"));
        assert_eq!(out.source, LoadSource::Default);
        assert!(out.problem.is_none());
        assert_eq!(out.config, Config::default());
    }

    #[test]
    fn save_then_load() {
        let d = TempDir::new("roundtrip");
        let p = d.file("config.json");
        let c = sample();
        save(&p, &c).unwrap();
        let out = load(&p);
        assert_eq!(out.source, LoadSource::Primary);
        assert_eq!(out.config, c);
        assert!(!tmp_path(&p).exists(), "file sementara harus hilang");
    }

    #[test]
    fn second_save_creates_backup_of_previous() {
        let d = TempDir::new("backup");
        let p = d.file("config.json");
        let first = sample();
        save(&p, &first).unwrap();
        assert!(!backup_path(&p).exists(), "belum ada versi lama");
        let mut second = first.clone();
        second.wasd.opacity = 0.5;
        save(&p, &second).unwrap();
        let bak = load(&backup_path(&p));
        assert_eq!(bak.config, first);
        assert_eq!(load(&p).config, second);
    }

    #[test]
    fn corrupt_primary_falls_back_to_backup() {
        let d = TempDir::new("corrupt");
        let p = d.file("config.json");
        let c = sample();
        save(&p, &c).unwrap();
        save(&p, &c).unwrap();
        fs::write(&p, b"{ ini bukan json").unwrap();
        let out = load(&p);
        assert_eq!(out.source, LoadSource::Backup);
        assert!(out.problem.is_some());
        assert_eq!(out.config, c);
        assert!(corrupt_path(&p).exists());
    }

    #[test]
    fn corrupt_primary_and_backup_gives_default() {
        let d = TempDir::new("bothbad");
        let p = d.file("config.json");
        fs::write(&p, b"\x00\x01garbage").unwrap();
        fs::write(backup_path(&p), b"[1,2,3]").unwrap();
        let out = load(&p);
        assert_eq!(out.source, LoadSource::Default);
        assert!(out.problem.is_some());
        assert_eq!(out.config, Config::default());
    }

    #[test]
    fn empty_file_is_treated_as_corrupt() {
        let d = TempDir::new("empty");
        let p = d.file("config.json");
        fs::write(&p, b"").unwrap();
        let out = load(&p);
        assert_eq!(out.source, LoadSource::Default);
        assert!(out.problem.is_some());
    }

    #[test]
    fn saving_over_corrupt_file_keeps_good_backup() {
        let d = TempDir::new("keepbak");
        let p = d.file("config.json");
        let good = sample();
        save(&p, &good).unwrap();
        save(&p, &good).unwrap();
        fs::write(&p, b"rusak").unwrap();
        let mut newer = good.clone();
        newer.wasd.key_size = 80.0;
        save(&p, &newer).unwrap();
        assert_eq!(load(&backup_path(&p)).config, good, "backup tetap versi bagus");
        assert_eq!(load(&p).config, newer);
    }

    #[test]
    fn partial_json_uses_defaults_for_missing_fields() {
        let c: Config = serde_json::from_str(r#"{"wasd":{"key_size":70}}"#).unwrap();
        assert_eq!(c.wasd.key_size, 70.0);
        assert_eq!(c.wasd.opacity, DEFAULT_OPACITY);
        assert_eq!(c.wasd.w.label, "W");
        assert!(c.keys.is_empty());
        assert!(!c.mouse_pad.enabled);
        assert_eq!(c.mouse_pad.size, DEFAULT_MOUSEPAD_SIZE);
    }

    #[test]
    fn sanitize_clamps_and_filters() {
        let json = r#"{
            "wasd": {"key_size": 99999, "gap": -5, "opacity": 0.0, "pos": [999999, -999999],
                     "w": {"label": "", "image_normal": "..\\..\\windows\\evil.png"}},
            "mouse_pad": {"enabled": true, "size": 9999, "opacity": 0.01, "sensitivity": 99},
            "keys": [
                {"code": 57, "width": 5, "height": 56, "opacity": 3},
                {"code": 57, "width": 60, "height": 56},
                {"code": 17},
                {"code": 0},
                {"code": 4660},
                {"code": 61441, "label": "LMB", "width": 64, "height": 56},
                {"code": 2, "label": "Satu-dua-tiga-empat-lima-enam", "image_pressed": "ok_file-1.png"}
            ]
        }"#;
        let mut c: Config = serde_json::from_str(json).unwrap();
        c.sanitize();
        assert_eq!(c.wasd.key_size, MAX_KEY_SIZE);
        assert_eq!(c.wasd.gap, 0.0);
        assert_eq!(c.wasd.opacity, MIN_OPACITY);
        assert_eq!(c.wasd.pos, Some([POS_LIMIT, -POS_LIMIT]));
        assert_eq!(c.wasd.w.label, "W");
        assert_eq!(c.wasd.w.image_normal, None);
        assert_eq!(c.mouse_pad.size, MAX_MOUSEPAD_SIZE);
        assert_eq!(c.mouse_pad.opacity, MIN_OPACITY);
        assert_eq!(c.mouse_pad.sensitivity, MAX_MOUSEPAD_SENS);
        let codes: Vec<u16> = c.keys.iter().map(|k| k.code.0).collect();
        assert_eq!(codes, vec![57, KeyId::MOUSE_LEFT.0, 2]);
        assert_eq!(c.keys[0].width, MIN_KEY_SIZE);
        assert_eq!(c.keys[0].opacity, 1.0);
        assert_eq!(c.keys[2].visual.label.chars().count(), MAX_LABEL_CHARS);
        assert_eq!(c.keys[2].visual.image_pressed.as_deref(), Some("ok_file-1.png"));
    }

    #[test]
    fn non_finite_numbers_fall_back() {
        let mut c = Config::default();
        c.wasd.key_size = f32::NAN;
        c.wasd.opacity = f32::INFINITY;
        c.mouse_pad.sensitivity = f32::NAN;
        c.sanitize();
        assert_eq!(c.wasd.key_size, DEFAULT_KEY_SIZE);
        assert_eq!(c.wasd.opacity, DEFAULT_OPACITY);
        assert_eq!(c.mouse_pad.sensitivity, DEFAULT_MOUSEPAD_SENS);
    }

    #[test]
    fn add_key_rejections_and_mouse_allowed() {
        let mut c = Config::default();
        assert_eq!(c.can_add(KeyId::W), Err(AddKeyError::Wasd));
        assert_eq!(c.can_add(KeyId::D), Err(AddKeyError::Wasd));
        assert_eq!(c.can_add(KeyId(0)), Err(AddKeyError::Invalid));
        assert!(c.add_key(KeyId::MOUSE_LEFT, "LMB", 70.0, 56.0).is_ok());
        assert_eq!(
            c.add_key(KeyId::MOUSE_LEFT, "LMB", 70.0, 56.0),
            Err(AddKeyError::Duplicate)
        );
        assert!(c.add_key(KeyId::SPACE, "Space", 224.0, 56.0).is_ok());
        assert!(c.can_add(KeyId::BACKSLASH).is_ok());
        for i in 0..MAX_CUSTOM_KEYS as u16 {
            let _ = c.add_key(KeyId(0x47 + (i % 0x0C)), "x", 56.0, 56.0);
            let _ = c.add_key(KeyId(0xE000 | (0x47 + i)), "x", 56.0, 56.0);
        }
        assert_eq!(c.keys.len(), MAX_CUSTOM_KEYS);
        assert_eq!(c.can_add(KeyId(0x3B)), Err(AddKeyError::TooMany));
    }

    #[test]
    fn image_names() {
        assert!(is_valid_image_name("key_0011_normal_123.png"));
        assert!(!is_valid_image_name("../x.png"));
        assert!(!is_valid_image_name("C:\\x.png"));
        assert!(!is_valid_image_name("x.jpg"));
        assert!(!is_valid_image_name(".png"));
        assert!(!is_valid_image_name(""));
    }

    #[test]
    fn image_usage_tracking() {
        let mut c = sample();
        c.wasd.a.image_normal = Some("a.png".into());
        c.keys[1].visual.image_pressed = Some("shift.png".into());
        assert!(c.image_in_use("a.png"));
        assert!(c.image_in_use("shift.png"));
        assert!(!c.image_in_use("other.png"));
        c.remove_key(1);
        assert!(!c.image_in_use("shift.png"));
    }

    #[test]
    fn sizing_and_match_helpers() {
        let mut c = sample();
        c.scale_item(ItemRef::Wasd, 2.0);
        assert_eq!(c.wasd.key_size, 112.0);
        c.set_item_height(ItemRef::Custom(0), 28.0);
        assert_eq!(c.keys[0].height, 28.0);
        assert!((c.keys[0].width - 112.0).abs() < 0.01);
        c.match_all_custom_wh(64.0, 64.0);
        assert_eq!((c.keys[0].width, c.keys[0].height), (64.0, 64.0));
        assert_eq!((c.keys[1].width, c.keys[1].height), (64.0, 64.0));
        c.set_item_wh(ItemRef::MousePad, 150.0, 100.0);
        assert_eq!(c.mouse_pad.size, 150.0, "mouse pad selalu 1:1");
    }
}
