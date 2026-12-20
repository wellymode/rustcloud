//! Bottom 88px player dock on a strict 4px grid (16px equal padding on all 4 sides),
//! borderless vector transport controls, centered seek bar with flanking tabular timecodes,
//! quiet Lyrics ghost toggle, quality tag, and volume bar.

use egui::{pos2, vec2, Align, Align2, Color32, Layout, Rect, Sense, Stroke, Ui};

use crate::artwork::ArtworkCache;
use crate::config::Language;
use crate::i18n::tr;
use crate::models::{RepeatMode, StreamQuality, Track};
use crate::ui::icons;
use crate::ui::theme::{
    contrast_ink_on, format_duration_secs, mix_color, mono, regular, semibold, Palette, HQ_GREEN,
    PREVIEW_AMBER, RADIUS_CTRL, RADIUS_SM, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use crate::ui::widgets::{ghost_icon_btn, mono_tag, paint_clipped_text, paint_square_cover};

pub const PLAYER_BAR_HEIGHT: f32 = 88.0;
const BAR_PAD: f32 = 16.0;

pub struct PlayerBarAction {
    pub toggle_play: bool,
    pub next: bool,
    pub prev: bool,
    pub toggle_shuffle: bool,
    pub cycle_repeat: bool,
    pub seek_to: Option<f64>,
    pub toggle_like: bool,
    pub download: bool,
    pub copy_link: bool,
    pub add_to_playlist: bool,
    pub open_artist: Option<u64>,
    pub toggle_lyrics: bool,
    pub toggle_eq: bool,
    pub set_volume: Option<f32>,
    pub commit_volume: bool,
    pub toggle_mute: bool,
}

#[allow(clippy::too_many_arguments)]
pub fn show_player_bar(
    ui: &mut Ui,
    ctx: &egui::Context,
    artwork: &mut ArtworkCache,
    current_track: Option<&Track>,
    loading_track: Option<&Track>,
    is_playing: bool,
    is_buffering: bool,
    position_secs: f64,
    duration_secs: f64,
    quality: Option<StreamQuality>,
    shuffle: bool,
    repeat: RepeatMode,
    volume: f32,
    muted: bool,
    lyrics_open: bool,
    eq_open: bool,
    eq_active: bool,
    can_like: bool,
    is_downloading: bool,
    scrub_secs: &mut Option<f64>,
    lang: Language,
    pal: &Palette,
) -> PlayerBarAction {
    let mut act = PlayerBarAction {
        toggle_play: false,
        next: false,
        prev: false,
        toggle_shuffle: false,
        cycle_repeat: false,
        seek_to: None,
        toggle_like: false,
        download: false,
        copy_link: false,
        add_to_playlist: false,
        open_artist: None,
        toggle_lyrics: false,
        toggle_eq: false,
        set_volume: None,
        commit_volume: false,
        toggle_mute: false,
    };

    let full = ui.max_rect();
    let p = ui.painter();
    p.line_segment(
        [pos2(full.left(), full.top()), pos2(full.right(), full.top())],
        Stroke::new(1.0_f32, pal.border_subtle),
    );

    // Uniform 16px outer margin on all four sides -> 56px body height.
    let body = Rect::from_min_max(
        pos2(full.left() + BAR_PAD, full.top() + BAR_PAD),
        pos2(full.right() - BAR_PAD, full.bottom() - BAR_PAD),
    );
    let w = body.width();
    let col_gap = BAR_PAD;
    let left_w = (w * 0.31).clamp(160.0, 356.0);
    let right_w = (w * 0.27).clamp(168.0, 296.0);

    let left_rect = Rect::from_min_size(body.left_top(), vec2(left_w, body.height()));
    let right_rect =
        Rect::from_min_max(pos2(body.right() - right_w, body.top()), body.right_bottom());
    let center_rect = Rect::from_min_max(
        pos2(left_rect.right() + col_gap, body.top()),
        pos2(right_rect.left() - col_gap, body.bottom()),
    );

    // ── Left: 48×48 Cover + Title / Artist + Like ──
    ui.scope_builder(
        egui::UiBuilder::new()
            .id_salt("player_left")
            .max_rect(left_rect)
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let (art_rect, _) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::hover());
            let tex = current_track
                .and_then(|t| t.artwork_url.as_deref())
                .and_then(|u| artwork.get_or_request(ctx, u));
            paint_square_cover(ui, art_rect, tex, current_track.is_some(), pal);

            ui.add_space(12.0);

            let show_dl_btn = current_track.is_some() && left_rect.width() >= 216.0;
            let show_pl_btn = current_track.is_some() && left_rect.width() >= 248.0;
            let show_link_btn = current_track
                .and_then(|t| t.share_url())
                .is_some()
                && left_rect.width() >= 284.0;
            let btns_reserve = if current_track.is_some() {
                (if can_like { 32.0 } else { 0.0 })
                    + (if show_dl_btn { 32.0 } else { 0.0 })
                    + (if show_pl_btn { 32.0 } else { 0.0 })
                    + (if show_link_btn { 32.0 } else { 0.0 })
                    + 4.0
            } else {
                0.0
            };
            let text_w = (left_rect.right() - ui.cursor().left() - btns_reserve - 4.0).max(40.0);
            let (txt_rect, _) = ui.allocate_exact_size(vec2(text_w, 40.0), Sense::hover());

            if let Some(track) = current_track {
                let t_clip = Rect::from_min_size(
                    pos2(txt_rect.left(), txt_rect.center().y - 19.0),
                    vec2(text_w, 20.0),
                );
                let a_clip = Rect::from_min_size(
                    pos2(txt_rect.left(), txt_rect.center().y + 1.0),
                    vec2(text_w, 18.0),
                );
                paint_clipped_text(ui, t_clip, &track.title, semibold(13.0), TEXT_PRIMARY);

                let mut artist_hovered = false;
                if let Some(aid) = track.artist_id {
                    let a_resp = ui.interact(
                        a_clip,
                        ui.id().with(("player_artist", track.id)),
                        Sense::click(),
                    );
                    artist_hovered = a_resp.hovered();
                    if a_resp.clicked() {
                        act.open_artist = Some(aid);
                    }
                }
                paint_clipped_text(
                    ui,
                    a_clip,
                    &track.artist,
                    regular(12.0),
                    if artist_hovered {
                        TEXT_PRIMARY
                    } else {
                        TEXT_SECONDARY
                    },
                );
                if artist_hovered {
                    let g = ui
                        .painter()
                        .layout_no_wrap(track.artist.clone(), regular(12.0), TEXT_PRIMARY);
                    let ul_w = g.size().x.min(a_clip.width());
                    let ul_y = a_clip.bottom() - 1.5;
                    ui.painter().line_segment(
                        [pos2(a_clip.left(), ul_y), pos2(a_clip.left() + ul_w, ul_y)],
                        Stroke::new(1.0_f32, TEXT_SECONDARY),
                    );
                }

                if can_like {
                    ui.add_space(4.0);
                    if ghost_icon_btn(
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
                    )
                    .clicked()
                    {
                        act.toggle_like = true;
                    }
                }

                if show_pl_btn {
                    ui.add_space(4.0);
                    if ghost_icon_btn(
                        ui,
                        vec2(28.0, 28.0),
                        false,
                        false,
                        tr(lang, "Add to playlist", "В плейлист"),
                        pal,
                        |p, c, col| icons::draw_playlist_add(p, c, 5.8, col),
                    )
                    .clicked()
                    {
                        act.add_to_playlist = true;
                    }
                }

                if show_dl_btn {
                    ui.add_space(4.0);
                    let dl_tip = if is_downloading {
                        tr(lang, "Downloading...", "Скачивание...")
                    } else {
                        tr(lang, "Download track", "Скачать трек")
                    };
                    if ghost_icon_btn(
                        ui,
                        vec2(28.0, 28.0),
                        is_downloading,
                        is_downloading,
                        dl_tip,
                        pal,
                        |p, c, col| icons::draw_download(p, c, 5.6, col),
                    )
                    .clicked()
                        && !is_downloading
                    {
                        act.download = true;
                    }
                }

                if show_link_btn {
                    ui.add_space(4.0);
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
                        act.copy_link = true;
                    }
                }
            } else if let Some(pending) = loading_track {
                let t_clip = Rect::from_min_size(
                    pos2(txt_rect.left(), txt_rect.center().y - 19.0),
                    vec2(text_w, 20.0),
                );
                let a_clip = Rect::from_min_size(
                    pos2(txt_rect.left(), txt_rect.center().y + 1.0),
                    vec2(text_w, 18.0),
                );
                paint_clipped_text(ui, t_clip, &pending.title, semibold(13.0), TEXT_SECONDARY);
                paint_clipped_text(
                    ui,
                    a_clip,
                    tr(lang, "Loading...", "Загрузка..."),
                    regular(12.0),
                    TEXT_MUTED,
                );
            } else {
                let g = ui.painter().layout_no_wrap(
                    tr(lang, "Nothing playing", "Ничего не играет").to_string(),
                    regular(12.0),
                    TEXT_MUTED,
                );
                ui.painter().galley(
                    pos2(txt_rect.left(), txt_rect.center().y - g.size().y * 0.5),
                    g,
                    TEXT_MUTED,
                );
            }
        },
    );

    // ── Center: Top Vector Transport Row (32px) + 8px Gap + Bottom Seek Row (16px) ──
    let transport_h = 32.0;
    let seek_row_h = 16.0;
    let transport_rect =
        Rect::from_min_size(center_rect.left_top(), vec2(center_rect.width(), transport_h));
    let seek_row_rect = Rect::from_min_max(
        pos2(center_rect.left(), center_rect.bottom() - seek_row_h),
        center_rect.right_bottom(),
    );

    // 32 + 8 + 32 + 8 + 36 + 8 + 32 + 8 + 32 = 196px (exact centered icon group)
    let group_w = 196.0_f32;
    let group_left = (transport_rect.center().x - group_w * 0.5).max(transport_rect.left());
    let group_rect = Rect::from_min_size(
        pos2(group_left, transport_rect.top()),
        vec2(group_w.min(transport_rect.width()), transport_h),
    );

    ui.scope_builder(
        egui::UiBuilder::new()
            .id_salt("player_transport")
            .max_rect(group_rect)
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;

            // Shuffle ghost icon
            if ghost_icon_btn(
                ui,
                vec2(32.0, 32.0),
                shuffle,
                true,
                if shuffle {
                    tr(lang, "Shuffle: On", "Перемешивание: Вкл")
                } else {
                    tr(lang, "Shuffle: Off", "Перемешивание: Выкл")
                },
                pal,
                |p, c, col| {
                    icons::draw_shuffle(p, c, 6.5, col);
                },
            )
            .clicked()
            {
                act.toggle_shuffle = true;
            }

            // Previous ghost icon
            if ghost_icon_btn(
                ui,
                vec2(32.0, 32.0),
                false,
                false,
                tr(lang, "Previous (Ctrl+Left)", "Предыдущий (Ctrl+Left)"),
                pal,
                |p, c, col| {
                    icons::draw_prev(p, c, 6.0, col);
                },
            )
            .clicked()
            {
                act.prev = true;
            }

            // Primary Play / Pause button (36×32, 4px micro-radius, fast hover/press micro-scale)
            let (pp_rect, pp_resp) = ui.allocate_exact_size(vec2(36.0, 32.0), Sense::click());
            if ui.is_rect_visible(pp_rect) {
                let hov_t = ctx.animate_bool_with_time(pp_resp.id.with("h"), pp_resp.hovered(), 0.10);
                let prs_t = ctx.animate_bool_with_time(
                    pp_resp.id.with("p"),
                    pp_resp.is_pointer_button_down_on(),
                    0.07,
                );
                let p = ui.painter();
                let hov_fill = mix_color(pal.accent, Color32::WHITE, hov_t * 0.55);
                let fill = mix_color(hov_fill, Color32::from_rgb(196, 196, 204), prs_t * 0.75);
                let ink = contrast_ink_on(fill);
                let draw_rect = pp_rect.shrink(prs_t * 1.0);
                p.rect_filled(draw_rect, RADIUS_CTRL, fill);
                if is_playing {
                    icons::draw_pause(p, draw_rect.center(), 6.0, ink);
                } else {
                    icons::draw_play(p, draw_rect.center(), 6.5, ink);
                }
            }
            if pp_resp
                .on_hover_text(tr(lang, "Play / Pause (Space)", "Воспроизвести / Пауза (Space)"))
                .clicked()
            {
                act.toggle_play = true;
            }

            // Next ghost icon
            if ghost_icon_btn(
                ui,
                vec2(32.0, 32.0),
                false,
                false,
                tr(lang, "Next (Ctrl+Right)", "Следующий (Ctrl+Right)"),
                pal,
                |p, c, col| {
                    icons::draw_next(p, c, 6.0, col);
                },
            )
            .clicked()
            {
                act.next = true;
            }

            // Repeat ghost icon (Off / All / One with crisp `1` indicator)
            let repeat_tip = match repeat {
                RepeatMode::Off => tr(lang, "Repeat: Off", "Повтор: Выкл"),
                RepeatMode::All => tr(lang, "Repeat: All", "Повтор: Все"),
                RepeatMode::One => tr(lang, "Repeat: One", "Повтор: Один трек"),
            };
            if ghost_icon_btn(
                ui,
                vec2(32.0, 32.0),
                repeat != RepeatMode::Off,
                true,
                repeat_tip,
                pal,
                |p, c, col| {
                    icons::draw_repeat(p, c, 6.5, repeat == RepeatMode::One, col);
                },
            )
            .clicked()
            {
                act.cycle_repeat = true;
            }
        },
    );

    // Seek bar row: [0:00]  [━━━━━━━━───]  [0:00]
    let effective_dur = duration_secs.max(
        current_track
            .map(|t| t.duration_ms as f64 / 1000.0)
            .unwrap_or(0.0),
    );
    let shown_pos = scrub_secs.unwrap_or(position_secs);
    let frac = if effective_dur > 0.1 {
        (shown_pos / effective_dur).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };

    let time_w = 40.0;
    let time_gap = 12.0;
    let left_time_rect =
        Rect::from_min_size(seek_row_rect.left_top(), vec2(time_w, seek_row_h));
    let right_time_rect = Rect::from_min_max(
        pos2(seek_row_rect.right() - time_w, seek_row_rect.top()),
        seek_row_rect.right_bottom(),
    );
    let seek_hit = Rect::from_min_max(
        pos2(left_time_rect.right() + time_gap, seek_row_rect.top() - 2.0),
        pos2(
            (right_time_rect.left() - time_gap).max(left_time_rect.right() + time_gap + 24.0),
            seek_row_rect.bottom() + 2.0,
        ),
    );

    let seek_resp = ui.interact(
        seek_hit,
        ui.id().with("seek_bar_center"),
        Sense::click_and_drag(),
    );

    if current_track.is_some() && effective_dur > 0.1 {
        if seek_resp.dragged() || seek_resp.clicked() {
            if let Some(ptr) = seek_resp.interact_pointer_pos() {
                let f = ((ptr.x - seek_hit.left()) / seek_hit.width().max(1.0)).clamp(0.0, 1.0);
                let target = f64::from(f) * effective_dur;
                if seek_resp.dragged() {
                    *scrub_secs = Some(target);
                } else {
                    *scrub_secs = None;
                    act.seek_to = Some(target);
                }
            }
        }
        if seek_resp.drag_stopped() {
            if let Some(target) = scrub_secs.take() {
                act.seek_to = Some(target);
            }
        }
    } else {
        *scrub_secs = None;
    }

    let p = ui.painter();
    p.text(
        pos2(left_time_rect.right(), left_time_rect.center().y),
        Align2::RIGHT_CENTER,
        format_duration_secs(shown_pos),
        mono(11.0),
        TEXT_MUTED,
    );
    p.text(
        pos2(right_time_rect.left(), right_time_rect.center().y),
        Align2::LEFT_CENTER,
        format_duration_secs(effective_dur),
        mono(11.0),
        TEXT_MUTED,
    );

    let active_seek = seek_resp.hovered() || seek_resp.dragged();
    let seek_t = ctx.animate_bool_with_time(seek_resp.id.with("act"), active_seek, 0.11);
    let bar_h = 3.0 + 1.5 * seek_t;
    let track_bg = Rect::from_center_size(
        pos2(seek_hit.center().x, seek_row_rect.center().y),
        vec2(seek_hit.width(), bar_h),
    );
    p.rect_filled(track_bg, RADIUS_SM, pal.bg_active);
    if frac > 0.0 {
        let fill_x = track_bg.left() + track_bg.width() * frac;
        let filled = Rect::from_min_max(track_bg.left_top(), pos2(fill_x, track_bg.bottom()));
        p.rect_filled(filled, RADIUS_SM, pal.accent);
        if seek_t > 0.04 {
            let k = 10.0 * seek_t;
            let knob = Rect::from_center_size(pos2(fill_x, track_bg.center().y), vec2(k, k));
            p.rect_filled(knob, RADIUS_SM, Color32::WHITE);
        }
    }

    // ── Right: Volume + Mute + Equalizer + Lyrics + Quality Tag ──
    ui.scope_builder(
        egui::UiBuilder::new()
            .id_salt("player_right")
            .max_rect(right_rect)
            .layout(Layout::right_to_left(Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;

            let vol_w = if right_rect.width() < 220.0 { 64.0 } else { 80.0 };
            let (vol_rect, vol_resp) =
                ui.allocate_exact_size(vec2(vol_w, 24.0), Sense::click_and_drag());
            let effective_vol = if muted { 0.0 } else { volume.clamp(0.0, 1.0) };
            if vol_resp.dragged() || vol_resp.clicked() {
                if let Some(ptr) = vol_resp.interact_pointer_pos() {
                    let v =
                        ((ptr.x - vol_rect.left()) / vol_rect.width().max(1.0)).clamp(0.0, 1.0);
                    act.set_volume = Some(v);
                }
            }
            if vol_resp.drag_stopped() || vol_resp.clicked() {
                act.commit_volume = true;
            }
            if ui.is_rect_visible(vol_rect) {
                let p = ui.painter();
                let active_vol = vol_resp.hovered() || vol_resp.dragged();
                let vol_t = ctx.animate_bool_with_time(vol_resp.id.with("act"), active_vol, 0.11);
                let h = 3.0 + 1.5 * vol_t;
                let track = Rect::from_center_size(vol_rect.center(), vec2(vol_rect.width(), h));
                p.rect_filled(track, RADIUS_SM, pal.bg_active);
                let fill_w = track.width() * effective_vol;
                if fill_w > 0.5 {
                    let filled =
                        Rect::from_min_size(track.left_top(), vec2(fill_w, track.height()));
                    p.rect_filled(
                        filled,
                        RADIUS_SM,
                        mix_color(TEXT_PRIMARY, pal.accent, vol_t),
                    );
                }
                if vol_t > 0.04 {
                    let k = 10.0 * vol_t;
                    let knob = Rect::from_center_size(
                        pos2(track.left() + fill_w, track.center().y),
                        vec2(k, k),
                    );
                    p.rect_filled(knob, RADIUS_SM, Color32::WHITE);
                }
            }

            // Mute ghost icon
            if ghost_icon_btn(
                ui,
                vec2(32.0, 32.0),
                muted,
                false,
                if muted {
                    tr(lang, "Unmute", "Включить звук")
                } else {
                    tr(lang, "Mute", "Выключить звук")
                },
                pal,
                |p, c, col| {
                    icons::draw_volume(p, c, 6.5, muted || volume <= 0.001, col);
                },
            )
            .clicked()
            {
                act.toggle_mute = true;
            }

            // Equalizer ghost icon with active dot when EQ is enabled or popover is open
            if ghost_icon_btn(
                ui,
                vec2(32.0, 32.0),
                eq_active || eq_open,
                true,
                if eq_active {
                    tr(lang, "Equalizer: On (Ctrl+E)", "Эквалайзер: Вкл (Ctrl+E)")
                } else {
                    tr(lang, "Equalizer (Ctrl+E)", "Эквалайзер (Ctrl+E)")
                },
                pal,
                |p, c, col| {
                    icons::draw_equalizer(p, c, 6.2, col);
                },
            )
            .clicked()
            {
                act.toggle_eq = true;
            }

            // Lyrics ghost icon with Spotify-style active dot
            if ghost_icon_btn(
                ui,
                vec2(32.0, 32.0),
                lyrics_open,
                true,
                tr(lang, "Lyrics (Ctrl+L)", "Текст (Ctrl+L)"),
                pal,
                |p, c, col| {
                    icons::draw_lyrics_glyph(p, c, 6.0, col);
                },
            )
            .clicked()
            {
                act.toggle_lyrics = true;
            }

            // Quiet quality / loading badge when room permits.
            if ui.available_width() >= 48.0 {
                if is_buffering {
                    mono_tag(ui, tr(lang, "Loading", "Загрузка"), pal.accent, pal);
                } else if let Some(q) = quality {
                    let fg = if q.is_hq() {
                        HQ_GREEN
                    } else if q.is_preview() {
                        PREVIEW_AMBER
                    } else {
                        TEXT_SECONDARY
                    };
                    mono_tag(ui, q.badge(), fg, pal);
                }
            }
        },
    );

    act
}
