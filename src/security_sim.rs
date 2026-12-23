//! Adversarial security & bug simulation test suite.
//!
//! Simulates real-world attack vectors and extreme edge cases:
//! - Ciphertext tampering, bit-flipping, truncation, wrong key/AAD, envelope downgrade
//! - HMAC-SHA256 request forgery, replay attacks, expired/future tokens, injection chars
//! - Config tampering, backup recovery, path traversal, NTFS ADS, extreme coordinates/NaNs
//! - PNG decompression bomb headers, truncated streams, SHA-256 image swap tampering
//! - High-polling 8000Hz mouse delta floods & integer overflow attempts
//! - Smart Position extreme coordinates & 64-key stress layout
//! - GDI resource leak stress test (verifying 0 handle growth across 200 cycles)

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use tiny_skia::Pixmap;

use crate::config::{self, Config, ItemRef, LoadSource};
use crate::gdi::{icon_from_pixmap, DibSection, MemDc, ScreenDc, SelectGuard};
use crate::images::{self, ImageCache};
use crate::keys::{self, KeyId, RI_KEY_BREAK, RI_KEY_E0, RI_KEY_E1};
use crate::keystate::KeyTracker;
use crate::layout::{self, RectI};
use crate::mousepad::MousePadState;
use crate::rawinput;
use crate::security::{
    self, CryptoSuite, EncryptedEnvelope, ReplayGuard, CONFIG_AAD, ENVELOPE_ALG, ENVELOPE_FORMAT,
};

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!(
            "ko-sim-{}-{}-{}",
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

#[test]
fn sim_encrypted_config_tampering_recovers_from_backup() {
    let dir = TempDir::new("enc-tamper");
    let cfg_path = dir.file("config.json");
    let suite = CryptoSuite::from_master_key(&[0xA5; 32]).unwrap();

    let mut cfg = Config::default();
    cfg.wasd.pos = Some([120, 240]);
    cfg.add_key(KeyId::MOUSE_LEFT, "LMB", 70.0, 56.0).unwrap();
    cfg.mouse_pad.enabled = true;
    cfg.mouse_pad.sensitivity = 0.2;

    // Save twice so .bak holds an authenticated encrypted copy.
    config::save_secured(&cfg_path, &cfg, Some(&suite)).unwrap();
    let raw_on_disk = fs::read_to_string(&cfg_path).unwrap();
    assert!(!raw_on_disk.contains("LMB"), "config plaintext must not leak on disk");
    assert!(raw_on_disk.contains(ENVELOPE_FORMAT));
    assert!(raw_on_disk.contains(ENVELOPE_ALG));

    let mut cfg2 = cfg.clone();
    cfg2.mouse_pad.sensitivity = 0.3;
    config::save_secured(&cfg_path, &cfg2, Some(&suite)).unwrap();

    // Attacker flips one hex nibble in ciphertext on disk.
    let mut env: EncryptedEnvelope =
        serde_json::from_slice(&fs::read(&cfg_path).unwrap()).unwrap();
    let mut ct = security::hex_decode(&env.ciphertext).unwrap();
    let mid = ct.len() / 2;
    ct[mid] ^= 0x04;
    env.ciphertext = security::hex_encode(&ct);
    fs::write(&cfg_path, serde_json::to_vec_pretty(&env).unwrap()).unwrap();

    // Loader MUST reject tampered primary and recover authenticated backup (`cfg`).
    let outcome = config::load_secured(&cfg_path, Some(&suite));
    assert_eq!(outcome.source, LoadSource::Backup);
    assert!(outcome.problem.is_some());
    assert_eq!(outcome.config, cfg);
}

#[test]
fn sim_algorithm_downgrade_and_truncated_envelopes_rejected() {
    let suite = CryptoSuite::from_master_key(&[0x33; 32]).unwrap();
    let valid = suite.encrypt_payload(b"hello", CONFIG_AAD).unwrap();

    let mut downgrade = valid.clone();
    downgrade.alg = "NONE".into();
    assert!(suite.decrypt_payload(&downgrade, CONFIG_AAD).is_err());

    let mut bad_fmt = valid.clone();
    bad_fmt.format = "KO-ENC-V0".into();
    assert!(suite.decrypt_payload(&bad_fmt, CONFIG_AAD).is_err());

    let mut short_nonce = valid.clone();
    short_nonce.nonce = "001122".into();
    assert!(suite.decrypt_payload(&short_nonce, CONFIG_AAD).is_err());

    let mut short_ct = valid.clone();
    short_ct.ciphertext = "00112233".into();
    assert!(suite.decrypt_payload(&short_ct, CONFIG_AAD).is_err());

    let mut bad_hex = valid;
    bad_hex.hmac = "zzzz".repeat(16);
    assert!(suite.decrypt_payload(&bad_hex, CONFIG_AAD).is_err());
}

#[test]
fn sim_request_auth_flood_and_injection_attempts() {
    let suite = CryptoSuite::from_master_key(&[0x5C; 32]).unwrap();
    let mut guard = ReplayGuard::new();
    let now = 1_750_000_000;

    // Action containing delimiter must be refused.
    assert!(suite.sign_request("bad|action", now).is_err());
    assert!(suite.sign_request("", now).is_err());

    // Simulate 300 distinct valid requests -> replay cache stays bounded & prevents immediate replay.
    let mut last_tok = String::new();
    for i in 0..300 {
        let tok = suite.sign_request("restart-elevated", now + (i % 10)).unwrap();
        assert!(suite
            .verify_request(&tok, "restart-elevated", now + (i % 10), &mut guard)
            .is_ok());
        last_tok = tok;
    }
    assert!(
        suite
            .verify_request(&last_tok, "restart-elevated", now + 5, &mut guard)
            .is_err(),
        "recent token must not replay"
    );

    // Malformed / injection tokens.
    for evil in [
        "",
        "restart-elevated|1750000000|aa|bb|extra",
        "restart-elevated|notanumber|00|00",
        "--after-restart=1",
        "restart-elevated|99999999999999999999999|00|00",
    ] {
        assert!(suite
            .verify_request(evil, "restart-elevated", now, &mut guard)
            .is_err());
    }
}

#[test]
fn sim_image_sha256_tampering_and_path_traversal() {
    let dir = TempDir::new("img-tamper");
    let src_png = dir.file("good.png");
    let mut pm = Pixmap::new(32, 32).unwrap();
    pm.fill(tiny_skia::Color::from_rgba8(10, 200, 120, 255));
    fs::write(&src_png, pm.encode_png().unwrap()).unwrap();

    let img_dir = dir.0.join("images");
    let mut cache = ImageCache::new(img_dir.clone());
    let (stored_name, sha256) = cache.import(&src_png, KeyId::W, false).unwrap();
    assert!(cache.get(&stored_name).is_some());

    // Attacker replaces the stored PNG on disk with another PNG!
    let mut evil_pm = Pixmap::new(32, 32).unwrap();
    evil_pm.fill(tiny_skia::Color::from_rgba8(255, 0, 0, 255));
    fs::write(img_dir.join(&stored_name), evil_pm.encode_png().unwrap()).unwrap();

    // Fresh cache verifying SHA-256 MUST reject the swapped PNG and fall back cleanly.
    let mut cache2 = ImageCache::new(img_dir);
    cache2.ensure(&stored_name, Some(&sha256));
    assert!(
        cache2.get(&stored_name).is_none(),
        "swapped PNG with mismatched SHA-256 must be rejected"
    );

    // Path traversal & NTFS ADS filenames must be rejected.
    for bad in [
        "..\\config.json.png",
        "../../windows/win.ini.png",
        "C:\\evil.png",
        "evil.png:hidden.exe",
        "evil\0.png",
        ".hidden.png",
    ] {
        assert!(!config::is_valid_image_name(bad), "should reject {bad:?}");
    }
}

#[test]
fn sim_png_decompression_bomb_and_corrupt_streams() {
    let make_ihdr = |w: u32, h: u32| {
        let mut v = vec![137, 80, 78, 71, 13, 10, 26, 10];
        v.extend_from_slice(&13u32.to_be_bytes());
        v.extend_from_slice(b"IHDR");
        v.extend_from_slice(&w.to_be_bytes());
        v.extend_from_slice(&h.to_be_bytes());
        v.extend_from_slice(&[8, 6, 0, 0, 0]);
        v
    };
    assert!(images::decode_limited(&make_ihdr(65535, 65535)).is_err());
    assert!(images::decode_limited(&make_ihdr(2049, 10)).is_err());
    assert!(images::decode_limited(&make_ihdr(10, 2049)).is_err());
    assert!(images::decode_limited(&make_ihdr(0, 100)).is_err());
    assert!(images::decode_limited(&[0xFF; 64]).is_err());
    assert!(images::decode_limited(&[]).is_err());
}

#[test]
fn sim_high_polling_mouse_overflow_and_key_storm() {
    let mut mp = MousePadState::new();
    // Simulate 8000Hz extreme deltas including i32::MAX / i32::MIN.
    for i in 0..10_000 {
        let dx = if i % 2 == 0 { i32::MAX } else { i32::MIN };
        let dy = if i % 3 == 0 { 10_000 } else { -10_000 };
        mp.push_raw(dx, dy, false);
        if i % 100 == 0 {
            let out = mp.tick(i as u64, 0.1);
            let (x, y) = mp.pos();
            assert!(x.is_finite() && y.is_finite());
            assert!(x * x + y * y <= 1.001);
            assert!(out.active);
        }
    }
    // NaN / negative sensitivity must never produce NaN coordinates.
    mp.push_raw(50, -50, false);
    mp.tick(20_000, f32::NAN);
    assert!(mp.pos().0.is_finite() && mp.pos().1.is_finite());

    // Key storm with random scan codes / flags + mouse buttons.
    let mut tracker = KeyTracker::new();
    for sc in 0u16..=0xFF {
        for &fl in &[0u16, RI_KEY_E0, RI_KEY_E1, RI_KEY_BREAK, RI_KEY_E0 | RI_KEY_BREAK] {
            if let Some(ev) = keys::normalize(sc, fl, 0x41) {
                if ev.down {
                    tracker.press(ev.key, [ev.vkey, 0], u64::from(sc));
                } else {
                    tracker.release(ev.key);
                }
            }
        }
    }
    for flags in [0x0001u16, 0x0002, 0x0004, 0x0008, 0xFFFF] {
        let batch = rawinput::decode_mouse_buttons(flags);
        for ev in batch.as_slice().iter().flatten() {
            if ev.down {
                tracker.press(ev.key, [ev.vkey, 0], 100);
            } else {
                tracker.release(ev.key);
            }
        }
    }
    tracker.clear();
    assert!(!tracker.any());
}

#[test]
fn sim_smart_position_extreme_coords_and_64_keys() {
    let mut cfg = Config::default();
    cfg.wasd.pos = Some([i32::MAX - 10, i32::MIN + 10]);
    cfg.sanitize();
    // After sanitize, coordinates are clamped safely within POS_LIMIT.
    assert!(cfg.wasd.pos.unwrap()[0].abs() <= 100_000);

    let mut rects = Vec::new();
    for i in 0..64 {
        rects.push(RectI::new((i % 8) * 70, (i / 8) * 70, 56, 56));
    }
    let res = layout::snap_position(RectI::new(142, 68, 56, 56), &rects, 14, 9);
    assert_eq!(res.pos, [140, 70]);

    // Extreme i32 bounds must not panic on arithmetic overflow.
    let extreme = [RectI::new(i32::MAX - 5, i32::MIN + 5, 50, 50)];
    let _ = layout::snap_position(RectI::new(i32::MIN, i32::MAX, 50, 50), &extreme, 6, 8);
    let _ = layout::px(f32::NAN, f32::INFINITY);
    assert!(layout::item_rect(&cfg, ItemRef::Custom(999), 1.0).is_none());
}

#[test]
fn sim_gdi_handle_stability_over_200_cycles() {
    use windows::Win32::System::Threading::{GetCurrentProcess, GetGuiResources, GR_GDIOBJECTS};

    // SAFETY: GetCurrentProcess returns pseudo-handle; GR_GDIOBJECTS counts GDI handles.
    let gdi_count = || unsafe { GetGuiResources(GetCurrentProcess(), GR_GDIOBJECTS) };
    // Warm up GDI & icon subsystem once so one-time OS stock objects are initialized.
    {
        let screen = ScreenDc::get().unwrap();
        let mem = MemDc::compatible(screen.hdc()).unwrap();
        let dib = DibSection::new(screen.hdc(), 64, 64).unwrap();
        let _sel = SelectGuard::select(mem.hdc(), dib.handle().into()).unwrap();
        let pm = Pixmap::new(16, 16).unwrap();
        let _icon = icon_from_pixmap(&pm).unwrap();
    }
    let before = gdi_count();
    for _ in 0..200 {
        let screen = ScreenDc::get().unwrap();
        let mem = MemDc::compatible(screen.hdc()).unwrap();
        let dib = DibSection::new(screen.hdc(), 64, 64).unwrap();
        let _sel = SelectGuard::select(mem.hdc(), dib.handle().into()).unwrap();
        let pm = Pixmap::new(16, 16).unwrap();
        let _icon = icon_from_pixmap(&pm).unwrap();
    }
    let after = gdi_count();
    assert_eq!(before, after, "GDI handles leaked: before={before}, after={after}");
}

#[test]
fn sim_elevation_path_hardening() {
    assert!(security::verify_exe_safe_for_elevation(Path::new(r"\\192.168.1.5\share\x.exe")).is_err());
    assert!(security::verify_exe_safe_for_elevation(Path::new(r"C:\nonexistent\app.exe")).is_err());
}

#[test]
fn sim_multi_config_profiles_isolation_and_encryption() {
    let dir = TempDir::new("profiles");
    let suite = CryptoSuite::from_master_key(&[0x6B; 32]).unwrap();
    let idx_path = dir.file("profiles.json");
    let cfg1_path = dir.file("config.json");
    let cfg2_path = dir.0.join("configs").join("config_2.json");

    let mut idx = config::ProfileIndex::default();
    assert_eq!(idx.active, 1);
    assert_eq!(idx.create_next(), Some(2));
    assert_eq!(idx.active, 2);
    assert_eq!(idx.slots, vec![1, 2]);
    // Config 1 cannot be deleted.
    assert!(!idx.remove_slot(1));

    let mut cfg1 = Config::default();
    cfg1.add_key(KeyId(0x0B), "0", 56.0, 56.0).unwrap();
    cfg1.add_key(KeyId(0x0A), "9", 56.0, 56.0).unwrap();
    cfg1.add_key(KeyId(0x09), "8", 56.0, 56.0).unwrap();
    cfg1.set_wheel_slot(0, Some(1));
    cfg1.set_wheel_slot(1, Some(2));
    cfg1.set_wheel_slot(2, Some(3));
    cfg1.set_wheel_sensitivity(0.5);
    config::save_secured(&cfg1_path, &cfg1, Some(&suite)).unwrap();

    // Config 2 default is ONLY WASD.
    let cfg2 = Config::default();
    assert!(cfg2.keys.is_empty() && !cfg2.mouse_pad.enabled && !cfg2.has_wheel_connect());
    config::save_secured(&cfg2_path, &cfg2, Some(&suite)).unwrap();
    config::save_profile_index(&idx_path, &idx, Some(&suite)).unwrap();

    // Reload encrypted profiles index & both configs.
    let loaded_idx = config::load_profile_index(&idx_path, Some(&suite));
    assert_eq!(loaded_idx, idx);
    let loaded1 = config::load_secured(&cfg1_path, Some(&suite)).config;
    let loaded2 = config::load_secured(&cfg2_path, Some(&suite)).config;
    assert_eq!(loaded1.wheel_slots_sorted(), vec![1, 2, 3]);
    assert_eq!(loaded1.wheel.sensitivity, 0.5);
    assert!(loaded2.keys.is_empty());

    // Reassigning Connect 1 to another key automatically frees it from the previous key.
    let mut cfg1_mod = loaded1;
    cfg1_mod.set_wheel_slot(2, Some(1));
    assert_eq!(cfg1_mod.keys[0].wheel_slot, None);
    assert_eq!(cfg1_mod.keys[2].wheel_slot, Some(1));

    // Delete Config 2 cleanly.
    assert!(idx.remove_slot(2));
    assert_eq!(idx.active, 1);
    config::delete_config_files(&cfg2_path);
    assert!(!cfg2_path.exists());
}
