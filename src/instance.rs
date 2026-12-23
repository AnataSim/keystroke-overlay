//! Satu instance saja, lewat named mutex.

use windows::core::w;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0,
};
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

pub struct SingleInstance {
    handle: HANDLE,
}

pub enum Acquire {
    Acquired(SingleInstance),
    AlreadyRunning,
    Failed(String),
}

/// `wait_ms` > 0 dipakai saat "jalankan ulang sebagai administrator": instance baru
/// menunggu instance lama keluar.
pub fn acquire(wait_ms: u32) -> Acquire {
    let name = w!("Local\\KeystrokeOverlay.SingleInstance.7d2f9c1e");
    // SAFETY: nama adalah literal statis; tanpa atribut keamanan khusus.
    let handle = match unsafe { CreateMutexW(None, false, name) } {
        Ok(h) => h,
        // Mutex dibuat oleh instance yang berjalan sebagai administrator.
        Err(e) if e.code() == ERROR_ACCESS_DENIED.to_hresult() => return Acquire::AlreadyRunning,
        Err(e) => return Acquire::Failed(e.to_string()),
    };
    // SAFETY: handle valid dari CreateMutexW.
    let r = unsafe { WaitForSingleObject(handle, wait_ms) };
    if r == WAIT_OBJECT_0 || r == WAIT_ABANDONED {
        Acquire::Acquired(SingleInstance { handle })
    } else {
        // SAFETY: handle valid dan tidak dipakai lagi.
        unsafe {
            let _ = CloseHandle(handle);
        }
        Acquire::AlreadyRunning
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        // SAFETY: mutex dimiliki thread ini (WaitForSingleObject berhasil di thread yang sama).
        unsafe {
            let _ = ReleaseMutex(self.handle);
            let _ = CloseHandle(self.handle);
        }
    }
}
