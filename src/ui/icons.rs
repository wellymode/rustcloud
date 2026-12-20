//! Unified 16px geometric vector icon set painted directly on `egui::Painter`
//! (1.35px consistent line weight, zero emoji, zero external icon-font bloat).

use egui::{
    pos2, vec2, Align2, Color32, CornerRadius, FontFamily, FontId, Painter, Pos2, Rect, Shape,
    Stroke, StrokeKind,
};

const LINE_STROKE: f32 = 1.35;

/// Minimalist 4-bar architectural waveform brand glyph (matches assets/icon.png).
pub fn draw_brand_mark(p: &Painter, c: Pos2, color: Color32) {
    let heights = [6.0_f32, 12.0, 8.8, 4.6];
    let bar_w = 1.9_f32;
    let gap = 1.6_f32;
    let total_w = 4.0 * bar_w + 3.0 * gap;
    let start_x = c.x - total_w * 0.5 + bar_w * 0.5;
    let rad = CornerRadius::same(1);
    for (i, h) in heights.iter().enumerate() {
        let x = start_x + (i as f32) * (bar_w + gap);
        let rect = Rect::from_center_size(pos2(x, c.y), vec2(bar_w, *h));
        p.rect_filled(rect, rad, color);
    }
}

pub fn draw_play(p: &Painter, c: Pos2, r: f32, color: Color32) {
    let pts = vec![
        pos2(c.x - r * 0.42, c.y - r * 0.72),
        pos2(c.x + r * 0.72, c.y),
        pos2(c.x - r * 0.42, c.y + r * 0.72),
    ];
    p.add(Shape::convex_polygon(pts, color, Stroke::NONE));
}

pub fn draw_pause(p: &Painter, c: Pos2, r: f32, color: Color32) {
    let bar_w = (r * 0.34).max(2.2);
    let h = r * 1.32;
    let gap = r * 0.24;
    let rad = CornerRadius::same(1);
    let left = Rect::from_center_size(pos2(c.x - gap - bar_w * 0.5, c.y), vec2(bar_w, h));
    let right = Rect::from_center_size(pos2(c.x + gap + bar_w * 0.5, c.y), vec2(bar_w, h));
    p.rect_filled(left, rad, color);
    p.rect_filled(right, rad, color);
}

pub fn draw_next(p: &Painter, c: Pos2, r: f32, color: Color32) {
    let pts = vec![
        pos2(c.x - r * 0.65, c.y - r * 0.62),
        pos2(c.x + r * 0.30, c.y),
        pos2(c.x - r * 0.65, c.y + r * 0.62),
    ];
    p.add(Shape::convex_polygon(pts, color, Stroke::NONE));
    let bar = Rect::from_min_max(
        pos2(c.x + r * 0.40, c.y - r * 0.62),
        pos2(c.x + r * 0.66, c.y + r * 0.62),
    );
    p.rect_filled(bar, CornerRadius::same(1), color);
}

pub fn draw_prev(p: &Painter, c: Pos2, r: f32, color: Color32) {
    let pts = vec![
        pos2(c.x + r * 0.65, c.y - r * 0.62),
        pos2(c.x - r * 0.30, c.y),
        pos2(c.x + r * 0.65, c.y + r * 0.62),
    ];
    p.add(Shape::convex_polygon(pts, color, Stroke::NONE));
    let bar = Rect::from_min_max(
        pos2(c.x - r * 0.66, c.y - r * 0.62),
        pos2(c.x - r * 0.40, c.y + r * 0.62),
    );
    p.rect_filled(bar, CornerRadius::same(1), color);
}

