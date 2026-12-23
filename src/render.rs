//! Menggambar overlay ke pixmap tiny-skia (RGBA premultiplied):
//! tombol WASD/tambahan, kotak sensor mouse 1:1 + cursor trail, bingkai edit,
//! handle resize, dan garis panduan Smart Position.

use tiny_skia::{
    BlendMode, Color, FillRule, FilterQuality, LineCap, LineJoin, Paint, Path, PathBuilder,
    Pixmap, PixmapPaint, Stroke, StrokeDash, Transform,
};

use crate::config::{Config, ItemRef, KeyVisual};
use crate::images::ImageCache;
use crate::keys::KeyId;
use crate::keystate::KeyTracker;
use crate::layout::{self, px, RectI, SnapGuide};
use crate::mousepad::{MousePadState, TRAIL_LIFE_MS};
use crate::text::TextRenderer;

/// Batas luas frame (~128 MB RGBA) agar tombol yang tersebar sangat jauh tidak menghabiskan RAM.
pub const MAX_FRAME_PIXELS: u64 = 32 * 1024 * 1024;

pub struct Banner<'a> {
    pub text: &'a str,
    pub alert: bool,
}

pub struct Scene<'a> {
    pub cfg: &'a Config,
    pub scale: f32,
    pub edit: bool,
    pub selected: Option<ItemRef>,
    pub guides: &'a [SnapGuide],
    pub banner: Option<Banner<'a>>,
    pub keys: &'a KeyTracker,
    pub active_wheel_key: Option<KeyId>,
    pub mouse_pad: &'a MousePadState,
    pub now_ms: u64,
}

