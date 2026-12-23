//! Geometri tombol, kotak sensor mouse 1:1, handle resize, dan Smart Position (snap sejajar & gap).
//! Logika murni (tanpa Win32) agar bisa diuji penuh dengan unit test.

use crate::config::{Config, CustomKey, ItemRef, MousePadConfig, WasdGroup};
use crate::keys::KeyId;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RectI {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl RectI {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    pub fn right(&self) -> i32 {
        self.x.saturating_add(self.w)
    }
    pub fn bottom(&self) -> i32 {
        self.y.saturating_add(self.h)
    }
    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && py >= self.y && px < self.right() && py < self.bottom()
    }
    pub fn intersects(&self, o: &RectI) -> bool {
        self.x < o.right() && o.x < self.right() && self.y < o.bottom() && o.y < self.bottom()
    }
    pub fn union(&self, o: &RectI) -> RectI {
        let x = self.x.min(o.x);
        let y = self.y.min(o.y);
        RectI {
            x,
            y,
            w: self.right().max(o.right()).saturating_sub(x),
            h: self.bottom().max(o.bottom()).saturating_sub(y),
        }
    }
    pub fn inflate(&self, d: i32) -> RectI {
        RectI {
            x: self.x.saturating_sub(d),
            y: self.y.saturating_sub(d),
            w: self.w.saturating_add(d.saturating_mul(2)).max(0),
            h: self.h.saturating_add(d.saturating_mul(2)).max(0),
        }
    }
    pub fn offset(&self, dx: i32, dy: i32) -> RectI {
        RectI {
            x: self.x.saturating_add(dx),
            y: self.y.saturating_add(dy),
            ..*self
        }
    }
    pub fn center(&self) -> (i32, i32) {
        (self.x.saturating_add(self.w / 2), self.y.saturating_add(self.h / 2))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyBox {
    pub item: ItemRef,
    pub key: KeyId,
    pub rect: RectI,
}

/// Garis panduan visual untuk Smart Position (koordinat layar fisik).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SnapGuide {
    /// `true` = garis vertikal pada `x = coord` dari `y = start..=end`.
    /// `false` = garis horizontal pada `y = coord` dari `x = start..=end`.
    pub vertical: bool,
    pub coord: i32,
    pub start: i32,
    pub end: i32,
    /// `true` = indikator jarak/gap sama (bukan garis tepi sejajar).
    pub is_gap: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapResult {
    pub pos: [i32; 2],
    pub guides: Vec<SnapGuide>,
}

/// DIP -> piksel fisik.
pub fn px(dip: f32, scale: f32) -> i32 {
    let v = (dip * scale).round();
    if v.is_finite() {
        (v.clamp(1.0, 100_000.0)) as i32
    } else {
        1
    }
}

fn wasd_metrics(g: &WasdGroup, scale: f32) -> (i32, i32, i32, i32) {
    let [x, y] = g.pos.unwrap_or([0, 0]);
    let u = px(g.key_size, scale);
    let gap = if g.gap <= 0.0 { 0 } else { px(g.gap, scale) };
    (x, y, u, gap)
}

/// Susunan segitiga terbalik: W di atas tengah, A S D di bawah.
pub fn wasd_rects(g: &WasdGroup, scale: f32) -> [KeyBox; 4] {
    let (x, y, u, gap) = wasd_metrics(g, scale);
    let step = u + gap;
    let mk = |key, rx, ry| KeyBox {
        item: ItemRef::Wasd,
        key,
        rect: RectI::new(rx, ry, u, u),
    };
    [
        mk(KeyId::W, x + step, y),
        mk(KeyId::A, x, y + step),
        mk(KeyId::S, x + step, y + step),
        mk(KeyId::D, x + 2 * step, y + step),
    ]
}

pub fn wasd_bounds(g: &WasdGroup, scale: f32) -> RectI {
    let (x, y, u, gap) = wasd_metrics(g, scale);
    RectI::new(x, y, 3 * u + 2 * gap, 2 * u + gap)
}

pub fn custom_rect(k: &CustomKey, scale: f32) -> RectI {
    let [x, y] = k.pos.unwrap_or([0, 0]);
    RectI::new(x, y, px(k.width, scale), px(k.height, scale))
}

pub fn mousepad_rect(m: &MousePadConfig, scale: f32) -> Option<RectI> {
    if !m.enabled {
        return None;
    }
    let [x, y] = m.pos.unwrap_or([0, 0]);
    let s = px(m.size, scale);
    Some(RectI::new(x, y, s, s))
}

pub fn key_boxes(cfg: &Config, scale: f32) -> Vec<KeyBox> {
    let mut v = Vec::with_capacity(4 + cfg.keys.len());
    v.extend_from_slice(&wasd_rects(&cfg.wasd, scale));
    for (i, k) in cfg.keys.iter().enumerate() {
        v.push(KeyBox {
            item: ItemRef::Custom(i),
            key: k.code,
            rect: custom_rect(k, scale),
        });
    }
    v
}

pub fn item_rect(cfg: &Config, item: ItemRef, scale: f32) -> Option<RectI> {
    match item {
        ItemRef::Wasd => Some(wasd_bounds(&cfg.wasd, scale)),
        ItemRef::Custom(i) => cfg.keys.get(i).map(|k| custom_rect(k, scale)),
        ItemRef::MousePad => mousepad_rect(&cfg.mouse_pad, scale),
    }
}

/// Semua kotak item lain (tidak termasuk `exclude`) untuk Smart Position / resize snap.
pub fn other_item_rects(cfg: &Config, exclude: ItemRef, scale: f32) -> Vec<RectI> {
    let mut out = Vec::with_capacity(cfg.keys.len() + 2);
    if exclude != ItemRef::Wasd {
        out.push(wasd_bounds(&cfg.wasd, scale));
    }
    for (i, k) in cfg.keys.iter().enumerate() {
        if exclude != ItemRef::Custom(i) {
            out.push(custom_rect(k, scale));
        }
    }
    if exclude != ItemRef::MousePad {
        if let Some(r) = mousepad_rect(&cfg.mouse_pad, scale) {
            out.push(r);
        }
    }
    out
}

/// Kotak handle resize di sudut kanan-bawah item terpilih (mode edit).
pub fn resize_handle_rect(item: RectI, scale: f32) -> RectI {
    let pad = px(4.0, scale);
    let side = px(12.0, scale).max(10);
    RectI::new(
        item.right() + pad - side / 2,
        item.bottom() + pad - side / 2,
        side,
        side,
    )
}

pub fn hit_resize_handle(
    cfg: &Config,
    scale: f32,
    selected: Option<ItemRef>,
    x: i32,
    y: i32,
) -> Option<ItemRef> {
    let item = selected?;
    let rect = item_rect(cfg, item, scale)?;
    if resize_handle_rect(rect, scale).inflate(px(2.0, scale)).contains(x, y) {
        Some(item)
    } else {
        None
    }
}

/// Item di bawah titik layar. MousePad & tombol tambahan (digambar terakhir) diprioritaskan.
pub fn hit_test(cfg: &Config, scale: f32, x: i32, y: i32) -> Option<(ItemRef, Option<KeyId>)> {
    if let Some(mp) = mousepad_rect(&cfg.mouse_pad, scale) {
        if mp.contains(x, y) {
            return Some((ItemRef::MousePad, None));
        }
    }
    let boxes = key_boxes(cfg, scale);
    if let Some(b) = boxes.iter().rev().find(|b| b.rect.contains(x, y)) {
        return Some((b.item, Some(b.key)));
    }
    if wasd_bounds(&cfg.wasd, scale).contains(x, y) {
        return Some((ItemRef::Wasd, None));
    }
    None
}

/// Ukuran (width, height) dalam DIP milik tombol terdekat dari `item` (untuk aksi "Samakan ukuran").
pub fn nearest_other_key_dip(cfg: &Config, item: ItemRef, scale: f32) -> Option<(f32, f32)> {
    let me = item_rect(cfg, item, scale)?;
    let (mx, my) = me.center();
    let mut best: Option<(i64, f32, f32)> = None;

    let mut consider = |r: RectI, w_dip: f32, h_dip: f32| {
        let (cx, cy) = r.center();
        let dx = i64::from(cx) - i64::from(mx);
        let dy = i64::from(cy) - i64::from(my);
        let d2 = dx * dx + dy * dy;
        if best.map_or(true, |(bd, _, _)| d2 < bd) {
            best = Some((d2, w_dip, h_dip));
        }
    };

    if item != ItemRef::Wasd {
        consider(
            wasd_bounds(&cfg.wasd, scale),
            cfg.wasd.key_size,
            cfg.wasd.key_size,
        );
    }
    for (i, k) in cfg.keys.iter().enumerate() {
        if item != ItemRef::Custom(i) {
            consider(custom_rect(k, scale), k.width, k.height);
        }
    }
    best.map(|(_, w, h)| (w, h))
}

/// Lebar bawaan tombol baru relatif terhadap tingginya.
pub fn default_width_factor(key: KeyId) -> f32 {
    match key.0 {
        0x39 => 4.0,                              // Space
        0x2A | 0x36 | 0x1C | 0x0E => 2.0,         // Shift, Enter, Backspace
        0x0F | 0x3A | 0x1D | 0xE01D => 1.5,       // Tab, Caps, Ctrl
        0x38 | 0xE038 | 0xE05B | 0xE05C => 1.25,  // Alt, Win
        0xF001 | 0xF002 => 1.25,                  // LMB, RMB
        _ => 1.0,
    }
}

// ---------------------------------------------------------------------------
// Smart Position: snap sejajar tepi/tengah + samakan gap antar tombol
// ---------------------------------------------------------------------------

fn overlap_1d(a0: i32, a1: i32, b0: i32, b1: i32) -> bool {
    a0 < b1 && b0 < a1
}

/// Menemukan gap horizontal/vertikal yang sudah terbentuk antar pasangan tombol tetangga
/// (sehingga saat menaruh tombol ketiga di sampingnya, jaraknya otomatis sama persis).
fn collect_neighbor_gaps(others: &[RectI], horizontal: bool, max_gap: i32) -> Vec<(usize, i32)> {
    let mut out = Vec::new();
    for (i, a) in others.iter().enumerate() {
        let mut nearest_left: Option<i32> = None;
        let mut nearest_right: Option<i32> = None;
        for (j, b) in others.iter().enumerate() {
            if i == j {
                continue;
            }
            let aligned = if horizontal {
                overlap_1d(a.y, a.bottom(), b.y, b.bottom())
            } else {
                overlap_1d(a.x, a.right(), b.x, b.right())
            };
            if !aligned {
                continue;
            }
            let (g_after, g_before) = if horizontal {
                (
                    i64::from(b.x) - i64::from(a.right()),
                    i64::from(a.x) - i64::from(b.right()),
                )
            } else {
                (
                    i64::from(b.y) - i64::from(a.bottom()),
                    i64::from(a.y) - i64::from(b.bottom()),
                )
            };
            let max_g = i64::from(max_gap);
            if (0..=max_g).contains(&g_after) {
                let g = g_after as i32;
                if nearest_right.map_or(true, |cur| g < cur) {
                    nearest_right = Some(g);
                }
            }
            if (0..=max_g).contains(&g_before) {
                let g = g_before as i32;
                if nearest_left.map_or(true, |cur| g < cur) {
                    nearest_left = Some(g);
                }
            }
        }
        if let Some(g) = nearest_left {
            out.push((i, g));
        }
        if let Some(g) = nearest_right {
            if nearest_left != Some(g) {
                out.push((i, g));
            }
        }
    }
    out
}

/// Menghitung posisi snap terbaik untuk `moving` relatif terhadap item lain (`others`),
/// sekaligus garis panduan visualnya.
pub fn snap_position(
    moving: RectI,
    others: &[RectI],
    default_gap: i32,
    threshold: i32,
) -> SnapResult {
    let threshold = threshold.max(1);
    let default_gap = default_gap.max(0);
    let max_neighbor_gap = (moving.w.max(moving.h) * 2).max(160);

    let h_gaps = collect_neighbor_gaps(others, true, max_neighbor_gap);
    let v_gaps = collect_neighbor_gaps(others, false, max_neighbor_gap);

    let mut best_x: Option<(u32, i32, SnapGuide)> = None; // (dist, snapped_x, guide)
    let mut best_y: Option<(u32, i32, SnapGuide)> = None; // (dist, snapped_y, guide)
    let thresh_u = threshold as u32;

    let mut try_x = |candidate_x: i32, guide: SnapGuide| {
        let dist = candidate_x.abs_diff(moving.x);
        if dist <= thresh_u && best_x.map_or(true, |(bd, _, _)| dist < bd) {
            best_x = Some((dist, candidate_x, guide));
        }
    };
    let mut try_y = |candidate_y: i32, guide: SnapGuide| {
        let dist = candidate_y.abs_diff(moving.y);
        if dist <= thresh_u && best_y.map_or(true, |(bd, _, _)| dist < bd) {
            best_y = Some((dist, candidate_y, guide));
        }
    };

    for (idx, o) in others.iter().enumerate() {
        let y_min = moving.y.min(o.y);
        let y_max = moving.bottom().max(o.bottom());
        let x_min = moving.x.min(o.x);
        let x_max = moving.right().max(o.right());

        // 1. Sejajar X (kiri, kanan, tengah).
        try_x(
            o.x,
            SnapGuide { vertical: true, coord: o.x, start: y_min, end: y_max, is_gap: false },
        );
        try_x(
            o.right().saturating_sub(moving.w),
            SnapGuide {
                vertical: true,
                coord: o.right(),
                start: y_min,
                end: y_max,
                is_gap: false,
            },
        );
        let ocx = o.x.saturating_add(o.w / 2);
        try_x(
            ocx.saturating_sub(moving.w / 2),
            SnapGuide { vertical: true, coord: ocx, start: y_min, end: y_max, is_gap: false },
        );

        // 2. Sejajar Y (atas, bawah, tengah).
        try_y(
            o.y,
            SnapGuide { vertical: false, coord: o.y, start: x_min, end: x_max, is_gap: false },
        );
        try_y(
            o.bottom().saturating_sub(moving.h),
            SnapGuide {
                vertical: false,
                coord: o.bottom(),
                start: x_min,
                end: x_max,
                is_gap: false,
            },
        );
        let ocy = o.y.saturating_add(o.h / 2);
        try_y(
            ocy.saturating_sub(moving.h / 2),
            SnapGuide { vertical: false, coord: ocy, start: x_min, end: x_max, is_gap: false },
        );

        // 3. Samakan gap horizontal bila satu baris (overlap secara Y).
        if overlap_1d(
            moving.y.saturating_sub(threshold),
            moving.bottom().saturating_add(threshold),
            o.y,
            o.bottom(),
        ) {
            let y0 = i64::from(moving.y.max(o.y));
            let y1 = i64::from(moving.bottom().min(o.bottom()));
            let mid_y = ((y0 + y1) / 2) as i32;
            let mut try_h_gap = |gap: i32| {
                let rx = o.right().saturating_add(gap);
                try_x(
                    rx,
                    SnapGuide {
                        vertical: false,
                        coord: mid_y,
                        start: o.right(),
                        end: rx,
                        is_gap: true,
                    },
                );
                let lx = o.x.saturating_sub(gap).saturating_sub(moving.w);
                try_x(
                    lx,
                    SnapGuide {
                        vertical: false,
                        coord: mid_y,
                        start: lx.saturating_add(moving.w),
                        end: o.x,
                        is_gap: true,
                    },
                );
            };
            try_h_gap(default_gap);
            for &(gi, g) in &h_gaps {
                if gi == idx {
                    try_h_gap(g);
                }
            }
        }

        // 4. Samakan gap vertikal bila satu kolom (overlap secara X).
        if overlap_1d(
            moving.x.saturating_sub(threshold),
            moving.right().saturating_add(threshold),
            o.x,
            o.right(),
        ) {
            let x0 = i64::from(moving.x.max(o.x));
            let x1 = i64::from(moving.right().min(o.right()));
            let mid_x = ((x0 + x1) / 2) as i32;
            let mut try_v_gap = |gap: i32| {
                let by = o.bottom().saturating_add(gap);
                try_y(
                    by,
                    SnapGuide {
                        vertical: true,
                        coord: mid_x,
                        start: o.bottom(),
                        end: by,
                        is_gap: true,
                    },
                );
                let ty = o.y.saturating_sub(gap).saturating_sub(moving.h);
                try_y(
                    ty,
                    SnapGuide {
                        vertical: true,
                        coord: mid_x,
                        start: ty.saturating_add(moving.h),
                        end: o.y,
                        is_gap: true,
                    },
                );
            };
            try_v_gap(default_gap);
            for &(gi, g) in &v_gaps {
                if gi == idx {
                    try_v_gap(g);
                }
            }
        }
    }

    let final_x = best_x.map_or(moving.x, |(_, x, _)| x);
    let final_y = best_y.map_or(moving.y, |(_, y, _)| y);
    let mut guides = Vec::with_capacity(2);
    if let Some((_, _, g)) = best_x {
        guides.push(g);
    }
    if let Some((_, _, g)) = best_y {
        guides.push(g);
    }
    SnapResult {
        pos: [final_x, final_y],
        guides,
    }
}

/// Menyamakan lebar/tinggi saat user drag handle resize jika mendekati ukuran item lain.
/// Mengembalikan `(w_snapped, h_snapped, matched_w, matched_h)`.
pub fn snap_size(
    raw_w: i32,
    raw_h: i32,
    others: &[RectI],
    wasd_unit: i32,
    threshold: i32,
) -> (i32, i32, bool, bool) {
    let thresh_u = threshold.max(1) as u32;
    let mut best_w: Option<(u32, i32)> = None;
    let mut best_h: Option<(u32, i32)> = None;

    let mut check_w = |cand: i32| {
        let d = cand.abs_diff(raw_w);
        if d <= thresh_u && best_w.map_or(true, |(bd, _)| d < bd) {
            best_w = Some((d, cand));
        }
    };
    let mut check_h = |cand: i32| {
        let d = cand.abs_diff(raw_h);
        if d <= thresh_u && best_h.map_or(true, |(bd, _)| d < bd) {
            best_h = Some((d, cand));
        }
    };

    check_w(wasd_unit);
    check_h(wasd_unit);
    for o in others {
        check_w(o.w);
        check_h(o.h);
    }

    (
        best_w.map_or(raw_w, |(_, v)| v),
        best_h.map_or(raw_h, |(_, v)| v),
        best_w.is_some(),
        best_h.is_some(),
    )
}

/// Mencari tempat kosong untuk tombol baru di dekat `anchor` dalam area kerja `work`.
pub fn find_free_spot(
    occupied: &[RectI],
    anchor: RectI,
    w: i32,
    h: i32,
    gap: i32,
    work: RectI,
) -> [i32; 2] {
    let w = w.max(1);
    let h = h.max(1);
    let gap = gap.max(0);
    let step_x = (w / 2).max(gap).max(1);
    let fits = |r: &RectI| {
        let probe = r.inflate((gap - 1).max(0));
        r.x >= work.x
            && r.y >= work.y
            && r.right() <= work.right()
            && r.bottom() <= work.bottom()
            && !occupied.iter().any(|o| o.intersects(&probe))
    };
    for row in 0..24i32 {
        let level = (row + 1) / 2;
        let y = if row == 0 {
            anchor.bottom() - h
        } else if row % 2 == 1 {
            anchor.bottom() + gap + (level - 1) * (h + gap)
        } else {
            anchor.y - gap - h - (level - 1) * (h + gap)
        };
        let mut x = if row == 0 { anchor.right() + gap } else { anchor.x };
        let mut guard = 0;
        while x.saturating_add(w) <= work.right() && guard < 2000 {
            let r = RectI::new(x, y, w, h);
            if fits(&r) {
                return [x, y];
            }
            x += step_x;
            guard += 1;
        }
    }
    [work.x + gap, work.y + gap]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg_at(x: i32, y: i32) -> Config {
        let mut c = Config::default();
        c.wasd.pos = Some([x, y]);
        c.wasd.key_size = 50.0;
        c.wasd.gap = 10.0;
        c
    }

    #[test]
    fn wasd_is_inverted_triangle() {
        let c = cfg_at(100, 100);
        let r = wasd_rects(&c.wasd, 1.0);
        let (w, a, s, d) = (r[0].rect, r[1].rect, r[2].rect, r[3].rect);
        assert_eq!(r[0].key, KeyId::W);
        assert_eq!(w.x, s.x);
        assert!(w.bottom() <= s.y);
        assert_eq!(a.y, s.y);
        assert_eq!(s.y, d.y);
        assert!(a.right() <= s.x && s.right() <= d.x);
        assert_eq!(wasd_bounds(&c.wasd, 1.0), RectI::new(100, 100, 170, 110));
    }

    #[test]
    fn wasd_scales_together_with_dpi() {
        let c = cfg_at(0, 0);
        let r1 = wasd_bounds(&c.wasd, 1.0);
        let r2 = wasd_bounds(&c.wasd, 2.0);
        assert_eq!(r2.w, r1.w * 2);
        assert_eq!(r2.h, r1.h * 2);
        assert_eq!((r2.x, r2.y), (r1.x, r1.y));
    }

    #[test]
    fn hit_test_prefers_mousepad_and_custom_keys() {
        let mut c = cfg_at(0, 0);
        c.add_key(KeyId::SPACE, "Space", 50.0, 50.0).unwrap();
        c.keys[0].pos = Some([60, 0]);
        c.mouse_pad.enabled = true;
        c.mouse_pad.pos = Some([300, 300]);
        c.mouse_pad.size = 100.0;
        assert_eq!(hit_test(&c, 1.0, 350, 350), Some((ItemRef::MousePad, None)));
        assert_eq!(hit_test(&c, 1.0, 70, 10), Some((ItemRef::Custom(0), Some(KeyId::SPACE))));
        assert_eq!(hit_test(&c, 1.0, 10, 70), Some((ItemRef::Wasd, Some(KeyId::A))));
        assert_eq!(hit_test(&c, 1.0, 55, 65), Some((ItemRef::Wasd, None)));
        assert_eq!(hit_test(&c, 1.0, 500, 500), None);
    }

    #[test]
    fn smart_snap_aligns_edges_and_dynamic_neighbor_gap() {
        // Q di x=100..150, E di x=170..220 -> gap terdeteksi = 20 px.
        let q = RectI::new(100, 100, 50, 50);
        let e = RectI::new(170, 100, 50, 50);
        // Drag X mendekati kanan E dengan gap ~17 px dan sedikit miring y=104.
        let x_drag = RectI::new(237, 104, 50, 50);
        let res = snap_position(x_drag, &[q, e], 6, 8);
        assert_eq!(res.pos, [240, 100], "harus snap ke gap 20 px dan sejajar y=100");
        assert!(res.guides.iter().any(|g| g.is_gap), "harus ada panduan gap");
        assert!(res.guides.iter().any(|g| !g.is_gap), "harus ada panduan sejajar");
    }

    #[test]
    fn smart_snap_size_matches_other_keys() {
        let others = [RectI::new(0, 0, 80, 56)];
        let (w, h, mw, mh) = snap_size(77, 59, &others, 50, 6);
        assert_eq!((w, h, mw, mh), (80, 56, true, true));
        let (w2, h2, mw2, mh2) = snap_size(120, 120, &others, 50, 6);
        assert_eq!((w2, h2, mw2, mh2), (120, 120, false, false));
    }

    #[test]
    fn free_spot_does_not_overlap() {
        let work = RectI::new(0, 0, 1920, 1040);
        let anchor = RectI::new(40, 800, 180, 120);
        let mut occupied = vec![anchor];
        for _ in 0..30 {
            let [x, y] = find_free_spot(&occupied, anchor, 56, 56, 8, work);
            let r = RectI::new(x, y, 56, 56);
            assert!(occupied.iter().all(|o| !o.intersects(&r)), "{r:?} menimpa");
            assert!(r.x >= work.x && r.right() <= work.right());
            assert!(r.y >= work.y && r.bottom() <= work.bottom());
            occupied.push(r);
        }
    }

    #[test]
    fn rect_helpers() {
        let a = RectI::new(0, 0, 10, 10);
        let b = RectI::new(20, 5, 10, 10);
        assert_eq!(a.union(&b), RectI::new(0, 0, 30, 15));
        assert!(!a.intersects(&b));
        assert!(a.inflate(6).intersects(&b.inflate(6)));
        assert!(a.contains(0, 0) && !a.contains(10, 10));
        assert_eq!(a.center(), (5, 5));
    }
}
