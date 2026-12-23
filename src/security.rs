//! Cryptographic security & process hardening module:
//! - AES-256-GCM authenticated payload encryption (random 96-bit CNG nonce + AAD)
//! - HMAC-SHA256 outer payload integrity & constant-time request authentication (anti-replay)
//! - Windows DPAPI-sealed 256-bit per-user master key with domain-separated subkeys
//! - Automatic zeroization of all key material in memory on Drop
//! - Windows DLL search-order hardening & NTFS symlink/reparse-point rejection

use std::collections::HashMap;
use std::ffi::c_void;
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::ptr::null_mut;
use std::time::{SystemTime, UNIX_EPOCH};

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    BCryptGenRandom, CryptProtectData, CryptUnprotectData, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
    CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};
use windows::Win32::Storage::FileSystem::{
    GetFileAttributesW, FILE_ATTRIBUTE_REPARSE_POINT, INVALID_FILE_ATTRIBUTES,
};
use windows::Win32::System::LibraryLoader::{
    SetDefaultDllDirectories, SetDllDirectoryW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use zeroize::Zeroizing;

type HmacSha256 = Hmac<Sha256>;

pub const ENVELOPE_FORMAT: &str = "KO-ENC-V1";
pub const ENVELOPE_ALG: &str = "AES-256-GCM+HMAC-SHA256";
pub const CONFIG_AAD: &[u8] = b"KO-ENC-V1:config.json";
pub const PROFILES_AAD: &[u8] = b"KO-ENC-V1:profiles.json";
const DPAPI_ENTROPY: &[u8] = b"KeystrokeOverlay.MasterKey.v1";

const MASTER_KEY_LEN: usize = 32;
const NONCE_LEN: usize = 12;
const HMAC_LEN: usize = 32;
const REQ_NONCE_LEN: usize = 16;
const MAX_KEY_FILE_BYTES: u64 = 16 * 1024;
const REQ_WINDOW_SECS: i64 = 30;
const MAX_REPLAY_ENTRIES: usize = 256;

/// Hardens the process against DLL hijacking/sideloading from the current directory or download folder.
pub fn harden_process() {
    // SAFETY: restricting DLL search order to System32 only; takes value flags and static literal.
    unsafe {
        let _ = SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32);
        let _ = SetDllDirectoryW(w!(""));
    }
}

/// Returns `true` if `path` exists and is an NTFS symlink, junction, or reparse point.
pub fn is_reparse_point(path: &Path) -> bool {
    let wide = HSTRING::from(path.as_os_str());
    // SAFETY: HSTRING stays alive for the duration of GetFileAttributesW.
    let attrs = unsafe { GetFileAttributesW(&wide) };
    attrs != INVALID_FILE_ATTRIBUTES && (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0
}

/// Verifies that the current executable path is a local non-UNC, non-reparse file before elevation.
pub fn verify_exe_safe_for_elevation(exe: &Path) -> Result<(), String> {
    let s = exe.to_string_lossy();
    if s.starts_with(r"\\") {
        return Err("Refusing to elevate executable located on a UNC/network path".into());
    }
    if !exe.is_absolute() || !exe.is_file() {
        return Err("Executable path is invalid".into());
    }
    if is_reparse_point(exe) {
        return Err("Refusing to elevate through a symbolic link or reparse point".into());
    }
    Ok(())
}

/// Fills `buf` with cryptographically secure random bytes from Windows CNG.
pub fn fill_random(buf: &mut [u8]) -> Result<(), String> {
    if buf.is_empty() {
        return Ok(());
    }
    // SAFETY: `buf` is a valid mutable slice; BCryptGenRandom writes exactly `buf.len()` bytes.
    let status = unsafe { BCryptGenRandom(None, buf, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    if status.is_ok() {
        Ok(())
    } else {
        Err(format!("BCryptGenRandom failed: {:?}", status))
    }
}

pub fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    hex_encode(&digest)
}

pub fn constant_time_hex_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    ab.len() == bb.len() && bool::from(ab.ct_eq(bb))
}

pub fn hex_encode(bytes: &[u8]) -> String {
    const LUT: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(LUT[(b >> 4) as usize] as char);
        out.push(LUT[(b & 0x0F) as usize] as char);
    }
    out
}