/// Menggambar scene ke `slot` (dipakai ulang bila ukurannya sama).
/// Mengembalikan posisi kiri-atas jendela dalam koordinat layar.
pub fn draw_scene(
    scene: &Scene<'_>,
    text: &mut TextRenderer,
    images: &ImageCache,
    slot: &mut Option<Pixmap>,
) -> Option<[i32; 2]> {
    let s = scene.scale;
    let boxes = layout::key_boxes(scene.cfg, s);
    let group = layout::wasd_bounds(&scene.cfg.wasd, s);
    let mp_rect = layout::mousepad_rect(&scene.cfg.mouse_pad, s);

    let mut content = boxes.iter().fold(group, |acc, b| acc.union(&b.rect));
    if let Some(mp) = mp_rect {
        content = content.union(&mp);
    }

    let pad = if scene.edit { px(16.0, s) } else { px(8.0, s) };
    let mut frame = content.inflate(pad);
    let banner_h = px(30.0, s);
    let banner_px = 13.0 * s;
    if let Some(b) = &scene.banner {
        let need = text.measure(b.text, banner_px).ceil() as i32 + px(32.0, s);
        frame.y -= banner_h;
        frame.h += banner_h;
        if need > frame.w {
            let extra = need - frame.w;
            frame.x -= extra / 2;
            frame.w = need;
        }
    }

    let w = frame.w.max(1) as u32;
    let h = frame.h.max(1) as u32;
    if u64::from(w) * u64::from(h) > MAX_FRAME_PIXELS {
        log_error!("area overlay {w}x{h} terlalu besar; dekatkan posisi tombol");
        return None;
    }
    let reuse = matches!(slot, Some(p) if p.width() == w && p.height() == h);
    if !reuse {
        *slot = None; // lepas buffer lama dulu agar puncak memori rendah
        *slot = Pixmap::new(w, h);
    }
    let pm = slot.as_mut()?;
    pm.fill(Color::TRANSPARENT);

    let (ox, oy) = (frame.x, frame.y);
    let (wf, hf) = (w as f32, h as f32);

    if scene.edit {
        // Latar semi-transparan: membuat seluruh area bisa diklik di mode edit.
        let r = px(10.0, s) as f32;
        fill_rrect(pm, 0.0, 0.0, wf, hf, r, [16, 20, 28, 110]);
        stroke_rrect(
            pm,
            1.0,
            1.0,
            wf - 2.0,
            hf - 2.0,
            r,
            [255, 200, 70, 220],
            1.5 * s,
            Some(6.0 * s),
        );
    }

    if let Some(b) = &scene.banner {
        let m = px(4.0, s) as f32;
        let bh = banner_h as f32;
        let bg = if b.alert {
            [140, 28, 28, 235]
        } else {
            [0, 0, 0, 205]
        };
        fill_rrect(pm, m, m, wf - 2.0 * m, bh - m, px(6.0, s) as f32, bg);
        text.draw_centered(
            pm,
            b.text,
            wf / 2.0,
            m + (bh - m) / 2.0,
            banner_px,
            [255, 255, 255],
            1.0,
        );
    }

    if scene.edit {
        draw_item_frame(pm, group.offset(-ox, -oy), s, scene.selected == Some(ItemRef::Wasd));
    }

    for b in &boxes {
        let Some(visual) = scene.cfg.visual(b.item, b.key) else {
            continue;
        };
        let opacity = scene.cfg.item_opacity(b.item);
        let pressed = scene.keys.is_pressed(b.key);
        let wheel_active = scene.active_wheel_key == Some(b.key);
        let rect = b.rect.offset(-ox, -oy);
        if scene.edit && matches!(b.item, ItemRef::Custom(_)) {
            draw_item_frame(pm, rect, s, scene.selected == Some(b.item));
        }
        draw_key(
            pm,
            text,
            images,
            visual,
            rect,
            pressed || wheel_active,
            pressed,
            opacity,
            s,
        );
        // Di mode edit, tampilkan lencana kecil "W1", "W2", ... pada tombol yang terhubung VSWC.
        if scene.edit {
            if let ItemRef::Custom(idx) = b.item {
                if let Some(slot) = scene.cfg.keys.get(idx).and_then(|k| k.wheel_slot) {
                    draw_wheel_badge(pm, text, rect, slot, s);
                }
            }
        }
    }

    if let Some(mp) = mp_rect {
        let rect = mp.offset(-ox, -oy);
        if scene.edit {
            draw_item_frame(pm, rect, s, scene.selected == Some(ItemRef::MousePad));
        }
        draw_mousepad(
            pm,
            rect,
            scene.mouse_pad,
            scene.cfg.mouse_pad.opacity,
            scene.now_ms,
            s,
        );
    }

    // Garis panduan Smart Position (sejajar & gap sama) saat drag.
    if scene.edit && !scene.guides.is_empty() {
        draw_snap_guides(pm, scene.guides, ox, oy, s);
    }

    // Handle resize di sudut kanan-bawah item terpilih.
    if scene.edit {
        if let Some(sel) = scene.selected {
            if let Some(r) = layout::item_rect(scene.cfg, sel, s) {
                let handle = layout::resize_handle_rect(r, s).offset(-ox, -oy);
                draw_resize_handle(pm, handle, s);
            }
        }
    }

    Some([ox, oy])
}

fn alpha(base: u8, op: f32) -> u8 {
    (f32::from(base) * op).round().clamp(0.0, 255.0) as u8
}

