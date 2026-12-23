//! Application data paths in %AppData%\KeystrokeOverlay.

use std::io;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub dir: PathBuf,
    pub config: PathBuf,
    pub key: PathBuf,
    pub images: PathBuf,
    pub log: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> AppPaths {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| {
                std::env::current_exe()
                    .ok()
                    .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            })
            .unwrap_or_else(|| PathBuf::from("."));
        let dir = base.join("KeystrokeOverlay");
        AppPaths {
            config: dir.join("config.json"),
            key: dir.join("key.dpapi"),
            images: dir.join("images"),
            log: dir.join("overlay.log"),
            dir,
        }
    }

    pub fn ensure(&self) -> io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        std::fs::create_dir_all(&self.images)
    }
}