/// Crisp geometric shuffle icon (crossing directional paths).
pub fn draw_shuffle(p: &Painter, c: Pos2, r: f32, color: Color32) {
    let s = Stroke::new(LINE_STROKE, color);
    let lx = c.x - r * 0.78;
    let rx = c.x + r * 0.78;
    let ty = c.y - r * 0.46;
    let by = c.y + r * 0.46;
    let mx1 = c.x - r * 0.18;
    let mx2 = c.x + r * 0.24;

    // Bottom-left to top-right path
    p.add(Shape::line(
        vec![pos2(lx, by), pos2(mx1, by), pos2(mx2, ty), pos2(rx, ty)],
        s,
    ));
    // Top-left to bottom-right path (split slightly across center for clarity)
    p.line_segment([pos2(lx, ty), pos2(mx1, ty)], s);
    p.line_segment([pos2(mx1, ty), pos2(c.x - r * 0.04, c.y - r * 0.14)], s);
    p.line_segment([pos2(c.x + r * 0.12, c.y + r * 0.18), pos2(mx2, by)], s);
    p.line_segment([pos2(mx2, by), pos2(rx, by)], s);

    // Arrowheads on right tips
    let ah = r * 0.26;
    p.line_segment([pos2(rx - ah, ty - ah), pos2(rx, ty)], s);
    p.line_segment([pos2(rx - ah, ty + ah), pos2(rx, ty)], s);
    p.line_segment([pos2(rx - ah, by - ah), pos2(rx, by)], s);
    p.line_segment([pos2(rx - ah, by + ah), pos2(rx, by)], s);
}

/// Crisp loop-arrows repeat icon with optional `1` indicator for Repeat One.
pub fn draw_repeat(p: &Painter, c: Pos2, r: f32, repeat_one: bool, color: Color32) {
    let s = Stroke::new(LINE_STROKE, color);
    let lx = c.x - r * 0.74;
    let rx = c.x + r * 0.74;
    let ty = c.y - r * 0.46;
    let by = c.y + r * 0.46;
    let ah = r * 0.26;

    // Top bar going right + left vertical rising leg
    p.add(Shape::line(
        vec![pos2(lx, c.y - r * 0.04), pos2(lx, ty), pos2(rx, ty)],
        s,
    ));
    p.line_segment([pos2(rx - ah, ty - ah), pos2(rx, ty)], s);
    p.line_segment([pos2(rx - ah, ty + ah), pos2(rx, ty)], s);

    // Bottom bar going left + right vertical descending leg
    p.add(Shape::line(
        vec![pos2(rx, c.y + r * 0.04), pos2(rx, by), pos2(lx, by)],
        s,
    ));
    p.line_segment([pos2(lx + ah, by - ah), pos2(lx, by)], s);
    p.line_segment([pos2(lx + ah, by + ah), pos2(lx, by)], s);

    if repeat_one {
        p.text(
            pos2(c.x, c.y + 0.5),
            Align2::CENTER_CENTER,
            "1",
            FontId::new(8.5, FontFamily::Monospace),
            color,
        );
    }
}

pub fn draw_search(p: &Painter, c: Pos2, r: f32, color: Color32) {
    let s = Stroke::new(LINE_STROKE, color);
    let lens_c = pos2(c.x - r * 0.16, c.y - r * 0.16);
    let lens_r = r * 0.52;
    p.circle_stroke(lens_c, lens_r, s);
    p.line_segment(
        [
            pos2(lens_c.x + lens_r * 0.72, lens_c.y + lens_r * 0.72),
            pos2(c.x + r * 0.74, c.y + r * 0.74),
        ],
        s,
    );
}

/// Crisp geometric compass ring + needle for the For You / Recommendations tab.
pub fn draw_discover(p: &Painter, c: Pos2, r: f32, color: Color32) {
    let s = Stroke::new(LINE_STROKE, color);
    p.circle_stroke(c, r * 0.86, s);
    let needle = vec![
        pos2(c.x + r * 0.44, c.y - r * 0.44),
        pos2(c.x + r * 0.14, c.y + r * 0.14),
        pos2(c.x - r * 0.44, c.y + r * 0.44),
        pos2(c.x - r * 0.14, c.y - r * 0.14),
    ];
    p.add(Shape::closed_line(needle, Stroke::new(1.2_f32, color)));
}

/// Super-neutral geometric broadcast / feed arcs for the Following tab.
pub fn draw_following(p: &Painter, c: Pos2, r: f32, color: Color32) {
    let s = Stroke::new(LINE_STROKE, color);
    let origin = pos2(c.x - r * 0.62, c.y + r * 0.62);
    p.circle_filled(origin, 1.35, color);

    for arc_r in [r * 0.72, r * 1.28] {
        let steps = 10;
        let pts: Vec<Pos2> = (0..=steps)
            .map(|i| {
                let t = i as f32 / steps as f32;
                let angle = -std::f32::consts::FRAC_PI_2 * (1.0 - t);
                pos2(origin.x + arc_r * angle.cos(), origin.y + arc_r * angle.sin())
            })
            .collect();
        p.add(Shape::line(pts, s));
    }
}