#[allow(clippy::too_many_arguments)]
fn draw_key(
    pm: &mut Pixmap,
    text: &mut TextRenderer,
    images: &ImageCache,
    visual: &KeyVisual,
    rect: RectI,
    lit: bool,
    depressed: bool,
    opacity: f32,
    s: f32,
) {
    let op = opacity.clamp(0.0, 1.0);
    let normal_img = visual.image_normal.as_deref().and_then(|n| images.get(n));
    let pressed_img = visual.image_pressed.as_deref().and_then(|n| images.get(n));
    let depth = px(3.0, s) as f32;
    let dy = if depressed { depth } else { 0.0 };
    let (x, y, w, h) = (rect.x as f32, rect.y as f32, rect.w as f32, rect.h as f32);
    let radius = w.min(h) * 0.18;

    if lit {
        if let Some(img) = pressed_img {
            draw_image(pm, img, x, y, w, h, op);
            return;
        }
        if let Some(img) = normal_img {
            draw_image(pm, img, x, y + dy, w, h, op);
            fill_rrect(pm, x, y + dy, w, h, radius, [90, 210, 255, alpha(75, op)]);
            stroke_rrect(
                pm,
                x + 0.75,
                y + dy + 0.75,
                w - 1.5,
                h - 1.5,
                radius,
                [90, 220, 255, alpha(230, op)],
                2.0 * s,
                None,
            );
            return;
        }
    } else if let Some(img) = normal_img {
        draw_image(pm, img, x, y, w, h, op);
        return;
    }

    fill_rrect(pm, x, y + depth, w, h, radius, [8, 10, 14, alpha(190, op)]);
    let (face_y, fill, border, label_rgb) = if lit {
        (
            y + dy,
            [90, 200, 255, alpha(240, op)],
            [255, 255, 255, alpha(235, op)],
            [12, 18, 28],
        )
    } else {
        (
            y,
            [36, 39, 48, alpha(215, op)],
            [255, 255, 255, alpha(90, op)],
            [242, 244, 248],
        )
    };
    if lit {
        stroke_rrect(
            pm,
            x - 1.0,
            face_y - 1.0,
            w + 2.0,
            h + 2.0,
            radius + 1.0,
            [90, 200, 255, alpha(110, op)],
            4.0 * s,
            None,
        );
    }
    fill_rrect(pm, x, face_y, w, h, radius, fill);
    stroke_rrect(
        pm,
        x + 0.75,
        face_y + 0.75,
        w - 1.5,
        h - 1.5,
        radius,
        border,
        1.5 * s,
        None,
    );

    let label = visual.label.trim();
    if !label.is_empty() {
        let size = text.fit_size(label, w * 0.8, h * 0.42);
        text.draw_centered(pm, label, x + w / 2.0, face_y + h / 2.0, size, label_rgb, op);
    }
}

fn draw_wheel_badge(pm: &mut Pixmap, text: &mut TextRenderer, rect: RectI, slot: u8, s: f32) {
    let badge = format!("W{slot}");
    let bw = (22.0 * s).max(16.0);
    let bh = (15.0 * s).max(12.0);
    let x = rect.x as f32 + 2.0 * s;
    let y = rect.y as f32 + 2.0 * s;
    fill_rrect(pm, x, y, bw, bh, 4.0 * s, [16, 28, 42, 235]);
    stroke_rrect(pm, x, y, bw, bh, 4.0 * s, [90, 220, 255, 240], 1.0 * s, None);
    let fpx = text.fit_size(&badge, bw * 0.85, bh * 0.72);
    text.draw_centered(pm, &badge, x + bw / 2.0, y + bh / 2.0, fpx, [140, 235, 255], 1.0);
}

