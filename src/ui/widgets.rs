//! Quiet, precision-aligned widgets on a strict 4px grid with nested 2-4px radii.

use std::time::Duration;

use egui::{
    pos2, vec2, Align, Align2, Color32, FontId, Image, Layout, Rect, Response, RichText, Sense,
    Stroke, StrokeKind, TextEdit, TextureHandle, Ui, Vec2,
};

use crate::artwork::ArtworkCache;
use crate::config::Language;
use crate::i18n::tr;
use crate::models::Track;
use crate::ui::icons;
use crate::ui::theme::{
    contrast_ink_on, format_duration_ms, mix_color, mono, regular, scale_alpha, semibold, Palette,
    BORDER_FOCUS, RADIUS_CTRL, RADIUS_SM, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, ZERO_RADIUS,
};

#[derive(Default)]
pub struct TrackRowAction {
    pub play: bool,
    pub toggle_like: bool,
    pub download: bool,
    pub copy_link: bool,
    pub add_to_queue: bool,
    pub add_to_playlist: bool,
    pub remove: bool,
    pub move_up: bool,
    pub move_down: bool,
    pub open_artist: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TrackRowMode {
    #[default]
    Standard,
    Queue,
    EditablePlaylist {
        can_move_up: bool,
        can_move_down: bool,
    },
}

#[derive(Default, Clone, Copy)]
pub struct TrackRowMeta<'a> {
    pub is_repost: bool,
    pub reposter: Option<&'a str>,
    pub reposter_id: Option<u64>,
    pub age_label: Option<&'a str>,
    pub is_loading: bool,
    pub is_downloading: bool,
}

/// True only when the pointer is inside `rect` AND no foreground popover/dropdown covers it.
fn pointer_on_this_layer(ui: &Ui, rect: Rect) -> bool {
    let Some(pos) = ui.ctx().pointer_hover_pos() else {
        return false;
    };
    if !rect.contains(pos) {
        return false;
    }
    match ui.ctx().layer_id_at(pos) {
        Some(top) => top == ui.layer_id(),
        None => true,
    }
}

/// Paints static single-line text inside `clip` with clean ellipsis truncation (`…`).
/// Zero repaint timers, zero looping animation overhead.
pub fn paint_clipped_text(ui: &Ui, clip: Rect, text: &str, font: FontId, color: Color32) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, color);
    job.wrap.max_width = clip.width().max(1.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = ui.painter().layout_job(job);
    let y = clip.center().y - galley.size().y * 0.5;
    ui.painter()
        .with_clip_rect(clip)
        .galley(pos2(clip.left(), y), galley, color);
}

/// Renders a crisp square cover with nested 2px micro-radius and quiet 1px hairline border.
pub fn paint_square_cover(
    ui: &mut Ui,
    rect: Rect,
    texture: Option<&TextureHandle>,
    active: bool,
    pal: &Palette,
) {
    let p = ui.painter();
    p.rect_filled(rect, RADIUS_SM, pal.bg_elevated);
    if let Some(tex) = texture {
        Image::new(tex).corner_radius(RADIUS_SM).paint_at(ui, rect);
    } else {
        let c = rect.center();
        let unit = (rect.width() * 0.11).max(2.0);
        let bar_r = egui::CornerRadius::same(1);
        let bar_col = if active { pal.accent } else { pal.border_strong };
        p.rect_filled(
            Rect::from_center_size(pos2(c.x - unit * 1.4, c.y + unit * 0.4), vec2(unit * 0.65, unit * 2.0)),
            bar_r,
            pal.border_strong,
        );
        p.rect_filled(
            Rect::from_center_size(pos2(c.x, c.y), vec2(unit * 0.65, unit * 3.0)),
            bar_r,
            bar_col,
        );
        p.rect_filled(
            Rect::from_center_size(pos2(c.x + unit * 1.4, c.y + unit * 0.2), vec2(unit * 0.65, unit * 2.4)),
            bar_r,
            pal.border_strong,
        );
    }
    let border = if active {
        pal.accent
    } else {
        pal.border_subtle
    };
    p.rect_stroke(
        rect,
        RADIUS_SM,
        Stroke::new(1.0_f32, border),
        StrokeKind::Inside,
    );
}

/// Crisp square artist portrait with 2px micro-radius and clean monogram fallback.
pub fn paint_square_avatar(
    ui: &mut Ui,
    rect: Rect,
    texture: Option<&TextureHandle>,
    display_name: &str,
    pal: &Palette,
) {
    let p = ui.painter();
    p.rect_filled(rect, RADIUS_SM, pal.bg_elevated);
    if let Some(tex) = texture {
        Image::new(tex).corner_radius(RADIUS_SM).paint_at(ui, rect);
    } else {
        let initial: String = display_name
            .trim()
            .chars()
            .next()
            .unwrap_or('A')
            .to_uppercase()
            .collect();
        let font_sz = (rect.width() * 0.34).clamp(14.0, 28.0);
        p.text(
            rect.center(),
            Align2::CENTER_CENTER,
            initial,
            semibold(font_sz),
            TEXT_SECONDARY,
        );
    }
    p.rect_stroke(
        rect,
        RADIUS_SM,
        Stroke::new(1.0_f32, pal.border_strong),
        StrokeKind::Inside,
    );
}

