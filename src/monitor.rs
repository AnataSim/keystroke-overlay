//! Informasi monitor untuk multi-monitor & pemulihan posisi di luar layar.

use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONULL,
    MONITOR_DEFAULTTOPRIMARY,
};

use crate::layout::RectI;

pub fn point_on_any_monitor(x: i32, y: i32) -> bool {
    // SAFETY: panggilan murni dengan argumen nilai.
    let h = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL) };
    !h.is_invalid()
}

/// Dianggap terlihat bila titik tengahnya berada di salah satu monitor.
pub fn rect_visible(r: &RectI) -> bool {
    let (cx, cy) = r.center();
    point_on_any_monitor(cx, cy)
}

fn work_area_of(h: HMONITOR) -> Option<RectI> {
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: mi adalah struct lokal dengan cbSize benar.
    if unsafe { GetMonitorInfoW(h, &mut mi) }.as_bool() {
        let r = mi.rcWork;
        Some(RectI::new(r.left, r.top, r.right - r.left, r.bottom - r.top))
    } else {
        None
    }
}

/// Area kerja monitor yang memuat titik; monitor utama bila titik di luar layar.
pub fn work_area_near(x: i32, y: i32) -> RectI {
    // SAFETY: panggilan murni dengan argumen nilai.
    let h = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTOPRIMARY) };
    work_area_of(h).unwrap_or(RectI::new(0, 0, 1280, 720))
}

pub fn primary_work_area() -> RectI {
    // Monitor utama selalu memuat titik (0,0).
    work_area_near(0, 0)
}