/// Menggambar kotak 1:1 sensor mouse: latar, crosshair, lingkaran batas, cursor trail garis,
/// dan sensor berbentuk lingkaran menyala.
fn draw_mousepad(
    pm: &mut Pixmap,
    rect: RectI,
    mp: &MousePadState,
    opacity: f32,
    now_ms: u64,
    s: f32,
) {
    let op = opacity.clamp(0.0, 1.0);
    let (x, y, w, h) = (rect.x as f32, rect.y as f32, rect.w as f32, rect.h as f32);
    let side = w.min(h);
    let cx = x + w / 2.0;
    let cy = y + h / 2.0;
    let radius = side * 0.14;
    let depth = px(3.0, s) as f32;

    // Bayangan, latar, dan bingkai kotak 1:1.
    fill_rrect(pm, x, y + depth, w, h, radius, [8, 10, 14, alpha(175, op)]);
    fill_rrect(pm, x, y, w, h, radius, [24, 27, 36, alpha(210, op)]);
    stroke_rrect(
        pm,
        x + 0.75,
        y + 0.75,
        w - 1.5,
        h - 1.5,
        radius,
        [255, 255, 255, alpha(95, op)],
        1.5 * s,
        None,
    );

    // Area gerak sensor (lingkaran radar di dalam kotak 1:1).
    let inner_r = (side * 0.40).max(8.0);
    let pad_line = side * 0.12;
    draw_line(
        pm,
        x + pad_line,
        cy,
        x + w - pad_line,
        cy,
        [255, 255, 255, alpha(32, op)],
        1.0 * s,
    );
    draw_line(
        pm,
        cx,
        y + pad_line,
        cx,
        y + h - pad_line,
        [255, 255, 255, alpha(32, op)],
        1.0 * s,
    );
    stroke_circle(pm, cx, cy, inner_r, [255, 255, 255, alpha(42, op)], 1.0 * s);

    // Cursor trail: rangkaian garis halus yang menebal & makin terang mendekati sensor.
    let trail = mp.trail();
    if trail.len() >= 2 {
        let total = (trail.len() - 1) as f32;
        for i in 0..trail.len() - 1 {
            let p0 = trail[i];
            let p1 = trail[i + 1];
            let age = now_ms.saturating_sub(p1.time_ms) as f32;
            let life = (1.0 - age / TRAIL_LIFE_MS as f32).clamp(0.0, 1.0);
            let prog = (i as f32 + 1.0) / total;
            let t = life * prog;
            if t <= 0.02 {
                continue;
            }
            let x0 = cx + p0.x * inner_r;
            let y0 = cy + p0.y * inner_r;
            let x1 = cx + p1.x * inner_r;
            let y1 = cy + p1.y * inner_r;
            let width = (1.2 + 3.2 * t) * s;
            let a = alpha((220.0 * t).round() as u8, op);
            draw_line(pm, x0, y0, x1, y1, [90, 210, 255, a], width);
        }
    }

    // Sensor mouse berbentuk lingkaran (+ efek glow saat bergerak).
    let (mx, my) = mp.pos();
    let dot_x = cx + mx * inner_r;
    let dot_y = cy + my * inner_r;
    let speed_vis = (mx * mx + my * my).sqrt().clamp(0.0, 1.0);
    let dot_r = (side * 0.065).clamp(4.0 * s, 9.0 * s);

    // Halo lembut di sekitar sensor lingkaran.
    let halo_a = alpha((75.0 + 100.0 * speed_vis).round() as u8, op);
    fill_circle(pm, dot_x, dot_y, dot_r * 1.9, [90, 200, 255, halo_a]);
    // Inti sensor lingkaran.
    fill_circle(pm, dot_x, dot_y, dot_r, [130, 225, 255, alpha(245, op)]);
    fill_circle(pm, dot_x, dot_y, dot_r * 0.5, [255, 255, 255, alpha(245, op)]);
}

fn draw_snap_guides(pm: &mut Pixmap, guides: &[SnapGuide], ox: i32, oy: i32, s: f32) {
    for g in guides {
        let color = if g.is_gap {
            [80, 240, 145, 235]
        } else {
            [70, 215, 255, 225]
        };
        let w = if g.is_gap { 2.0 * s } else { 1.5 * s };
        let cap = 4.0 * s;
        if g.vertical {
            let x = (g.coord - ox) as f32;
            let y0 = (g.start - oy) as f32;
            let y1 = (g.end - oy) as f32;
            draw_line(pm, x, y0, x, y1, color, w);
            if g.is_gap {
                draw_line(pm, x - cap, y0, x + cap, y0, color, w);
                draw_line(pm, x - cap, y1, x + cap, y1, color, w);
            }
        } else {
            let y = (g.coord - oy) as f32;
            let x0 = (g.start - ox) as f32;
            let x1 = (g.end - ox) as f32;
            draw_line(pm, x0, y, x1, y, color, w);
            if g.is_gap {
                draw_line(pm, x0, y - cap, x0, y + cap, color, w);
                draw_line(pm, x1, y - cap, x1, y + cap, color, w);
            }
        }
    }
}