/// Shared Back button with crisp geometric arrow (used across all detail headers).
pub fn back_button(ui: &mut Ui, ctx: &egui::Context, lang: Language, pal: &Palette) -> bool {
    let label = tr(lang, "Back", "Назад");
    let g_measure = ui
        .painter()
        .layout_no_wrap(label.to_string(), regular(12.0), TEXT_SECONDARY);
    let btn_w = (((32.0 + g_measure.size().x + 14.0) / 4.0).ceil() * 4.0).max(80.0);
    let (b_rect, b_resp) = ui.allocate_exact_size(vec2(btn_w, 32.0), Sense::click());
    if ui.is_rect_visible(b_rect) {
        let hov_t = ctx.animate_bool_with_time(b_resp.id.with("bk_h"), b_resp.hovered(), 0.10);
        let prs_t = ctx.animate_bool_with_time(
            b_resp.id.with("bk_p"),
            b_resp.is_pointer_button_down_on(),
            0.07,
        );
        let p = ui.painter();
        let bg = mix_color(
            mix_color(pal.bg_elevated, pal.bg_hover, hov_t),
            pal.bg_active,
            prs_t,
        );
        let fg = mix_color(TEXT_SECONDARY, TEXT_PRIMARY, hov_t);
        p.rect_filled(b_rect, RADIUS_CTRL, bg);
        p.rect_stroke(
            b_rect,
            RADIUS_CTRL,
            Stroke::new(
                1.0_f32,
                mix_color(pal.border_subtle, pal.border_strong, hov_t),
            ),
            StrokeKind::Inside,
        );
        icons::draw_back(p, pos2(b_rect.left() + 18.0, b_rect.center().y), 5.5, fg);
        let g = p.layout_no_wrap(label.to_string(), regular(12.0), fg);
        p.galley(
            pos2(b_rect.left() + 32.0, b_rect.center().y - g.size().y * 0.5),
            g,
            fg,
        );
    }
    b_resp.clicked()
}

/// Calm button on a 4px grid (`height` = 32 or 36, 4px radius, crisp fast hover/press).
pub fn ui_button(
    ui: &mut Ui,
    label: &str,
    primary: bool,
    active: bool,
    height: f32,
    pal: &Palette,
) -> Response {
    let text_color = if primary {
        contrast_ink_on(pal.accent)
    } else if active {
        TEXT_PRIMARY
    } else {
        TEXT_SECONDARY
    };

    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), regular(12.0), text_color);
    let width = ((galley.size().x + 28.0) / 4.0).ceil() * 4.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(width, height), Sense::click());

    if ui.is_rect_visible(rect) {
        let ctx = ui.ctx();
        let hov_t = ctx.animate_bool_with_time(resp.id.with("btn_h"), resp.hovered(), 0.10);
        let prs_t =
            ctx.animate_bool_with_time(resp.id.with("btn_p"), resp.is_pointer_button_down_on(), 0.07);

        let p = ui.painter();
        let fill = if primary {
            let hovered_fill = mix_color(pal.accent, Color32::WHITE, hov_t * 0.55);
            mix_color(hovered_fill, Color32::from_rgb(196, 196, 204), prs_t * 0.75)
        } else {
            let rest = if active { pal.bg_active } else { pal.bg_elevated };
            let hov = mix_color(rest, pal.bg_hover, hov_t);
            mix_color(hov, pal.bg_active, prs_t)
        };

        let fg = if primary {
            contrast_ink_on(fill)
        } else {
            let rest_fg = if active { TEXT_PRIMARY } else { TEXT_SECONDARY };
            mix_color(rest_fg, TEXT_PRIMARY, hov_t)
        };

        let draw_rect = rect.shrink(prs_t * 0.6);
        p.rect_filled(draw_rect, RADIUS_CTRL, fill);
        if !primary {
            let stroke = mix_color(
                if active { pal.border_strong } else { pal.border_subtle },
                pal.border_strong,
                hov_t,
            );
            p.rect_stroke(
                draw_rect,
                RADIUS_CTRL,
                Stroke::new(1.0_f32, stroke),
                StrokeKind::Inside,
            );
        }

        let g = p.layout_no_wrap(label.to_string(), regular(12.0), fg);
        p.galley(
            pos2(
                draw_rect.center().x - g.size().x * 0.5,
                draw_rect.center().y - g.size().y * 0.5,
            ),
            g,
            fg,
        );
    }
    resp
}

