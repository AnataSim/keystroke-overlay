//! Logger file sederhana di %AppData%\KeystrokeOverlay\overlay.log.
//!
//! Privasi: modul ini TIDAK PERNAH dipakai untuk menulis tombol yang ditekan.
//! Hanya error, peringatan, dan peristiwa siklus hidup aplikasi.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use windows::Win32::System::SystemInformation::GetLocalTime;

const MAX_LOG_BYTES: u64 = 256 * 1024;

static LOG_PATH: OnceLock<PathBuf> = OnceLock::new();
static LOCK: Mutex<()> = Mutex::new(());

/// Menetapkan lokasi file log. Sebelum dipanggil (mis. di unit test), log diabaikan.
pub fn init(path: PathBuf) {
    let _ = LOG_PATH.set(path);
}

pub fn write(level: &str, msg: &str) {
    let Some(path) = LOG_PATH.get() else {
        return;
    };
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());

    // Rotasi sederhana: satu file lama, ukuran total maksimal ~512 KB.
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.len() > MAX_LOG_BYTES {
            let old = path.with_extension("log.old");
            let _ = std::fs::remove_file(&old);
            let _ = std::fs::rename(path, &old);
        }
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{} [{}] {}", timestamp(), level, msg);
    }
}

fn timestamp() -> String {
    // SAFETY: GetLocalTime hanya mengembalikan struct SYSTEMTIME, tanpa pointer.
    let t = unsafe { GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
    )
}

macro_rules! log_info {
    ($($arg:tt)*) => { $crate::log::write("INFO", &format!($($arg)*)) };
}
macro_rules! log_warn {
    ($($arg:tt)*) => { $crate::log::write("WARN", &format!($($arg)*)) };
}
macro_rules! log_error {
    ($($arg:tt)*) => { $crate::log::write("ERROR", &format!($($arg)*)) };
}