/// Compact geometric repost arrows for Following feed repost rows.
pub fn draw_repost(p: &Painter, c: Pos2, r: f32, color: Color32) {
    let s = Stroke::new(1.2_f32, color);
    let lx = c.x - r * 0.80;
    let rx = c.x + r * 0.80;
    let ty = c.y - r * 0.44;
    let by = c.y + r * 0.44;
    let ah = r * 0.30;

    p.add(Shape::line(
        vec![pos2(lx, c.y - r * 0.02), pos2(lx, ty), pos2(rx, ty)],
        s,
    ));
    p.line_segment([pos2(rx - ah, ty - ah), pos2(rx, ty)], s);
    p.line_segment([pos2(rx - ah, ty + ah), pos2(rx, ty)], s);

    p.add(Shape::line(
        vec![pos2(rx, c.y + r * 0.02), pos2(rx, by), pos2(lx, by)],
        s,
    ));
    p.line_segment([pos2(lx + ah, by - ah), pos2(lx, by)], s);
    p.line_segment([pos2(lx + ah, by + ah), pos2(lx, by)], s);
}

/// Super-neutral 2x2 geometric grid for Playlists.
pub fn draw_playlists(p: &Painter, c: Pos2, r: f32, color: Color32) {
    let s = Stroke::new(LINE_STROKE, color);
    let cell = (r * 0.72).round().max(4.0);
    let offset = (cell * 0.5 + 1.5).round();
    let rad = CornerRadius::same(1);
    for (dx, dy) in [
        (-offset, -offset),
        (offset, -offset),
        (-offset, offset),
        (offset, offset),
    ] {
        let rect = Rect::from_center_size(pos2(c.x + dx, c.y + dy), vec2(cell, cell));
        p.rect_stroke(rect, rad, s, StrokeKind::Inside);
    }
}

/// Super-neutral three equal horizontal lines for Queue.
pub fn draw_queue(p: &Painter, c: Pos2, r: f32, color: Color32) {
    let s = Stroke::new(LINE_STROKE, color);
    let half_w = (r * 0.85).round();
    let dy = 3.5;
    p.line_segment([pos2(c.x - half_w, c.y - dy), pos2(c.x + half_w, c.y - dy)], s);
    p.line_segment([pos2(c.x - half_w, c.y), pos2(c.x + half_w, c.y)], s);
    p.line_segment([pos2(c.x - half_w, c.y + dy), pos2(c.x + half_w, c.y + dy)], s);
}

/// Super-neutral geometric hexagon + center dot for Settings (razor crisp at 12-14px).
pub fn draw_settings(p: &Painter, c: Pos2, r: f32, color: Color32) {
    let s = Stroke::new(LINE_STROKE, color);
    let rad = r * 0.88;
    let pts: Vec<Pos2> = (0..6)
        .map(|i| {
            let angle = (i as f32) * std::f32::consts::FRAC_PI_3 - std::f32::consts::FRAC_PI_6;
            pos2(c.x + rad * angle.cos(), c.y + rad * angle.sin())
        })
        .collect();
    p.add(Shape::closed_line(pts, s));
    p.circle_stroke(c, (r * 0.30).max(1.8), s);
}

pub fn draw_user(p: &Painter, c: Pos2, r: f32, color: Color32) {
    let s = Stroke::new(LINE_STROKE, color);
    p.circle_stroke(pos2(c.x, c.y - r * 0.30), r * 0.34, s);
    p.add(Shape::line(
        vec![
            pos2(c.x - r * 0.62, c.y + r * 0.64),
            pos2(c.x - r * 0.42, c.y + r * 0.24),
            pos2(c.x + r * 0.42, c.y + r * 0.24),
            pos2(c.x + r * 0.62, c.y + r * 0.64),
        ],
        s,
    ));
}