/// Quiet segmented toggle (`Mono | Cover art`, `Off | On`, etc.) with unique `id_salt`,
/// nested 4px/2px radii, and fast 130ms sliding selection pill.
pub fn segmented_option(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    options: &[&str],
    selected_idx: usize,
    pal: &Palette,
) -> Option<usize> {
    let mut clicked = None;
    let pad = 3.0;
    let seg_h = 26.0;
    let total_h = seg_h + pad * 2.0; // 32px exact

    let widths: Vec<f32> = options
        .iter()
        .map(|lbl| {
            let g = ui
                .painter()
                .layout_no_wrap((*lbl).to_string(), regular(12.0), TEXT_PRIMARY);
            ((g.size().x + 20.0) / 4.0).ceil() * 4.0
        })
        .collect();
    let total_w =
        widths.iter().sum::<f32>() + pad * 2.0 + (options.len().saturating_sub(1) as f32) * 2.0;

    let (outer, _) = ui.allocate_exact_size(vec2(total_w, total_h), Sense::hover());
    let base_id = ui.id().with(("seg_ctrl", id_salt));

    // Compute exact segment rects upfront so the sliding pill animates cleanly behind labels.
    let mut seg_rects = Vec::with_capacity(options.len());
    let mut x = outer.left() + pad;
    for &w in &widths {
        seg_rects.push(Rect::from_min_size(pos2(x, outer.top() + pad), vec2(w, seg_h)));
        x += w + 2.0;
    }

    if ui.is_rect_visible(outer) {
        let p = ui.painter();
        p.rect_filled(outer, RADIUS_CTRL, pal.bg_card);
        p.rect_stroke(
            outer,
            RADIUS_CTRL,
            Stroke::new(1.0_f32, pal.border_subtle),
            StrokeKind::Inside,
        );

        // Animated sliding selection pill (glides horizontally in 130ms, zero spin at rest).
        if let Some(sel_rect) = seg_rects.get(selected_idx) {
            let target_rel_x = sel_rect.left() - outer.left();
            let anim_rel_x = ui.ctx().animate_value_with_time(
                base_id.with("pill_x"),
                target_rel_x,
                0.13,
            );
            let anim_w = ui.ctx().animate_value_with_time(
                base_id.with("pill_w"),
                sel_rect.width(),
                0.13,
            );
            let pill = Rect::from_min_size(
                pos2(outer.left() + anim_rel_x, outer.top() + pad),
                vec2(anim_w, seg_h),
            );
            p.rect_filled(pill, RADIUS_SM, pal.bg_active);
            p.rect_stroke(
                pill,
                RADIUS_SM,
                Stroke::new(1.0_f32, pal.border_strong),
                StrokeKind::Inside,
            );
        }
    }

    for (idx, (&lbl, &r)) in options.iter().zip(seg_rects.iter()).enumerate() {
        let seg_id = base_id.with(idx);
        let resp = ui.interact(r, seg_id, Sense::click());
        let is_sel = idx == selected_idx;

        if ui.is_rect_visible(r) {
            let ctx = ui.ctx();
            let hov_t = ctx.animate_bool_with_time(seg_id.with("h"), resp.hovered() && !is_sel, 0.10);
            let sel_t = ctx.animate_bool_with_time(seg_id.with("s"), is_sel, 0.12);
            let p = ui.painter();

            if hov_t > 0.01 {
                p.rect_filled(r, RADIUS_SM, scale_alpha(pal.bg_hover, hov_t * 0.72));
            }

            let fg = mix_color(mix_color(TEXT_MUTED, TEXT_PRIMARY, hov_t), TEXT_PRIMARY, sel_t);
            let g = p.layout_no_wrap(lbl.to_string(), regular(12.0), fg);
            p.galley(
                pos2(r.center().x - g.size().x * 0.5, r.center().y - g.size().y * 0.5),
                g,
                fg,
            );
        }

        if resp.clicked() && !is_sel {
            clicked = Some(idx);
        }
    }

    clicked
}

/// Crisp minimalist horizontal slider (matches volume & seek bar precision).
/// Returns `(changed_during_drag, committed_on_release_or_click)`.
pub fn studio_slider(
    ui: &mut Ui,
    id_salt: &str,
    value: &mut f32,
    min: f32,
    max: f32,
    width: f32,
    pal: &Palette,
) -> (bool, bool) {
    let h = 24.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(width.max(80.0), h), Sense::click_and_drag());
    let span = (max - min).max(1e-5);
    let pad = 6.0;
    let track_l = rect.left() + pad;
    let track_r = (rect.right() - pad).max(track_l + 1.0);
    let track_w = track_r - track_l;

    let mut changed = false;
    if resp.dragged() || resp.clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            let frac = ((pos.x - track_l) / track_w).clamp(0.0, 1.0);
            let next = (min + frac * span).clamp(min, max);
            if (next - *value).abs() > 1e-4 {
                *value = next;
                changed = true;
            }
        }
    }
    let committed = resp.drag_stopped() || resp.clicked();

    if ui.is_rect_visible(rect) {
        let frac = ((*value - min) / span).clamp(0.0, 1.0);
        let cy = rect.center().y;
        let thumb_x = track_l + frac * track_w;
        let hov = ui.ctx().animate_bool_with_time(
            ui.id().with(("sl_h", id_salt)),
            resp.hovered() || resp.dragged(),
            0.09,
        );
        let p = ui.painter();
        let track_rect = Rect::from_min_max(pos2(track_l, cy - 1.5), pos2(track_r, cy + 1.5));
        p.rect_filled(track_rect, RADIUS_SM, pal.bg_active);
        if frac > 0.001 {
            let fill_rect = Rect::from_min_max(pos2(track_l, cy - 1.5), pos2(thumb_x, cy + 1.5));
            p.rect_filled(fill_rect, RADIUS_SM, pal.accent);
        }
        let half = 4.5 + hov * 1.0;
        let thumb = Rect::from_center_size(pos2(thumb_x, cy), vec2(half * 1.8, half * 2.2));
        p.rect_filled(thumb, RADIUS_SM, Color32::WHITE);
        p.rect_stroke(
            thumb,
            RADIUS_SM,
            Stroke::new(1.0_f32, pal.border_strong),
            StrokeKind::Outside,
        );
    }

    (changed, committed)
}

