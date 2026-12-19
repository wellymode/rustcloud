//! 10-band studio graphic equalizer UI backed by our lock-free RBJ biquad DSP (`audio::eq`).
//! Shared between the Settings -> Equalizer card and the quick-access player-bar EQ popover.

use egui::{
    pos2, vec2, Align2, Color32, CursorIcon, Id, Rect, Sense, Shape, Stroke, StrokeKind, Ui,
};

use crate::audio::eq::{preset_name, response_db, Gains, BANDS, BAND_LABELS, MAX_DB, PRESETS};
use crate::config::Language;
use crate::i18n::{eq_preset_label, tr};
use crate::ui::theme::{
    mix_color, mono, regular, Palette, RADIUS_CTRL, RADIUS_SM, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY,
};
use crate::ui::widgets::{mono_tag, segmented_option, ui_button};

#[derive(Debug, Default, Clone, Copy)]
pub struct EqUiResult {
    /// True whenever audio engine `EqParams` should be updated immediately.
    pub changed: bool,
    /// True when config should be persisted to disk (click, preset select, drag release).
    pub commit_config: bool,
}

/// Renders the complete 10-band graphic equalizer:
/// Enable & Anti-clip toggles, 8 presets (from MotlySCL), live animated RBJ frequency response
/// curve, and 10 vertical dB faders (click, drag, double-click to zero, scroll to nudge).
#[allow(clippy::too_many_arguments)]
pub fn show_equalizer_body(
    ui: &mut Ui,
    id_salt: &str,
    enabled: &mut bool,
    no_clip: &mut bool,
    gains: &mut Gains,
    compact: bool,
    lang: Language,
    pal: &Palette,
) -> EqUiResult {
    let mut res = EqUiResult::default();
    let ctx = ui.ctx().clone();
    let on_off = [tr(lang, "Off", "Выкл"), tr(lang, "On", "Вкл")];

    // ── Top Controls: Enable | Anti-clip | Reset ─────────────────────────────
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);

        let g = ui.painter().layout_no_wrap(
            tr(lang, "Equalizer", "Эквалайзер").to_string(),
            regular(12.0),
            TEXT_PRIMARY,
        );
        let (lbl_r, _) = ui.allocate_exact_size(vec2(g.size().x + 4.0, 32.0), Sense::hover());
        ui.painter().galley(
            pos2(lbl_r.left(), lbl_r.center().y - g.size().y * 0.5),
            g,
            TEXT_PRIMARY,
        );

        if let Some(next) = segmented_option(
            ui,
            (id_salt, "eq_enabled"),
            &on_off,
            usize::from(*enabled),
            pal,
        ) {
            *enabled = next == 1;
            res.changed = true;
            res.commit_config = true;
        }

        ui.add_space(8.0);

        let ag = ui.painter().layout_no_wrap(
            tr(lang, "Anti-clip", "Анти-клип").to_string(),
            regular(12.0),
            TEXT_SECONDARY,
        );
        let (ac_r, _) = ui.allocate_exact_size(vec2(ag.size().x + 4.0, 32.0), Sense::hover());
        ui.painter().galley(
            pos2(ac_r.left(), ac_r.center().y - ag.size().y * 0.5),
            ag,
            TEXT_SECONDARY,
        );

        if let Some(next) = segmented_option(
            ui,
            (id_salt, "eq_noclip"),
            &on_off,
            usize::from(*no_clip),
            pal,
        ) {
            *no_clip = next == 1;
            res.changed = true;
            res.commit_config = true;
        }

        let is_flat = gains.iter().all(|g| g.abs() < 0.05);
        if !is_flat {
            ui.add_space(4.0);
            if ui_button(ui, tr(lang, "Reset", "Сбросить"), false, false, 32.0, pal).clicked() {
                *gains = [0.0; 10];
                res.changed = true;
                res.commit_config = true;
            }
        }
    });

    ui.add_space(12.0);

    // ── Built-in Presets (from MotlySCL) ─────────────────────────────────────
    let cur_preset = preset_name(gains);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
        for (name, preset_gains) in PRESETS {
            let selected = cur_preset == Some(name) && (*enabled || name == "Flat");
            let disp = eq_preset_label(lang, name);
            if eq_preset_chip(ui, (id_salt, "preset", name), disp, selected, pal).clicked() {
                *gains = preset_gains;
                if name != "Flat" {
                    *enabled = true;
                }
                res.changed = true;
                res.commit_config = true;
            }
        }
        if cur_preset.is_none() {
            mono_tag(ui, tr(lang, "Custom", "Свой"), pal.accent, pal);
        }
    });

    ui.add_space(12.0);

    // Smoothly animate displayed gains so preset switching glides in ~150ms.
    let mut anim_gains: Gains = [0.0; 10];
    for i in 0..10 {
        let target = if *enabled { gains[i] } else { 0.0 };
        anim_gains[i] =
            ctx.animate_value_with_time(Id::new((id_salt, "eq_band_anim", i)), target, 0.15);
    }

    // ── Live Frequency Response Curve ────────────────────────────────────────
    let graph_h = if compact { 76.0 } else { 92.0 };
    let graph_w = ui.available_width().max(200.0);
    let (graph_rect, _) = ui.allocate_exact_size(vec2(graph_w, graph_h), Sense::hover());

    if ui.is_rect_visible(graph_rect) {
        let p = ui.painter();
        p.rect_filled(graph_rect, RADIUS_CTRL, pal.bg_card);
        p.rect_stroke(
            graph_rect,
            RADIUS_CTRL,
            Stroke::new(1.0_f32, pal.border_subtle),
            StrokeKind::Inside,
        );

        let left_x = graph_rect.left() + 34.0;
        let right_x = graph_rect.right() - 10.0;
        let mid_y = graph_rect.center().y;
        let amp_y = graph_rect.height() * 0.40;

        // Horizontal dB reference guides (+6, 0, -6) + compact mono labels (+12, 0, -12)
        for db in [-6.0_f32, 0.0, 6.0] {
            let y = mid_y - (db / MAX_DB) * amp_y;
            let col = if db == 0.0 {
                pal.border_strong
            } else {
                pal.border_subtle
            };
            p.line_segment([pos2(left_x, y), pos2(right_x, y)], Stroke::new(1.0_f32, col));
        }

        for (label, db) in [("+12", 12.0_f32), ("0", 0.0), ("-12", -12.0)] {
            let y = mid_y - (db / MAX_DB) * amp_y;
            p.text(
                pos2(graph_rect.left() + 28.0, y),
                Align2::RIGHT_CENTER,
                label,
                mono(9.5),
                TEXT_MUTED,
            );
        }

        let curve_col = if *enabled { pal.accent } else { TEXT_MUTED };
        let fill_alpha = if *enabled { 28 } else { 10 };
        let fill_col = Color32::from_rgba_unmultiplied(
            curve_col.r(),
            curve_col.g(),
            curve_col.b(),
            fill_alpha,
        );

        let steps = 64usize;
        let f_min = 24.0_f32;
        let f_max = 18_500.0_f32;
        let mut pts = Vec::with_capacity(steps + 1);
        for k in 0..=steps {
            let frac = k as f32 / steps as f32;
            let freq = f_min * (f_max / f_min).powf(frac);
            let db = response_db(&anim_gains, freq).clamp(-MAX_DB, MAX_DB);
            let x = left_x + (right_x - left_x) * frac;
            let y = mid_y - (db / MAX_DB) * amp_y;
            pts.push(pos2(x, y));
        }

        // Subtle vertical fill strips between 0 dB center and response curve (zero-crossing safe).
        for pair in pts.windows(2) {
            let a = pair[0];
            let b = pair[1];
            let da = a.y - mid_y;
            let db = b.y - mid_y;
            if da * db < 0.0 {
                let t = da / (da - db);
                let mx = a.x + (b.x - a.x) * t;
                let m = pos2(mx, mid_y);
                p.add(Shape::convex_polygon(vec![pos2(a.x, mid_y), a, m], fill_col, Stroke::NONE));
                p.add(Shape::convex_polygon(vec![m, b, pos2(b.x, mid_y)], fill_col, Stroke::NONE));
            } else if da.abs() > 0.25 || db.abs() > 0.25 {
                let quad = if da <= 0.0 && db <= 0.0 {
                    vec![pos2(a.x, mid_y), a, b, pos2(b.x, mid_y)]
                } else {
                    vec![pos2(a.x, mid_y), pos2(b.x, mid_y), b, a]
                };
                p.add(Shape::convex_polygon(quad, fill_col, Stroke::NONE));
            }
        }

        p.add(Shape::line(pts, Stroke::new(1.8_f32, curve_col)));

        // Band center markers
        for (i, &hz) in BANDS.iter().enumerate() {
            let frac = (hz / f_min).ln() / (f_max / f_min).ln();
            let x = left_x + (right_x - left_x) * frac;
            let y = mid_y - (anim_gains[i] / MAX_DB) * amp_y;
            let dot = Rect::from_center_size(pos2(x, y), vec2(5.0, 5.0));
            p.rect_filled(dot, egui::CornerRadius::same(1), curve_col);
        }
    }

    ui.add_space(12.0);

    // ── 10 Interactive Vertical Band Faders ──────────────────────────────────
    let slider_h = if compact { 96.0 } else { 116.0 };
    let total_h = slider_h + 36.0;
    let avail_w = ui.available_width().max(260.0);
    let col_w = avail_w / 10.0;
    let (sliders_rect, _) = ui.allocate_exact_size(vec2(avail_w, total_h), Sense::hover());

    for i in 0..10 {
        let col_x = sliders_rect.left() + (i as f32 + 0.5) * col_w;
        let track_top = sliders_rect.top() + 18.0;
        let track_rect = Rect::from_center_size(
            pos2(col_x, track_top + slider_h * 0.5),
            vec2(col_w.clamp(22.0, 36.0), slider_h),
        );

        let band_id = Id::new((id_salt, "eq_fader", i));
        let resp = ui
            .interact(track_rect, band_id, Sense::click_and_drag())
            .on_hover_cursor(CursorIcon::ResizeVertical);

        if resp.double_clicked() {
            if gains[i].abs() > 0.01 {
                gains[i] = 0.0;
                res.changed = true;
                res.commit_config = true;
            }
        } else if let Some(ptr) = resp.interact_pointer_pos() {
            if resp.dragged() || resp.clicked() {
                let norm = 1.0 - ((ptr.y - track_rect.top()) / slider_h).clamp(0.0, 1.0);
                let raw_db = (norm * 2.0 - 1.0) * MAX_DB;
                let snapped = (raw_db * 2.0).round() * 0.5;
                if (gains[i] - snapped).abs() > 0.01 {
                    gains[i] = snapped;
                    if !*enabled {
                        *enabled = true;
                    }
                    res.changed = true;
                }
            }
        }

        if resp.drag_stopped() || resp.clicked() {
            res.commit_config = true;
        }

        if ui.is_rect_visible(sliders_rect) {
            let p = ui.painter();
            let hov_t = ctx.animate_bool_with_time(
                band_id.with("hov"),
                resp.hovered() || resp.dragged(),
                0.10,
            );

            // Animated thumb display value (tracks user drag immediately, glides on preset switch)
            let shown_gain = if resp.dragged() {
                gains[i]
            } else {
                ctx.animate_value_with_time(band_id.with("val"), gains[i], 0.14)
            };

            let mid_y = track_rect.center().y;
            let norm = (shown_gain / MAX_DB + 1.0) * 0.5;
            let thumb_y = track_rect.bottom() - norm * slider_h;

            // Rail background + subtle 0 dB tick
            let rail = Rect::from_center_size(track_rect.center(), vec2(4.0, slider_h));
            p.rect_filled(rail, RADIUS_SM, pal.bg_active);
            p.line_segment(
                [pos2(col_x - 6.0, mid_y), pos2(col_x + 6.0, mid_y)],
                Stroke::new(1.0_f32, pal.border_strong),
            );

            // Active fill from 0 dB center to thumb
            let fill_col = if *enabled {
                mix_color(pal.accent, Color32::WHITE, hov_t * 0.25)
            } else {
                pal.border_strong
            };
            let fill_top = thumb_y.min(mid_y);
            let fill_bot = thumb_y.max(mid_y);
            if fill_bot - fill_top > 0.5 {
                let fill_rect = Rect::from_min_max(
                    pos2(col_x - 2.0, fill_top),
                    pos2(col_x + 2.0, fill_bot),
                );
                p.rect_filled(fill_rect, RADIUS_SM, fill_col);
            }

            // Precision rectangular studio fader cap
            let cap_w = 12.0 + 2.0 * hov_t;
            let cap_h = 6.0 + 1.0 * hov_t;
            let cap_col = if resp.dragged() || resp.hovered() {
                Color32::WHITE
            } else if *enabled {
                TEXT_PRIMARY
            } else {
                TEXT_SECONDARY
            };
            let cap = Rect::from_center_size(pos2(col_x, thumb_y), vec2(cap_w, cap_h));
            p.rect_filled(cap, RADIUS_SM, cap_col);

            // Top dB readout
            let g_val = gains[i];
            let db_text = if g_val.abs() < 0.05 {
                "0".to_string()
            } else if (g_val.fract()).abs() < 0.05 {
                format!("{:+.0}", g_val)
            } else {
                format!("{:+.1}", g_val)
            };
            let db_col = if resp.hovered() || resp.dragged() {
                TEXT_PRIMARY
            } else if *enabled && g_val.abs() >= 0.05 {
                TEXT_SECONDARY
            } else {
                TEXT_MUTED
            };
            p.text(
                pos2(col_x, sliders_rect.top() + 7.0),
                Align2::CENTER_CENTER,
                db_text,
                mono(10.0),
                db_col,
            );

            // Bottom frequency label
            p.text(
                pos2(col_x, sliders_rect.bottom() - 7.0),
                Align2::CENTER_CENTER,
                BAND_LABELS[i],
                mono(10.0),
                if resp.hovered() || resp.dragged() {
                    TEXT_PRIMARY
                } else {
                    TEXT_MUTED
                },
            );
        }
    }

    res
}