pub fn draw_back(p: &Painter, c: Pos2, r: f32, color: Color32) {
    let s = Stroke::new(LINE_STROKE, color);
    p.line_segment([pos2(c.x - r * 0.60, c.y), pos2(c.x + r * 0.65, c.y)], s);
    p.line_segment(
        [pos2(c.x - r * 0.12, c.y - r * 0.48), pos2(c.x - r * 0.60, c.y)],
        s,
    );
    p.line_segment(
        [pos2(c.x - r * 0.12, c.y + r * 0.48), pos2(c.x - r * 0.60, c.y)],
        s,
    );
}

pub fn draw_heart(p: &Painter, c: Pos2, r: f32, filled: bool, color: Color32) {
    // Smooth 14-point symmetric geometric heart (crisp at 12-16px).
    let pts = vec![
        pos2(c.x, c.y + r * 0.78),
        pos2(c.x - r * 0.46, c.y + r * 0.34),
        pos2(c.x - r * 0.80, c.y - r * 0.04),
        pos2(c.x - r * 0.82, c.y - r * 0.40),
        pos2(c.x - r * 0.58, c.y - r * 0.68),
        pos2(c.x - r * 0.24, c.y - r * 0.68),
        pos2(c.x, c.y - r * 0.36),
        pos2(c.x + r * 0.24, c.y - r * 0.68),
        pos2(c.x + r * 0.58, c.y - r * 0.68),
        pos2(c.x + r * 0.82, c.y - r * 0.40),
        pos2(c.x + r * 0.80, c.y - r * 0.04),
        pos2(c.x + r * 0.46, c.y + r * 0.34),
    ];
    if filled {
        // Split cleanly into two convex halves + bottom tip triangle.
        let left_lobe = vec![pts[0], pts[1], pts[2], pts[3], pts[4], pts[5], pts[6]];
        let right_lobe = vec![pts[0], pts[6], pts[7], pts[8], pts[9], pts[10], pts[11]];
        p.add(Shape::convex_polygon(left_lobe, color, Stroke::NONE));
        p.add(Shape::convex_polygon(right_lobe, color, Stroke::NONE));
    } else {
        p.add(Shape::closed_line(pts, Stroke::new(LINE_STROKE, color)));
    }
}

/// Crisp 3-fader geometric equalizer glyph (matches 1.35px stroke weight).
pub fn draw_equalizer(p: &Painter, c: Pos2, r: f32, color: Color32) {
    let s = Stroke::new(LINE_STROKE, color);
    let cols = [
        (c.x - r * 0.66, c.y + r * 0.22),
        (c.x, c.y - r * 0.28),
        (c.x + r * 0.66, c.y + r * 0.08),
    ];
    let top = c.y - r * 0.78;
    let bot = c.y + r * 0.78;
    let pip_hw = (r * 0.24).max(1.6);
    for (x, py) in cols {
        p.line_segment([pos2(x, top), pos2(x, bot)], s);
        p.line_segment([pos2(x - pip_hw, py), pos2(x + pip_hw, py)], Stroke::new(2.0_f32, color));
    }
}

pub fn draw_volume(p: &Painter, c: Pos2, r: f32, muted: bool, color: Color32) {
    let speaker = vec![
        pos2(c.x - r * 0.72, c.y - r * 0.28),
        pos2(c.x - r * 0.28, c.y - r * 0.28),
        pos2(c.x + r * 0.14, c.y - r * 0.66),
        pos2(c.x + r * 0.14, c.y + r * 0.66),
        pos2(c.x - r * 0.28, c.y + r * 0.28),
        pos2(c.x - r * 0.72, c.y + r * 0.28),
    ];
    p.add(Shape::closed_line(speaker, Stroke::new(LINE_STROKE, color)));

    let s = Stroke::new(LINE_STROKE, color);
    if muted {
        p.line_segment(
            [pos2(c.x + r * 0.36, c.y - r * 0.30), pos2(c.x + r * 0.80, c.y + r * 0.30)],
            s,
        );
        p.line_segment(
            [pos2(c.x + r * 0.80, c.y - r * 0.30), pos2(c.x + r * 0.36, c.y + r * 0.30)],
            s,
        );
    } else {
        p.line_segment(
            [pos2(c.x + r * 0.44, c.y - r * 0.28), pos2(c.x + r * 0.44, c.y + r * 0.28)],
            s,
        );
        p.line_segment(
            [pos2(c.x + r * 0.74, c.y - r * 0.52), pos2(c.x + r * 0.74, c.y + r * 0.52)],
            s,
        );
    }
}