/// Vertically centered text input with quiet surface, proper muted placeholder,
/// optional leading search icon, and optional trailing shortcut keycap.
#[allow(clippy::too_many_arguments)]
pub fn styled_text_input(
    ui: &mut Ui,
    id_salt: &str,
    text: &mut String,
    hint: &str,
    width: f32,
    height: f32,
    leading_search_icon: bool,
    trailing_keycap: Option<&str>,
    password: bool,
    pal: &Palette,
) -> Response {
    let (outer, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());

    let inner_left = outer.left() + if leading_search_icon { 34.0 } else { 12.0 };
    let show_cap = trailing_keycap.is_some() && text.is_empty();
    let cap_reserve = if show_cap { 68.0 } else { 12.0 };
    let inner_right = (outer.right() - cap_reserve).max(inner_left + 40.0);

    // Center single-line TextEdit vertically inside `outer`.
    let edit_h = 18.0;
    let edit_rect = Rect::from_min_max(
        pos2(inner_left, outer.center().y - edit_h * 0.5),
        pos2(inner_right, outer.center().y + edit_h * 0.5),
    );

    // Paint background before TextEdit so text sits cleanly on top.
    let p_bg_idx = ui.painter().add(egui::Shape::Noop);

    let mut child_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(edit_rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let resp = child_ui.add_sized(
        edit_rect.size(),
        TextEdit::singleline(text)
            .id_salt(id_salt)
            .frame(false)
            .password(password)
            .font(regular(13.0))
            .text_color(TEXT_PRIMARY)
            .hint_text(RichText::new(hint).font(regular(13.0)).color(TEXT_MUTED)),
    );

    let hovered = pointer_on_this_layer(ui, outer);
    let focused = resp.has_focus();
    let bg = if focused {
        pal.bg_elevated
    } else {
        pal.bg_surface
    };
    let border = if focused {
        BORDER_FOCUS
    } else if hovered {
        pal.border_strong
    } else {
        pal.border_subtle
    };

    ui.painter().set(
        p_bg_idx,
        egui::Shape::rect_filled(outer, RADIUS_CTRL, bg),
    );
    ui.painter().rect_stroke(
        outer,
        RADIUS_CTRL,
        Stroke::new(1.0_f32, border),
        StrokeKind::Inside,
    );

    if leading_search_icon {
        icons::draw_search(
            ui.painter(),
            pos2(outer.left() + 17.0, outer.center().y),
            6.0,
            if focused { TEXT_SECONDARY } else { TEXT_MUTED },
        );
    }

    if let Some(cap) = trailing_keycap {
        if text.is_empty() && !focused {
            paint_keycap_at_right(ui.painter(), pos2(outer.right() - 8.0, outer.center().y), cap, pal);
        }
    }

    // Clicking anywhere on the outer frame focuses the TextEdit.
    if ui.input(|i| i.pointer.primary_clicked()) && hovered && !focused {
        resp.request_focus();
    }

    resp
}

/// Quiet ghost icon button: transparent at rest, fast soft surface fade on hover,
/// optional Spotify-style animated 4×2 indicator dot beneath when active.
pub fn ghost_icon_btn<F: FnOnce(&egui::Painter, egui::Pos2, Color32)>(
    ui: &mut Ui,
    size: Vec2,
    active: bool,
    active_dot: bool,
    tooltip: &str,
    pal: &Palette,
    paint_icon: F,
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let ctx = ui.ctx();
        let hov_t = ctx.animate_bool_with_time(resp.id.with("gh_h"), resp.hovered(), 0.10);
        let prs_t =
            ctx.animate_bool_with_time(resp.id.with("gh_p"), resp.is_pointer_button_down_on(), 0.07);
        let act_t = ctx.animate_bool_with_time(resp.id.with("gh_a"), active, 0.12);

        let p = ui.painter();
        if hov_t > 0.01 || prs_t > 0.01 {
            let bg_rgb = mix_color(pal.bg_hover, pal.bg_active, prs_t);
            let alpha = (hov_t.max(prs_t) * 255.0).round() as u8;
            let bg = Color32::from_rgba_unmultiplied(bg_rgb.r(), bg_rgb.g(), bg_rgb.b(), alpha);
            p.rect_filled(rect, RADIUS_CTRL, bg);
        }

        let col = mix_color(mix_color(TEXT_SECONDARY, TEXT_PRIMARY, hov_t), pal.accent, act_t);
        let icon_center = if active_dot {
            pos2(rect.center().x, rect.center().y - 1.5)
        } else {
            rect.center()
        };
        paint_icon(p, icon_center, col);

        if active_dot && act_t > 0.02 {
            let dot = Rect::from_center_size(
                pos2(rect.center().x, rect.bottom() - 4.0),
                vec2(4.0 * act_t, 2.0),
            );
            p.rect_filled(dot, egui::CornerRadius::same(1), pal.accent);
        }
    }
    if !tooltip.is_empty() {
        resp.on_hover_text(tooltip)
    } else {
        resp
    }
}