pub fn hex_decode(s: &str) -> Result<Vec<u8>, String> {
    if s.len() % 2 != 0 {
        return Err("odd hex length".into());
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let val = |c: u8| -> Result<u8, String> {
        match c {
            b'0'..=b'9' => Ok(c - b'0'),
            b'a'..=b'f' => Ok(c - b'a' + 10),
            b'A'..=b'F' => Ok(c - b'A' + 10),
            _ => Err("invalid hex character".into()),
        }
    };
    for pair in bytes.chunks_exact(2) {
        out.push((val(pair[0])? << 4) | val(pair[1])?);
    }
    Ok(out)
}

/// RAII wrapper for DPAPI `CRYPT_INTEGER_BLOB` buffers allocated with `LocalAlloc`.
struct DpapiBlob(CRYPT_INTEGER_BLOB);

impl DpapiBlob {
    fn as_slice(&self) -> &[u8] {
        if self.0.pbData.is_null() || self.0.cbData == 0 {
            &[]
        } else {
            // SAFETY: DPAPI allocates `cbData` contiguous bytes via LocalAlloc.
            unsafe { std::slice::from_raw_parts(self.0.pbData, self.0.cbData as usize) }
        }
    }
}

impl Drop for DpapiBlob {
    fn drop(&mut self) {
        if !self.0.pbData.is_null() {
            // Wipe sensitive plaintext/ciphertext buffer before freeing back to OS heap.
            let len = self.0.cbData as usize;
            // SAFETY: pbData was allocated by CryptProtectData/CryptUnprotectData with size cbData.
            unsafe {
                let slice = std::slice::from_raw_parts_mut(self.0.pbData, len);
                for b in slice.iter_mut() {
                    std::ptr::write_volatile(b, 0);
                }
                let _ = LocalFree(HLOCAL(self.0.pbData.cast::<c_void>()));
            }
            self.0.pbData = null_mut();
            self.0.cbData = 0;
        }
    }
}

fn dpapi_protect(plain: &[u8]) -> Result<Vec<u8>, String> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(plain.len()).map_err(|_| "DPAPI input too large")?,
        pbData: plain.as_ptr().cast_mut(),
    };
    let entropy = CRYPT_INTEGER_BLOB {
        cbData: DPAPI_ENTROPY.len() as u32,
        pbData: DPAPI_ENTROPY.as_ptr().cast_mut(),
    };
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: input & entropy point to valid slices for the duration of CryptProtectData;
    // output buffer is immediately wrapped in DpapiBlob for guaranteed LocalFree + wipe.
    unsafe {
        CryptProtectData(
            &input,
            None,
            Some(&entropy),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
    }
    .map_err(|e| format!("CryptProtectData: {e}"))?;
    let blob = DpapiBlob(out);
    Ok(blob.as_slice().to_vec())
}

fn dpapi_unprotect(sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, String> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(sealed.len()).map_err(|_| "DPAPI blob too large")?,
        pbData: sealed.as_ptr().cast_mut(),
    };
    let entropy = CRYPT_INTEGER_BLOB {
        cbData: DPAPI_ENTROPY.len() as u32,
        pbData: DPAPI_ENTROPY.as_ptr().cast_mut(),
    };
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: input & entropy point to valid slices; output wrapped in DpapiBlob.
    unsafe {
        CryptUnprotectData(
            &input,
            None,
            Some(&entropy),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
    }
    .map_err(|e| format!("CryptUnprotectData: {e}"))?;
    let blob = DpapiBlob(out);
    Ok(Zeroizing::new(blob.as_slice().to_vec()))
}