/// Super-neutral lyrics sheet outline with two crisp text lines inside.
pub fn draw_lyrics_glyph(p: &Painter, c: Pos2, r: f32, color: Color32) {
    let s = Stroke::new(LINE_STROKE, color);
    let page = Rect::from_center_size(c, vec2((r * 1.65).round(), (r * 1.95).round()));
    p.rect_stroke(page, CornerRadius::same(1), s, StrokeKind::Inside);
    let lx = page.left() + 2.8;
    let rx = page.right() - 2.8;
    p.line_segment([pos2(lx, c.y - 1.8), pos2(rx, c.y - 1.8)], s);
    p.line_segment([pos2(lx, c.y + 1.8), pos2(rx - 2.0, c.y + 1.8)], s);
}

pub fn draw_minimize(p: &Painter, c: Pos2, color: Color32) {
    p.line_segment(
        [pos2(c.x - 5.0, c.y + 0.5), pos2(c.x + 5.0, c.y + 0.5)],
        Stroke::new(1.25_f32, color),
    );
}

pub fn draw_maximize(p: &Painter, c: Pos2, color: Color32) {
    let rect = Rect::from_center_size(c, vec2(9.0, 9.0));
    p.rect_stroke(
        rect,
        CornerRadius::same(1),
        Stroke::new(1.25_f32, color),
        StrokeKind::Inside,
    );
}

pub fn draw_close(p: &Painter, c: Pos2, color: Color32) {
    let s = Stroke::new(1.3_f32, color);
    p.line_segment([pos2(c.x - 4.5, c.y - 4.5), pos2(c.x + 4.5, c.y + 4.5)], s);
    p.line_segment([pos2(c.x + 4.5, c.y - 4.5), pos2(c.x - 4.5, c.y + 4.5)], s);
}

pub fn draw_plus(p: &Painter, c: Pos2, r: f32, color: Color32) {
    let s = Stroke::new(LINE_STROKE, color);
    p.line_segment([pos2(c.x - r * 0.60, c.y), pos2(c.x + r * 0.60, c.y)], s);
    p.line_segment([pos2(c.x, c.y - r * 0.60), pos2(c.x, c.y + r * 0.60)], s);
}

/// Crisp geometric list-plus icon for "Add to playlist".
pub fn draw_playlist_add(p: &Painter, c: Pos2, r: f32, color: Color32) {
    let s = Stroke::new(LINE_STROKE, color);
    let lx = c.x - r * 0.80;
    let rx = c.x + r * 0.68;
    p.line_segment([pos2(lx, c.y - r * 0.56), pos2(rx, c.y - r * 0.56)], s);
    p.line_segment([pos2(lx, c.y - r * 0.04), pos2(rx, c.y - r * 0.04)], s);
    p.line_segment([pos2(lx, c.y + r * 0.48), pos2(c.x - r * 0.06, c.y + r * 0.48)], s);

    let pc = pos2(c.x + r * 0.48, c.y + r * 0.48);
    let arm = r * 0.36;
    p.line_segment([pos2(pc.x - arm, pc.y), pos2(pc.x + arm, pc.y)], s);
    p.line_segment([pos2(pc.x, pc.y - arm), pos2(pc.x, pc.y + arm)], s);
}

/// Crisp geometric checkmark for playlist membership & verified artist tags.
pub fn draw_check(p: &Painter, c: Pos2, r: f32, color: Color32) {
    let s = Stroke::new(1.5_f32, color);
    p.add(Shape::line(
        vec![
            pos2(c.x - r * 0.68, c.y + r * 0.04),
            pos2(c.x - r * 0.16, c.y + r * 0.56),
            pos2(c.x + r * 0.72, c.y - r * 0.52),
        ],
        s,
    ));
}