/// Small inline keyboard shortcut keycap (`Space`, `Ctrl+F`, `Ctrl+L`).
pub fn keycap(ui: &mut Ui, text: &str, pal: &Palette) {
    let g = ui
        .painter()
        .layout_no_wrap(text.to_string(), mono(11.0), TEXT_SECONDARY);
    let size = vec2(g.size().x + 12.0, 22.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect_filled(rect, RADIUS_SM, pal.bg_elevated);
        p.rect_stroke(
            rect,
            RADIUS_SM,
            Stroke::new(1.0_f32, pal.border_subtle),
            StrokeKind::Inside,
        );
        p.galley(
            pos2(rect.center().x - g.size().x * 0.5, rect.center().y - g.size().y * 0.5),
            g,
            TEXT_SECONDARY,
        );
    }
}

fn paint_keycap_at_right(p: &egui::Painter, right_center: egui::Pos2, text: &str, pal: &Palette) {
    let g = p.layout_no_wrap(text.to_string(), mono(11.0), TEXT_MUTED);
    let w = g.size().x + 10.0;
    let h = 20.0;
    let rect = Rect::from_min_size(pos2(right_center.x - w, right_center.y - h * 0.5), vec2(w, h));
    p.rect_filled(rect, RADIUS_SM, pal.bg_elevated);
    p.rect_stroke(
        rect,
        RADIUS_SM,
        Stroke::new(1.0_f32, pal.border_subtle),
        StrokeKind::Inside,
    );
    p.galley(
        pos2(rect.center().x - g.size().x * 0.5, rect.center().y - g.size().y * 0.5),
        g,
        TEXT_MUTED,
    );
}

/// Spotify-density 56px track row with quiet hover surface, 40×40 cover, unclipped
/// typography, aligned right columns, clickable artist link, and signature 2px vertical active marker.
#[allow(dead_code, clippy::too_many_arguments)]
pub fn track_row(
    ui: &mut Ui,
    ctx: &egui::Context,
    artwork: &mut ArtworkCache,
    index: usize,
    track: &Track,
    is_current: bool,
    is_playing: bool,
    can_like: bool,
    mode: TrackRowMode,
    lang: Language,
    pal: &Palette,
) -> TrackRowAction {
    track_row_with_meta(
        ui,
        ctx,
        artwork,
        index,
        track,
        is_current,
        is_playing,
        can_like,
        mode,
        TrackRowMeta::default(),
        lang,
        pal,
    )
}