fn draw_resize_handle(pm: &mut Pixmap, rect: RectI, s: f32) {
    let (x, y, w, h) = (rect.x as f32, rect.y as f32, rect.w as f32, rect.h as f32);
    fill_rrect(pm, x, y, w, h, 2.5 * s, [255, 210, 60, 255]);
    stroke_rrect(pm, x, y, w, h, 2.5 * s, [20, 24, 32, 235], 1.2 * s, None);
    // Garis diagonal kecil sebagai penanda tarik-ukuran.
    draw_line(
        pm,
        x + w * 0.3,
        y + h * 0.75,
        x + w * 0.75,
        y + h * 0.3,
        [20, 24, 32, 220],
        1.2 * s,
    );
}

fn draw_item_frame(pm: &mut Pixmap, rect: RectI, s: f32, selected: bool) {
    let r = rect.inflate(px(4.0, s));
    let (x, y, w, h) = (r.x as f32, r.y as f32, r.w as f32, r.h as f32);
    let radius = px(6.0, s) as f32;
    if selected {
        stroke_rrect(pm, x, y, w, h, radius, [255, 210, 60, 255], 2.0 * s, None);
    } else {
        stroke_rrect(pm, x, y, w, h, radius, [255, 255, 255, 150], 1.0 * s, Some(4.0 * s));
    }
}

fn draw_image(pm: &mut Pixmap, img: &Pixmap, x: f32, y: f32, w: f32, h: f32, op: f32) {
    if img.width() == 0 || img.height() == 0 || w <= 0.0 || h <= 0.0 {
        return;
    }
    let sx = w / img.width() as f32;
    let sy = h / img.height() as f32;
    let paint = PixmapPaint {
        opacity: op,
        blend_mode: BlendMode::SourceOver,
        quality: FilterQuality::Bilinear,
    };
    pm.draw_pixmap(0, 0, img.as_ref(), &paint, Transform::from_row(sx, 0.0, 0.0, sy, x, y), None);
}

fn draw_line(pm: &mut Pixmap, x0: f32, y0: f32, x1: f32, y1: f32, rgba: [u8; 4], width: f32) {
    if rgba[3] == 0 {
        return;
    }
    let mut pb = PathBuilder::new();
    pb.move_to(x0, y0);
    pb.line_to(x1, y1);
    let Some(path) = pb.finish() else {
        return;
    };
    let stroke = Stroke {
        width: width.max(0.5),
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    pm.stroke_path(&path, &paint(rgba), &stroke, Transform::identity(), None);
}

fn fill_circle(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, rgba: [u8; 4]) {
    if rgba[3] == 0 || r <= 0.0 {
        return;
    }
    if let Some(path) = PathBuilder::from_circle(cx, cy, r) {
        pm.fill_path(&path, &paint(rgba), FillRule::Winding, Transform::identity(), None);
    }
}

fn stroke_circle(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, rgba: [u8; 4], width: f32) {
    if rgba[3] == 0 || r <= 0.0 {
        return;
    }
    if let Some(path) = PathBuilder::from_circle(cx, cy, r) {
        let stroke = Stroke {
            width: width.max(0.5),
            ..Stroke::default()
        };
        pm.stroke_path(&path, &paint(rgba), &stroke, Transform::identity(), None);
    }
}

fn rrect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    let k = 0.552_284_8 * r;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

fn paint(rgba: [u8; 4]) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(rgba[0], rgba[1], rgba[2], rgba[3]);
    p.anti_alias = true;
    p
}

pub fn fill_rrect(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, rgba: [u8; 4]) {
    if rgba[3] == 0 {
        return;
    }
    if let Some(path) = rrect_path(x, y, w, h, r) {
        pm.fill_path(&path, &paint(rgba), FillRule::Winding, Transform::identity(), None);
    }
}