pub fn draw_chevron_up(p: &Painter, c: Pos2, r: f32, color: Color32) {
    let s = Stroke::new(LINE_STROKE, color);
    p.add(Shape::line(
        vec![
            pos2(c.x - r * 0.62, c.y + r * 0.28),
            pos2(c.x, c.y - r * 0.34),
            pos2(c.x + r * 0.62, c.y + r * 0.28),
        ],
        s,
    ));
}

pub fn draw_chevron_down(p: &Painter, c: Pos2, r: f32, color: Color32) {
    let s = Stroke::new(LINE_STROKE, color);
    p.add(Shape::line(
        vec![
            pos2(c.x - r * 0.62, c.y - r * 0.28),
            pos2(c.x, c.y + r * 0.34),
            pos2(c.x + r * 0.62, c.y - r * 0.28),
        ],
        s,
    ));
}

/// Crisp geometric external link glyph for opening artist profiles on SoundCloud.
pub fn draw_external_link(p: &Painter, c: Pos2, r: f32, color: Color32) {
    let s = Stroke::new(LINE_STROKE, color);
    let lx = c.x - r * 0.70;
    let rx = c.x + r * 0.70;
    let ty = c.y - r * 0.70;
    let by = c.y + r * 0.70;
    p.add(Shape::line(
        vec![
            pos2(c.x - r * 0.04, ty),
            pos2(lx, ty),
            pos2(lx, by),
            pos2(rx, by),
            pos2(rx, c.y + r * 0.04),
        ],
        s,
    ));
    p.line_segment([pos2(c.x - r * 0.08, c.y + r * 0.08), pos2(rx, ty)], s);
    p.line_segment([pos2(c.x + r * 0.16, ty), pos2(rx, ty)], s);
    p.line_segment([pos2(rx, ty), pos2(rx, c.y - r * 0.16)], s);
}

/// Crisp 45-degree geometric chain-link glyph for copying SoundCloud links (1.35px stroke).
pub fn draw_link(p: &Painter, c: Pos2, r: f32, color: Color32) {
    let s = Stroke::new(LINE_STROKE, color);
    let diag = std::f32::consts::FRAC_1_SQRT_2;
    let pt = |along: f32, perp: f32| {
        pos2(
            c.x + (along * diag + perp * diag) * r,
            c.y + (-along * diag + perp * diag) * r,
        )
    };
    // Upper-right link capsule
    p.add(Shape::line(
        vec![
            pt(0.06, -0.34),
            pt(0.54, -0.34),
            pt(0.84, -0.14),
            pt(0.84, 0.14),
            pt(0.54, 0.34),
            pt(0.20, 0.34),
        ],
        s,
    ));
    // Lower-left link capsule
    p.add(Shape::line(
        vec![
            pt(-0.06, 0.34),
            pt(-0.54, 0.34),
            pt(-0.84, 0.14),
            pt(-0.84, -0.14),
            pt(-0.54, -0.34),
            pt(-0.20, -0.34),
        ],
        s,
    ));
    // Center interlocking bridge
    p.line_segment([pt(-0.34, 0.0), pt(0.34, 0.0)], s);
}

/// Crisp geometric download-to-tray glyph (1.35px stroke, optically balanced with `draw_link`).
pub fn draw_download(p: &Painter, c: Pos2, r: f32, color: Color32) {
    let s = Stroke::new(LINE_STROKE, color);
    let top_y = c.y - r * 0.72;
    let tip_y = c.y + r * 0.24;
    p.line_segment([pos2(c.x, top_y), pos2(c.x, tip_y)], s);

    let ah = r * 0.42;
    p.line_segment([pos2(c.x - ah, tip_y - ah), pos2(c.x, tip_y)], s);
    p.line_segment([pos2(c.x + ah, tip_y - ah), pos2(c.x, tip_y)], s);

    let lx = c.x - r * 0.72;
    let rx = c.x + r * 0.72;
    let tray_top = c.y + r * 0.40;
    let tray_bot = c.y + r * 0.72;
    p.add(Shape::line(
        vec![
            pos2(lx, tray_top),
            pos2(lx, tray_bot),
            pos2(rx, tray_bot),
            pos2(rx, tray_top),
        ],
        s,
    ));
}