/// Extended 56px track row with optional Following feed repost indicator and relative age.
#[allow(clippy::too_many_arguments)]
pub fn track_row_with_meta(
    ui: &mut Ui,
    ctx: &egui::Context,
    artwork: &mut ArtworkCache,
    index: usize,
    track: &Track,
    is_current: bool,
    is_playing: bool,
    can_like: bool,
    mode: TrackRowMode,
    meta: TrackRowMeta<'_>,
    lang: Language,
    pal: &Palette,
) -> TrackRowAction {
    let mut action = TrackRowAction::default();

    let row_h = 56.0;
    let width = ui.available_width();
    let (outer, _) = ui.allocate_exact_size(vec2(width, row_h), Sense::hover());

    if !ui.is_rect_visible(outer) {
        return action;
    }

    // Inset 12px horizontally so hover/active surface feels airy like Spotify's tracklist.
    let row_rect = Rect::from_min_max(
        pos2(outer.left() + 12.0, outer.top() + 2.0),
        pos2(outer.right() - 12.0, outer.bottom() - 2.0),
    );
    let hovered = pointer_on_this_layer(ui, row_rect);
    let hov_t = ctx.animate_bool_with_time(
        ui.id().with(("track_row_h", track.id, index)),
        hovered,
        0.10,
    );
    let p = ui.painter();

    if is_current {
        let bg = mix_color(pal.bg_elevated, pal.bg_hover, hov_t * 0.5);
        p.rect_filled(row_rect, RADIUS_CTRL, bg);
        p.rect_filled(
            Rect::from_min_max(
                pos2(row_rect.left(), row_rect.top() + 8.0),
                pos2(row_rect.left() + 2.0, row_rect.bottom() - 8.0),
            ),
            ZERO_RADIUS,
            pal.accent,
        );
    } else if meta.is_loading {
        let bg = mix_color(pal.bg_surface, pal.bg_hover, hov_t * 0.6);
        p.rect_filled(row_rect, RADIUS_CTRL, bg);
    } else if hov_t > 0.01 {
        p.rect_filled(row_rect, RADIUS_CTRL, scale_alpha(pal.bg_hover, hov_t));
    }

    // Reserve aligned right-side action columns based on row mode.
    let right_pad = 12.0;
    let has_link = track.share_url().is_some();
    let link_w = if has_link { 32.0 } else { 0.0 };
    let download_w = 32.0;
    let like_w = if can_like { 32.0 } else { 0.0 };
    let dur_w = 48.0;
    let mode_w = match mode {
        TrackRowMode::Standard | TrackRowMode::Queue => 64.0, // add-to-playlist + queue/remove
        TrackRowMode::EditablePlaylist { .. } => 88.0,        // up + down + remove
    };
    let actions_w = right_pad + like_w + link_w + download_w + mode_w + dur_w + 16.0;

    let play_rect = Rect::from_min_max(
        row_rect.left_top(),
        pos2(
            (row_rect.right() - actions_w).max(row_rect.left() + 120.0),
            row_rect.bottom(),
        ),
    );
    let play_resp = ui.interact(
        play_rect,
        ui.id().with(("track_play", track.id, index)),
        Sense::click(),
    );

    // Index, loading dots, or play indicator in fixed 32px column.
    let idx_rect = Rect::from_min_size(
        pos2(row_rect.left() + 8.0, row_rect.top()),
        vec2(28.0, row_rect.height()),
    );
    if meta.is_loading {
        let now = ui.input(|i| i.time);
        let phase = (now * 4.5) as f32;
        for dot in 0..3 {
            let wave = ((phase - dot as f32 * 0.9).sin() * 0.5 + 0.5).clamp(0.0, 1.0);
            let col = mix_color(TEXT_MUTED, pal.accent, wave);
            let cx = idx_rect.center().x + (dot as f32 - 1.0) * 5.0;
            p.circle_filled(pos2(cx, idx_rect.center().y), 1.5, col);
        }
        ctx.request_repaint_after(Duration::from_millis(80));
    } else if is_current && is_playing {
        icons::draw_play(p, idx_rect.center(), 4.8, pal.accent);
    } else if hovered {
        icons::draw_play(p, idx_rect.center(), 4.8, TEXT_PRIMARY);
    } else {
        p.text(
            idx_rect.center(),
            Align2::CENTER_CENTER,
            format!("{:02}", index + 1),
            mono(11.0),
            if is_current { pal.accent } else { TEXT_MUTED },
        );
    }

    // 40×40 square cover with 2px micro-radius.
    let art_rect = Rect::from_center_size(
        pos2(idx_rect.right() + 24.0, row_rect.center().y),
        vec2(40.0, 40.0),
    );
    let tex = track
        .artwork_url
        .as_deref()
        .and_then(|u| artwork.get_or_request(ctx, u));
    paint_square_cover(ui, art_rect, tex, is_current, pal);

    // Generous unclipped title (20px) & artist (18px) lines.
    let text_left = art_rect.right() + 12.0;
    let text_max_w = (play_rect.right() - text_left - 8.0).max(40.0);
    let title_clip = Rect::from_min_size(
        pos2(text_left, row_rect.center().y - 19.0),
        vec2(text_max_w, 20.0),
    );
    let artist_clip = Rect::from_min_size(
        pos2(text_left, row_rect.center().y + 1.0),
        vec2(text_max_w, 18.0),
    );

    let title_color = if is_current { pal.accent } else { TEXT_PRIMARY };
    paint_clipped_text(ui, title_clip, &track.title, semibold(13.0), title_color);

    let sub_clip = if meta.is_repost {
        let rp_col = mix_color(TEXT_SECONDARY, pal.accent, 0.45);
        icons::draw_repost(
            ui.painter(),
            pos2(text_left + 5.5, artist_clip.center().y),
            4.6,
            rp_col,
        );
        Rect::from_min_max(
            pos2((text_left + 15.0).min(artist_clip.right()), artist_clip.top()),
            artist_clip.right_bottom(),
        )
    } else {
        artist_clip
    };

    let mut pre_reposter = String::new();
    if track.is_go_plus {
        pre_reposter.push_str(" · Go+");
    }
    let mut reposter_name: Option<&str> = None;
    let mut post_reposter = String::new();
    if meta.is_repost {
        match meta.reposter {
            Some(by) => {
                pre_reposter.push_str(tr(lang, " · Repost by ", " · Репост от "));
                reposter_name = Some(by);
            }
            None => pre_reposter.push_str(tr(lang, " · Repost", " · Репост")),
        }
    }
    if let Some(age) = meta.age_label {
        if reposter_name.is_some() {
            post_reposter.push_str(" · ");
            post_reposter.push_str(age);
        } else {
            pre_reposter.push_str(" · ");
            pre_reposter.push_str(age);
        }
    }

    // Measure artist span so hovering/clicking the artist opens the artist profile without playing.
    let measure_g = ui
        .painter()
        .layout_no_wrap(track.artist.clone(), regular(12.0), TEXT_SECONDARY);
    let artist_w = measure_g.size().x.min(sub_clip.width());
    let mut artist_hovered = false;
    let mut link_clicked = false;
    if let Some(aid) = track.artist_id {
        if artist_w > 4.0 {
            let artist_hit =
                Rect::from_min_size(sub_clip.left_top(), vec2(artist_w, sub_clip.height()));
            let artist_resp = ui.interact(
                artist_hit,
                ui.id().with(("track_artist", track.id, index)),
                Sense::click(),
            );
            artist_hovered = artist_resp.hovered();
            if artist_resp.clicked() {
                link_clicked = true;
                action.open_artist = Some(aid);
            }
        }
    }

    // Optionally measure & interact with clickable reposter name (`Repost by <Curator>`).
    let pre_w = if pre_reposter.is_empty() {
        0.0
    } else {
        ui.painter()
            .layout_no_wrap(pre_reposter.clone(), regular(12.0), TEXT_MUTED)
            .size()
            .x
    };
    let mut reposter_hovered = false;
    let mut reposter_x = sub_clip.left() + artist_w + pre_w;
    let mut reposter_w = 0.0_f32;
    if let Some(by) = reposter_name {
        let rem_w = (sub_clip.right() - reposter_x).max(0.0);
        if rem_w > 4.0 {
            let rg = ui
                .painter()
                .layout_no_wrap(by.to_string(), regular(12.0), TEXT_SECONDARY);
            reposter_w = rg.size().x.min(rem_w);
            if let Some(rid) = meta.reposter_id {
                let rp_hit = Rect::from_min_size(
                    pos2(reposter_x, sub_clip.top()),
                    vec2(reposter_w, sub_clip.height()),
                );
                let rp_resp = ui.interact(
                    rp_hit,
                    ui.id().with(("track_reposter", track.id, index, rid)),
                    Sense::click(),
                );
                reposter_hovered = rp_resp.hovered();
                if rp_resp.clicked() {
                    link_clicked = true;
                    action.open_artist = Some(rid);
                }
            }
        }
    } else {
        reposter_x = sub_clip.left() + artist_w;
    }

    if play_resp.clicked() && !link_clicked {
        action.play = true;
    }

    let artist_col = if artist_hovered {
        TEXT_PRIMARY
    } else {
        TEXT_SECONDARY
    };
    let artist_g = ui
        .painter()
        .layout_no_wrap(track.artist.clone(), regular(12.0), artist_col);
    let artist_y = sub_clip.center().y - artist_g.size().y * 0.5;
    let artist_h = artist_g.size().y;
    ui.painter()
        .with_clip_rect(sub_clip)
        .galley(pos2(sub_clip.left(), artist_y), artist_g, artist_col);
    if artist_hovered {
        let ul_y = (artist_y + artist_h - 1.0).min(sub_clip.bottom() - 0.5);
        ui.painter().line_segment(
            [pos2(sub_clip.left(), ul_y), pos2(sub_clip.left() + artist_w, ul_y)],
            Stroke::new(1.0_f32, TEXT_SECONDARY),
        );
    }

    let mut cur_x = sub_clip.left() + artist_w;
    if !pre_reposter.is_empty() && cur_x + 4.0 < sub_clip.right() {
        let g = ui
            .painter()
            .layout_no_wrap(pre_reposter, regular(12.0), TEXT_MUTED);
        let gy = sub_clip.center().y - g.size().y * 0.5;
        let gw = g.size().x;
        ui.painter()
            .with_clip_rect(sub_clip)
            .galley(pos2(cur_x, gy), g, TEXT_MUTED);
        cur_x += gw;
    }

    if let Some(by) = reposter_name {
        if cur_x + 4.0 < sub_clip.right() {
            let col = if reposter_hovered {
                TEXT_PRIMARY
            } else {
                TEXT_SECONDARY
            };
            let g = ui.painter().layout_no_wrap(by.to_string(), regular(12.0), col);
            let gy = sub_clip.center().y - g.size().y * 0.5;
            let gh = g.size().y;
            let gw = g.size().x;
            ui.painter()
                .with_clip_rect(sub_clip)
                .galley(pos2(cur_x, gy), g, col);
            if reposter_hovered {
                let ul_y = (gy + gh - 1.0).min(sub_clip.bottom() - 0.5);
                ui.painter().line_segment(
                    [pos2(reposter_x, ul_y), pos2(reposter_x + reposter_w, ul_y)],
                    Stroke::new(1.0_f32, TEXT_SECONDARY),
                );
            }
            cur_x += gw;
        }
    }

    if !post_reposter.is_empty() && cur_x + 4.0 < sub_clip.right() {
        let g = ui
            .painter()
            .layout_no_wrap(post_reposter, regular(12.0), TEXT_MUTED);
        let gy = sub_clip.center().y - g.size().y * 0.5;
        ui.painter()
            .with_clip_rect(sub_clip)
            .galley(pos2(cur_x, gy), g, TEXT_MUTED);
    }

    // Aligned right-hand controls.
    let controls_rect = Rect::from_min_max(
        pos2(play_rect.right() + 4.0, row_rect.top()),
        pos2(row_rect.right() - right_pad, row_rect.bottom()),
    );
    ui.scope_builder(
        egui::UiBuilder::new()
            .id_salt(("track_ctrl", track.id, index))
            .max_rect(controls_rect)
            .layout(Layout::right_to_left(Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;

            // Right-aligned tabular duration.
            let (dur_rect, _) = ui.allocate_exact_size(vec2(dur_w, 24.0), Sense::hover());
            ui.painter().text(
                pos2(dur_rect.right(), dur_rect.center().y),
                Align2::RIGHT_CENTER,
                format_duration_ms(track.duration_ms),
                mono(11.0),
                TEXT_MUTED,
            );

            match mode {
                TrackRowMode::Standard => {
                    if hovered {
                        if ghost_icon_btn(
                            ui,
                            vec2(28.0, 28.0),
                            false,
                            false,
                            tr(lang, "Add to queue", "В очередь"),
                            pal,
                            |p, c, col| icons::draw_plus(p, c, 6.0, col),
                        )
                        .clicked()
                        {
                            action.add_to_queue = true;
                        }
                        if ghost_icon_btn(
                            ui,
                            vec2(28.0, 28.0),
                            false,
                            false,
                            tr(lang, "Add to playlist", "В плейлист"),
                            pal,
                            |p, c, col| icons::draw_playlist_add(p, c, 6.0, col),
                        )
                        .clicked()
                        {
                            action.add_to_playlist = true;
                        }
                    } else {
                        ui.allocate_exact_size(vec2(60.0, 28.0), Sense::hover());
                    }
                }
                TrackRowMode::Queue => {
                    if ghost_icon_btn(
                        ui,
                        vec2(28.0, 28.0),
                        false,
                        false,
                        tr(lang, "Remove from queue", "Удалить из очереди"),
                        pal,
                        |p, c, col| {
                            let c_dim = if hovered { col } else { TEXT_MUTED };
                            icons::draw_close(p, c, c_dim);
                        },
                    )
                    .clicked()
                    {
                        action.remove = true;
                    }
                    if hovered {
                        if ghost_icon_btn(
                            ui,
                            vec2(28.0, 28.0),
                            false,
                            false,
                            tr(lang, "Add to playlist", "В плейлист"),
                            pal,
                            |p, c, col| icons::draw_playlist_add(p, c, 6.0, col),
                        )
                        .clicked()
                        {
                            action.add_to_playlist = true;
                        }
                    } else {
                        ui.allocate_exact_size(vec2(28.0, 28.0), Sense::hover());
                    }
                }
                TrackRowMode::EditablePlaylist {
                    can_move_up,
                    can_move_down,
                } => {
                    if hovered {
                        if ghost_icon_btn(
                            ui,
                            vec2(26.0, 28.0),
                            false,
                            false,
                            tr(lang, "Remove from playlist", "Удалить из плейлиста"),
                            pal,
                            |p, c, col| icons::draw_close(p, c, col),
                        )
                        .clicked()
                        {
                            action.remove = true;
                        }
                        if can_move_down {
                            if ghost_icon_btn(
                                ui,
                                vec2(24.0, 28.0),
                                false,
                                false,
                                tr(lang, "Move down", "Ниже"),
                                pal,
                                |p, c, col| icons::draw_chevron_down(p, c, 5.2, col),
                            )
                            .clicked()
                            {
                                action.move_down = true;
                            }
                        } else {
                            ui.allocate_exact_size(vec2(24.0, 28.0), Sense::hover());
                        }
                        if can_move_up {
                            if ghost_icon_btn(
                                ui,
                                vec2(24.0, 28.0),
                                false,
                                false,
                                tr(lang, "Move up", "Выше"),
                                pal,
                                |p, c, col| icons::draw_chevron_up(p, c, 5.2, col),
                            )
                            .clicked()
                            {
                                action.move_up = true;
                            }
                        } else {
                            ui.allocate_exact_size(vec2(24.0, 28.0), Sense::hover());
                        }
                    } else {
                        ui.allocate_exact_size(vec2(82.0, 28.0), Sense::hover());
                    }
                }
            }

            // Download track with metadata & cover art (visible on hover or while saving).
            if hovered || meta.is_downloading {
                let tip = if meta.is_downloading {
                    tr(lang, "Downloading...", "Скачивание...")
                } else {
                    tr(lang, "Download track", "Скачать трек")
                };
                if ghost_icon_btn(
                    ui,
                    vec2(28.0, 28.0),
                    meta.is_downloading,
                    meta.is_downloading,
                    tip,
                    pal,
                    |p, c, col| icons::draw_download(p, c, 5.6, col),
                )
                .clicked()
                    && !meta.is_downloading
                {
                    action.download = true;
                }
            } else {
                ui.allocate_exact_size(vec2(28.0, 28.0), Sense::hover());
            }

            // Copy SoundCloud link (revealed cleanly on row hover).
            if has_link {
                if hovered {
                    if ghost_icon_btn(
                        ui,
                        vec2(28.0, 28.0),
                        false,
                        false,
                        tr(lang, "Copy link", "Скопировать ссылку"),
                        pal,
                        |p, c, col| icons::draw_link(p, c, 5.6, col),
                    )
                    .clicked()
                    {
                        action.copy_link = true;
                    }
                } else {
                    ui.allocate_exact_size(vec2(28.0, 28.0), Sense::hover());
                }
            }

            // Like toggle (visible when liked or row hovered).
            if can_like {
                if track.liked || hovered {
                    let r = ghost_icon_btn(
                        ui,
                        vec2(28.0, 28.0),
                        track.liked,
                        false,
                        if track.liked {
                            tr(lang, "Unlike", "Убрать лайк")
                        } else {
                            tr(lang, "Like", "Лайк")
                        },
                        pal,
                        |p, c, col| {
                            icons::draw_heart(
                                p,
                                c,
                                5.5,
                                track.liked,
                                if track.liked { pal.accent } else { col },
                            );
                        },
                    );
                    if r.clicked() {
                        action.toggle_like = true;
                    }
                } else {
                    ui.allocate_exact_size(vec2(28.0, 28.0), Sense::hover());
                }
            }
        },
    );

    action
}

/// Quiet metadata tag (`256K AAC`, `Synced`, `Go+`) with 2px micro-radius.
pub fn mono_tag(ui: &mut Ui, text: &str, fg: Color32, pal: &Palette) {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), mono(11.0), fg);
    let size = vec2(galley.size().x + 12.0, 20.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect_filled(rect, RADIUS_SM, pal.bg_elevated);
        p.rect_stroke(
            rect,
            RADIUS_SM,
            Stroke::new(1.0_f32, pal.border_subtle),
            StrokeKind::Inside,
        );
        p.galley(
            pos2(
                rect.center().x - galley.size().x * 0.5,
                rect.center().y - galley.size().y * 0.5,
            ),
            galley,
            fg,
        );
    }
}