#[allow(clippy::too_many_arguments)]
pub fn stroke_rrect(
    pm: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    rgba: [u8; 4],
    width: f32,
    dash: Option<f32>,
) {
    if rgba[3] == 0 {
        return;
    }
    let Some(path) = rrect_path(x, y, w, h, r) else {
        return;
    };
    let stroke = Stroke {
        width: width.max(0.5),
        dash: dash.and_then(|d| StrokeDash::new(vec![d.max(1.0), (d * 0.7).max(1.0)], 0.0)),
        ..Stroke::default()
    };
    pm.stroke_path(&path, &paint(rgba), &stroke, Transform::identity(), None);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::KeyId;

    #[test]
    fn scene_renders_and_pressed_changes_pixels() {
        let mut cfg = Config::default();
        cfg.wasd.pos = Some([0, 0]);
        let images = ImageCache::new(std::env::temp_dir());
        let mut text = TextRenderer::new();
        let mut slot = None;
        let mut keys = KeyTracker::new();
        let mp = MousePadState::new();

        let scene = Scene {
            cfg: &cfg,
            scale: 1.0,
            edit: false,
            selected: None,
            guides: &[],
            banner: None,
            keys: &keys,
            active_wheel_key: None,
            mouse_pad: &mp,
            now_ms: 0,
        };
        let origin = draw_scene(&scene, &mut text, &images, &mut slot).unwrap();
        assert_eq!(origin, [-8, -8]);
        let before = slot.as_ref().unwrap().data().to_vec();

        keys.press(KeyId::W, [0x57, 0], 0);
        let scene = Scene {
            cfg: &cfg,
            scale: 1.0,
            edit: false,
            selected: None,
            guides: &[],
            banner: None,
            keys: &keys,
            active_wheel_key: None,
            mouse_pad: &mp,
            now_ms: 0,
        };
        draw_scene(&scene, &mut text, &images, &mut slot).unwrap();
        assert_ne!(before, slot.as_ref().unwrap().data());
    }

    #[test]
    fn mousepad_and_trail_render_visibly() {
        let mut cfg = Config::default();
        cfg.wasd.pos = Some([0, 0]);
        cfg.mouse_pad.enabled = true;
        cfg.mouse_pad.pos = Some([220, 0]);
        let images = ImageCache::new(std::env::temp_dir());
        let mut text = TextRenderer::new();
        let mut slot = None;
        let keys = KeyTracker::new();
        let mut mp = MousePadState::new();
        let scene = Scene {
            cfg: &cfg,
            scale: 1.0,
            edit: false,
            selected: None,
            guides: &[],
            banner: None,
            keys: &keys,
            active_wheel_key: None,
            mouse_pad: &mp,
            now_ms: 100,
        };
        draw_scene(&scene, &mut text, &images, &mut slot).unwrap();
        let idle = slot.as_ref().unwrap().data().to_vec();

        mp.push_raw(90, -50, false);
        mp.tick(116, 1.0);
        let scene = Scene {
            cfg: &cfg,
            scale: 1.0,
            edit: false,
            selected: None,
            guides: &[],
            banner: None,
            keys: &keys,
            active_wheel_key: None,
            mouse_pad: &mp,
            now_ms: 116,
        };
        draw_scene(&scene, &mut text, &images, &mut slot).unwrap();
        assert_ne!(idle, slot.as_ref().unwrap().data(), "gerakan mouse harus mengubah piksel");
    }

    #[test]
    fn missing_image_falls_back_to_box() {
        let mut cfg = Config::default();
        cfg.wasd.pos = Some([0, 0]);
        cfg.wasd.w.image_normal = Some("hilang.png".into());
        let mut images = ImageCache::new(std::env::temp_dir().join("tidak-ada-folder-ini"));
        images.ensure("hilang.png", None);
        let mut text = TextRenderer::new();
        let mut slot = None;
        let keys = KeyTracker::new();
        let mp = MousePadState::new();
        let guide = SnapGuide {
            vertical: true,
            coord: 50,
            start: 0,
            end: 100,
            is_gap: false,
        };
        let scene = Scene {
            cfg: &cfg,
            scale: 1.5,
            edit: true,
            selected: Some(ItemRef::Wasd),
            guides: &[guide],
            banner: Some(Banner {
                text: "uji",
                alert: true,
            }),
            keys: &keys,
            active_wheel_key: None,
            mouse_pad: &mp,
            now_ms: 0,
        };
        assert!(draw_scene(&scene, &mut text, &images, &mut slot).is_some());
        let pm = slot.unwrap();
        assert!(pm.pixels().iter().any(|p| p.alpha() > 0));
    }
}
