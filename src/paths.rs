//! Application data paths in %AppData%\KeystrokeOverlay.

use std::io;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub dir: PathBuf,
    pub config: PathBuf,
    pub configs_dir: PathBuf,
    pub profiles: PathBuf,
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
            configs_dir: dir.join("configs"),
            profiles: dir.join("profiles.json"),
            key: dir.join("key.dpapi"),
            images: dir.join("images"),
            log: dir.join("overlay.log"),
            dir,
        }
    }

    /// Slot 1 stays at `config.json` (backwards-compatible); slots >= 2 live in `configs/config_N.json`.
    pub fn config_for_slot(&self, slot: u32) -> PathBuf {
        if slot <= 1 {
            self.config.clone()
        } else {
            self.configs_dir.join(format!("config_{slot}.json"))
        }
    }

    pub fn ensure(&self) -> io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        std::fs::create_dir_all(&self.configs_dir)?;
        std::fs::create_dir_all(&self.images)
    }
}