/// Domain-separated cryptographic keys derived from a 256-bit master key.
/// All key bytes are automatically zeroized on Drop.
pub struct CryptoSuite {
    enc_key: Zeroizing<[u8; 32]>,
    mac_key: Zeroizing<[u8; 32]>,
    req_key: Zeroizing<[u8; 32]>,
}

fn derive_subkey(master: &[u8; 32], label: &[u8]) -> Result<Zeroizing<[u8; 32]>, String> {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(master)
        .map_err(|e| format!("HMAC init failed: {e}"))?;
    mac.update(label);
    let tag = mac.finalize().into_bytes();
    let mut out = Zeroizing::new([0u8; 32]);
    out.copy_from_slice(&tag);
    Ok(out)
}

impl CryptoSuite {
    pub fn from_master_key(master: &[u8; 32]) -> Result<Self, String> {
        Ok(Self {
            enc_key: derive_subkey(master, b"keystroke-overlay:aes-256-gcm:v1")?,
            mac_key: derive_subkey(master, b"keystroke-overlay:hmac-sha256:v1")?,
            req_key: derive_subkey(master, b"keystroke-overlay:request-auth:v1")?,
        })
    }

    /// Loads or generates a DPAPI-sealed 256-bit master key at `key_path`.
    pub fn load_or_create(key_path: &Path) -> Result<Self, String> {
        if is_reparse_point(key_path) {
            return Err("key.dpapi is a reparse point / symlink; refusing to access".into());
        }
        if let Ok(meta) = fs::metadata(key_path) {
            if meta.len() > MAX_KEY_FILE_BYTES {
                return Err("key.dpapi exceeds maximum allowed size".into());
            }
            if let Ok(sealed) = fs::read(key_path) {
                match dpapi_unprotect(&sealed) {
                    Ok(plain) if plain.len() == MASTER_KEY_LEN => {
                        let mut master = Zeroizing::new([0u8; 32]);
                        master.copy_from_slice(&plain);
                        return Self::from_master_key(&master);
                    }
                    Ok(_) => log_warn!("key.dpapi has unexpected length; regenerating"),
                    Err(e) => log_warn!("key.dpapi failed DPAPI unprotect ({e}); regenerating"),
                }
            }
        }

        let mut master = Zeroizing::new([0u8; 32]);
        fill_random(&mut *master)?;
        let sealed = dpapi_protect(&*master)?;
        if let Some(parent) = key_path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("create key dir: {e}"))?;
        }
        let tmp = key_path.with_extension("dpapi.tmp");
        if is_reparse_point(&tmp) {
            return Err("key.dpapi.tmp is a reparse point; aborting".into());
        }
        let write_res = (|| -> std::io::Result<()> {
            let mut f = File::create(&tmp)?;
            f.write_all(&sealed)?;
            f.sync_all()
        })();
        if let Err(e) = write_res.and_then(|()| fs::rename(&tmp, key_path)) {
            let _ = fs::remove_file(&tmp);
            return Err(format!("save DPAPI key: {e}"));
        }
        Self::from_master_key(&master)
    }

    fn compute_payload_hmac(&self, aad: &[u8], nonce: &[u8], ciphertext: &[u8]) -> Result<[u8; 32], String> {
        let mut mac = <HmacSha256 as Mac>::new_from_slice(&*self.mac_key)
            .map_err(|e| format!("HMAC init: {e}"))?;
        mac.update(aad);
        mac.update(&[0u8]);
        mac.update(nonce);
        mac.update(ciphertext);
        let bytes = mac.finalize().into_bytes();
        let mut out = [0u8; 32];
        out.copy_from_slice(&bytes);
        Ok(out)
    }

    /// Encrypts `plaintext` with AES-256-GCM (fresh 96-bit CSPRNG nonce + AAD),
    /// then wraps it with an outer HMAC-SHA256 authentication tag (Encrypt-then-MAC).
    pub fn encrypt_payload(&self, plaintext: &[u8], aad: &[u8]) -> Result<EncryptedEnvelope, String> {
        let mut nonce_bytes = [0u8; NONCE_LEN];
        fill_random(&mut nonce_bytes)?;
        let cipher = Aes256Gcm::new_from_slice(&*self.enc_key)
            .map_err(|e| format!("AES-256-GCM init: {e}"))?;
        let nonce = Nonce::from_slice(&nonce_bytes);
        let ciphertext = cipher
            .encrypt(nonce, Payload { msg: plaintext, aad })
            .map_err(|_| "AES-256-GCM encryption failed".to_string())?;
        let hmac = self.compute_payload_hmac(aad, &nonce_bytes, &ciphertext)?;
        Ok(EncryptedEnvelope {
            format: ENVELOPE_FORMAT.to_string(),
            alg: ENVELOPE_ALG.to_string(),
            nonce: hex_encode(&nonce_bytes),
            ciphertext: hex_encode(&ciphertext),
            hmac: hex_encode(&hmac),
        })
    }

    /// Verifies outer HMAC-SHA256 in constant time, then decrypts & authenticates AES-256-GCM.
    pub fn decrypt_payload(&self, env: &EncryptedEnvelope, aad: &[u8]) -> Result<Vec<u8>, String> {
        if env.format != ENVELOPE_FORMAT || env.alg != ENVELOPE_ALG {
            return Err("unsupported envelope format or algorithm".into());
        }
        let nonce_bytes = hex_decode(&env.nonce).map_err(|e| format!("invalid nonce: {e}"))?;
        if nonce_bytes.len() != NONCE_LEN {
            return Err("invalid nonce length".into());
        }
        let ciphertext =
            hex_decode(&env.ciphertext).map_err(|e| format!("invalid ciphertext: {e}"))?;
        if ciphertext.len() < 16 {
            return Err("truncated ciphertext".into());
        }
        let provided_hmac = hex_decode(&env.hmac).map_err(|e| format!("invalid hmac: {e}"))?;
        if provided_hmac.len() != HMAC_LEN {
            return Err("invalid hmac length".into());
        }

        // 1. Constant-time outer HMAC-SHA256 verification BEFORE decryption.
        let mut mac = <HmacSha256 as Mac>::new_from_slice(&*self.mac_key)
            .map_err(|e| format!("HMAC init: {e}"))?;
        mac.update(aad);
        mac.update(&[0u8]);
        mac.update(&nonce_bytes);
        mac.update(&ciphertext);
        mac.verify_slice(&provided_hmac)
            .map_err(|_| "HMAC-SHA256 authentication failed (payload tampered)".to_string())?;

        // 2. AES-256-GCM authenticated decryption.
        let cipher = Aes256Gcm::new_from_slice(&*self.enc_key)
            .map_err(|e| format!("AES-256-GCM init: {e}"))?;
        let nonce = Nonce::from_slice(&nonce_bytes);
        cipher
            .decrypt(nonce, Payload { msg: &ciphertext, aad })
            .map_err(|_| "AES-256-GCM authentication failed".to_string())
    }

    /// Signs a local request (e.g. elevated restart) with HMAC-SHA256 + timestamp + random nonce.
    pub fn sign_request(&self, action: &str, now_unix: i64) -> Result<String, String> {
        if action.is_empty() || action.contains('|') {
            return Err("invalid request action".into());
        }
        let mut nonce = [0u8; REQ_NONCE_LEN];
        fill_random(&mut nonce)?;
        let nonce_hex = hex_encode(&nonce);
        let msg = format!("KO-REQ-V1|{action}|{now_unix}|{nonce_hex}");
        let mut mac = <HmacSha256 as Mac>::new_from_slice(&*self.req_key)
            .map_err(|e| format!("HMAC init: {e}"))?;
        mac.update(msg.as_bytes());
        let tag_hex = hex_encode(&mac.finalize().into_bytes());
        Ok(format!("{action}|{now_unix}|{nonce_hex}|{tag_hex}"))
    }

    /// Verifies an HMAC-SHA256 authenticated request token (constant-time + freshness + anti-replay).
    pub fn verify_request(
        &self,
        token: &str,
        expected_action: &str,
        now_unix: i64,
        seen_nonces: &mut ReplayGuard,
    ) -> Result<(), String> {
        let mut parts = token.split('|');
        let action = parts.next().ok_or("missing action")?;
        let ts_str = parts.next().ok_or("missing timestamp")?;
        let nonce_hex = parts.next().ok_or("missing nonce")?;
        let tag_hex = parts.next().ok_or("missing signature")?;
        if parts.next().is_some() {
            return Err("trailing fields in request token".into());
        }
        if action != expected_action {
            return Err("unexpected request action".into());
        }
        let ts: i64 = ts_str.parse().map_err(|_| "invalid timestamp")?;
        if (now_unix - ts).abs() > REQ_WINDOW_SECS {
            return Err("request token expired or clock skewed".into());
        }
        let nonce_bytes = hex_decode(nonce_hex).map_err(|_| "invalid request nonce")?;
        if nonce_bytes.len() != REQ_NONCE_LEN {
            return Err("invalid request nonce length".into());
        }
        let tag_bytes = hex_decode(tag_hex).map_err(|_| "invalid signature hex")?;
        if tag_bytes.len() != HMAC_LEN {
            return Err("invalid signature length".into());
        }

        let msg = format!("KO-REQ-V1|{action}|{ts}|{nonce_hex}");
        let mut mac = <HmacSha256 as Mac>::new_from_slice(&*self.req_key)
            .map_err(|e| format!("HMAC init: {e}"))?;
        mac.update(msg.as_bytes());
        mac.verify_slice(&tag_bytes)
            .map_err(|_| "HMAC-SHA256 request authentication failed".to_string())?;

        if !seen_nonces.accept(nonce_hex, now_unix) {
            return Err("replayed request token detected".into());
        }
        Ok(())
    }
}

