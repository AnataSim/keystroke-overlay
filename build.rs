//! Build script: embeds the Windows application manifest (Per-Monitor DPI V2, asInvoker,
//! Common Controls v6) and compiles res/app.rc (icon + English VERSIONINFO metadata)
//! using the Windows SDK resource compiler (rc.exe).

use std::path::{Path, PathBuf};
use std::process::Command;

fn find_rc_exe() -> Option<PathBuf> {
    if Command::new("rc.exe").arg("/?").output().is_ok() {
        return Some(PathBuf::from("rc.exe"));
    }
    let kits = PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(&kits)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.join("x64").join("rc.exe").is_file())
        .collect();
    versions.sort();
    versions.pop().map(|v| v.join("x64").join("rc.exe"))
}

fn find_winver_include_dirs() -> Vec<PathBuf> {
    let kits_inc = PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\Include");
    let Ok(rd) = std::fs::read_dir(&kits_inc) else {
        return Vec::new();
    };
    let mut versions: Vec<PathBuf> = rd
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.join("um").join("winver.h").is_file())
        .collect();
    versions.sort();
    if let Some(latest) = versions.pop() {
        vec![latest.join("um"), latest.join("shared")]
    } else {
        Vec::new()
    }
}

fn compile_resources(manifest_dir: &Path) {
    let Ok(out_dir) = std::env::var("OUT_DIR") else {
        return;
    };
    let Some(rc_exe) = find_rc_exe() else {
        println!("cargo:warning=rc.exe not found; skipping VERSIONINFO and icon resource");
        return;
    };
    let rc_path = manifest_dir.join("res").join("app.rc");
    let res_out = PathBuf::from(out_dir).join("app.res");

    let mut cmd = Command::new(rc_exe);
    cmd.arg("/nologo").arg("/fo").arg(&res_out);
    for inc in find_winver_include_dirs() {
        cmd.arg("/I").arg(inc);
    }
    cmd.arg(&rc_path);

    match cmd.output() {
        Ok(out) if out.status.success() => {
            println!("cargo:rustc-link-arg-bins={}", res_out.display());
        }
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let stdout = String::from_utf8_lossy(&out.stdout);
            println!("cargo:warning=rc.exe failed: {stdout} {stderr}");
        }
        Err(e) => {
            println!("cargo:warning=failed to run rc.exe: {e}");
        }
    }
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=res/app.manifest");
    println!("cargo:rerun-if-changed=res/app.rc");
    println!("cargo:rerun-if-changed=res/app.ico");

    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_env != "msvc" {
        println!("cargo:warning=Non-MSVC target: skipping Windows manifest and resources.");
        return;
    }

    let Ok(dir) = std::env::var("CARGO_MANIFEST_DIR") else {
        println!("cargo:warning=CARGO_MANIFEST_DIR unavailable; skipping manifest.");
        return;
    };
    let manifest_dir = PathBuf::from(dir);
    let manifest = manifest_dir.join("res").join("app.manifest");

    compile_resources(&manifest_dir);

    // Embed manifest only for the main binary (not test harness).
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}", manifest.display());
    println!("cargo:rustc-link-arg-bins=/MANIFESTUAC:NO");
}