fn eq_preset_chip(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    label: &str,
    selected: bool,
    pal: &Palette,
) -> egui::Response {
    let g = ui
        .painter()
        .layout_no_wrap(label.to_string(), regular(11.5), TEXT_PRIMARY);
    let width = ((g.size().x + 20.0) / 4.0).ceil() * 4.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 28.0), Sense::click());

    if ui.is_rect_visible(rect) {
        let ctx = ui.ctx();
        let chip_id = ui.id().with(id_salt);
        let hov_t = ctx.animate_bool_with_time(chip_id.with("h"), resp.hovered(), 0.10);
        let sel_t = ctx.animate_bool_with_time(chip_id.with("s"), selected, 0.13);

        let base_bg = mix_color(pal.bg_elevated, pal.bg_hover, hov_t);
        let bg = mix_color(base_bg, pal.bg_active, sel_t);
        let border = mix_color(
            mix_color(pal.border_subtle, pal.border_strong, hov_t),
            pal.accent,
            sel_t * 0.7,
        );
        let fg = mix_color(
            mix_color(TEXT_SECONDARY, TEXT_PRIMARY, hov_t),
            TEXT_PRIMARY,
            sel_t,
        );

        let p = ui.painter();
        p.rect_filled(rect, RADIUS_CTRL, bg);
        p.rect_stroke(
            rect,
            RADIUS_CTRL,
            Stroke::new(1.0_f32, border),
            StrokeKind::Inside,
        );
        let g = p.layout_no_wrap(label.to_string(), regular(11.5), fg);
        p.galley(
            pos2(
                rect.center().x - g.size().x * 0.5,
                rect.center().y - g.size().y * 0.5,
            ),
            g,
            fg,
        );
    }

    resp
}