/// Encrypted + HMAC-authenticated JSON envelope for stored payloads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncryptedEnvelope {
    pub format: String,
    pub alg: String,
    pub nonce: String,
    pub ciphertext: String,
    pub hmac: String,
}

/// Anti-replay nonce tracker for HMAC-SHA256 authenticated requests.
#[derive(Debug, Default)]
pub struct ReplayGuard {
    seen: HashMap<String, i64>,
}

impl ReplayGuard {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn accept(&mut self, nonce: &str, now_unix: i64) -> bool {
        self.seen.retain(|_, &mut ts| (now_unix - ts).abs() <= REQ_WINDOW_SECS);
        if self.seen.contains_key(nonce) {
            return false;
        }
        if self.seen.len() >= MAX_REPLAY_ENTRIES {
            // Evict oldest entry to keep memory bounded.
            if let Some(oldest) = self
                .seen
                .iter()
                .min_by_key(|(_, &ts)| ts)
                .map(|(k, _)| k.clone())
            {
                self.seen.remove(&oldest);
            }
        }
        self.seen.insert(nonce.to_string(), now_unix);
        true
    }
}

pub fn unix_timestamp() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_suite(seed: u8) -> CryptoSuite {
        CryptoSuite::from_master_key(&[seed; 32]).unwrap()
    }

    #[test]
    fn aes_256_gcm_and_hmac_roundtrip() {
        let suite = test_suite(0x42);
        let msg = br#"{"version":1,"wasd":{"key_size":56}}"#;
        let env = suite.encrypt_payload(msg, CONFIG_AAD).unwrap();
        assert_eq!(env.format, ENVELOPE_FORMAT);
        assert_eq!(env.alg, ENVELOPE_ALG);
        // Same plaintext produces distinct ciphertexts due to random 96-bit nonce.
        let env2 = suite.encrypt_payload(msg, CONFIG_AAD).unwrap();
        assert_ne!(env.nonce, env2.nonce);
        assert_ne!(env.ciphertext, env2.ciphertext);
        assert_eq!(suite.decrypt_payload(&env, CONFIG_AAD).unwrap(), msg);
        assert_eq!(suite.decrypt_payload(&env2, CONFIG_AAD).unwrap(), msg);
    }

    #[test]
    fn rejects_bitflip_in_ciphertext_nonce_hmac_and_aad() {
        let suite = test_suite(0x11);
        let env = suite.encrypt_payload(b"secret payload", CONFIG_AAD).unwrap();

        // 1. Flip 1 bit in ciphertext
        let mut ct = hex_decode(&env.ciphertext).unwrap();
        ct[0] ^= 0x01;
        let mut bad = env.clone();
        bad.ciphertext = hex_encode(&ct);
        assert!(suite.decrypt_payload(&bad, CONFIG_AAD).is_err());

        // 2. Flip 1 bit in nonce
        let mut nc = hex_decode(&env.nonce).unwrap();
        nc[0] ^= 0x80;
        let mut bad = env.clone();
        bad.nonce = hex_encode(&nc);
        assert!(suite.decrypt_payload(&bad, CONFIG_AAD).is_err());

        // 3. Flip 1 bit in HMAC
        let mut hm = hex_decode(&env.hmac).unwrap();
        hm[31] ^= 0x01;
        let mut bad = env.clone();
        bad.hmac = hex_encode(&hm);
        assert!(suite.decrypt_payload(&bad, CONFIG_AAD).is_err());

        // 4. Wrong AAD (cross-context replay)
        assert!(suite.decrypt_payload(&env, b"wrong-aad").is_err());

        // 5. Wrong master key (different user/PC)
        let other = test_suite(0x99);
        assert!(other.decrypt_payload(&env, CONFIG_AAD).is_err());
    }

    #[test]
    fn hmac_request_auth_prevents_forgery_expiry_and_replay() {
        let suite = test_suite(0x77);
        let mut guard = ReplayGuard::new();
        let now = 1_700_000_000;
        let tok = suite.sign_request("restart-elevated", now).unwrap();

        // Valid on first use.
        assert!(suite.verify_request(&tok, "restart-elevated", now + 5, &mut guard).is_ok());
        // Replay rejected on second use.
        assert!(suite.verify_request(&tok, "restart-elevated", now + 6, &mut guard).is_err());

        // Wrong action rejected.
        let tok2 = suite.sign_request("restart-elevated", now).unwrap();
        assert!(suite.verify_request(&tok2, "other-action", now, &mut guard).is_err());
        // Expired rejected.
        assert!(suite.verify_request(&tok2, "restart-elevated", now + 31, &mut guard).is_err());
        // Far future rejected.
        assert!(suite.verify_request(&tok2, "restart-elevated", now - 31, &mut guard).is_err());
        // Forged tag rejected.
        let forged = format!("restart-elevated|{now}|{}|{}", "00".repeat(16), "aa".repeat(32));
        assert!(suite.verify_request(&forged, "restart-elevated", now, &mut guard).is_err());
        // Different key rejected.
        let other = test_suite(0x55);
        assert!(other.verify_request(&tok2, "restart-elevated", now, &mut guard).is_err());
    }

    #[test]
    fn dpapi_master_key_persists_and_reloads() {
        let dir = std::env::temp_dir().join(format!("ko-dpapi-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let key_file = dir.join("key.dpapi");

        let s1 = CryptoSuite::load_or_create(&key_file).unwrap();
        let env = s1.encrypt_payload(b"hello-dpapi", CONFIG_AAD).unwrap();
        // Reload from DPAPI file and decrypt.
        let s2 = CryptoSuite::load_or_create(&key_file).unwrap();
        assert_eq!(s2.decrypt_payload(&env, CONFIG_AAD).unwrap(), b"hello-dpapi");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_unc_elevation_path() {
        assert!(verify_exe_safe_for_elevation(Path::new(r"\\evil-server\share\app.exe")).is_err());
        assert!(verify_exe_safe_for_elevation(Path::new("relative.exe")).is_err());
    }
}
