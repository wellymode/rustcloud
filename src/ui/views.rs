//! Main center content views: For You, Search, Following, Likes, Playlists, Queue, and Settings.
//! Built on a strict 4px spacing grid with Sentence case copy and quiet chrome.

use egui::{
    pos2, vec2, Align, Layout, Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, Ui,
};

use crate::api::feed::MAX_FEED_ITEMS;
use crate::api::oauth_login::OAuthLoginMode;
use crate::api::updates::{UpdateStatus, APP_VERSION};
use crate::config::{ThemeMode, CACHE_LIMIT_PRESETS_MB, MIN_WINDOW_OPACITY};
use crate::models::{FeedFilter, ForYouTab, PlaylistFilter, SearchMode, Track};
use crate::ui::equalizer;
use crate::ui::icons;
use crate::ui::profile_view;
use crate::ui::theme::{
    contrast_ink_on, format_relative_age, mix_color, mono, regular, scale_alpha, semibold,
    Palette, ERROR_RED, HQ_GREEN, RADIUS_CARD, RADIUS_CTRL, RADIUS_SM, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY, ZERO_RADIUS,
};
use crate::ui::widgets::{
    back_button, ghost_icon_btn, keycap, mono_tag, paint_clipped_text, paint_square_cover,
    segmented_option, studio_slider, styled_text_input, track_row_with_meta, ui_button,
    TrackRowMeta, TrackRowMode,
};
use crate::ui::RustCloudApp;

fn track_count_label(n: usize) -> String {
    if n == 1 {
        "1 track".to_string()
    } else {
        format!("{n} tracks")
    }
}

fn mix_count_label(n: usize) -> String {
    if n == 1 {
        "1 mix".to_string()
    } else {
        format!("{n} mixes")
    }
}

pub fn show_recommendations(
    app: &mut RustCloudApp,
    ui: &mut Ui,
    ctx: &egui::Context,
    pal: &Palette,
) {
    // ── Recommended Mix / Station Detail View ──────────────────────────────────
    if app.for_you_tab == ForYouTab::MoreOfWhatYouLike {
        if let Some(pl_id) = app.rec_selected_playlist_id {
            if let Some(rec) = app.find_recommended_playlist(pl_id).cloned() {
                let pl = rec.playlist;
                let count_str = if pl.tracks.is_empty() && pl.track_count == 0 {
                    if app.rec_playlist_tracks_loading {
                        "Loading...".to_string()
                    } else {
                        String::new()
                    }
                } else {
                    track_count_label(pl.tracks.len().max(pl.track_count))
                };
                section_header(ui, &pl.title, &count_str, pal);

                let mut go_back = false;
                let mut play_all = false;
                let mut save_cloud = false;
                let mut copy_pl_url: Option<String> = None;
                let mut open_creator: Option<u64> = None;
                let pl_share_url = pl.share_url();

                egui::Frame::NONE
                    .fill(pal.bg_inner_header)
                    .inner_margin(egui::Margin::symmetric(20, 12))
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                            if back_button(ui, ctx, pal) {
                                go_back = true;
                            }

                            if !pl.tracks.is_empty()
                                && ui_button(ui, "Play all", true, false, 32.0, pal).clicked()
                            {
                                play_all = true;
                            }

                            if app.user.is_some()
                                && !pl.tracks.is_empty()
                                && ui_button(ui, "Save to playlists", false, false, 32.0, pal)
                                    .clicked()
                            {
                                save_cloud = true;
                            }

                            if let Some(ref url) = pl_share_url {
                                if ghost_icon_btn(
                                    ui,
                                    vec2(32.0, 32.0),
                                    false,
                                    false,
                                    "Copy link",
                                    pal,
                                    |p, c, col| icons::draw_link(p, c, 5.8, col),
                                )
                                .clicked()
                                {
                                    copy_pl_url = Some(url.clone());
                                }
                            }

                            if let Some(cid) = pl.creator_id {
                                let resp = ui.add(
                                    egui::Button::new(
                                        RichText::new(format!("by {}", pl.creator))
                                            .font(regular(12.0))
                                            .color(TEXT_SECONDARY),
                                    )
                                    .frame(false),
                                );
                                if resp.clicked() {
                                    open_creator = Some(cid);
                                }
                            } else if let Some(ref sub) = rec.subtitle {
                                ui.label(
                                    RichText::new(sub).font(regular(12.0)).color(TEXT_MUTED),
                                );
                            } else {
                                ui.label(
                                    RichText::new(format!("by {}", pl.creator))
                                        .font(regular(12.0))
                                        .color(TEXT_SECONDARY),
                                );
                            }
                        });
                    });

                if go_back {
                    app.close_recommended_playlist();
                    return;
                }
                if let Some(cid) = open_creator {
                    app.open_artist(cid);
                    return;
                }
                if let Some(url) = copy_pl_url {
                    app.copy_link(ctx, &url);
                }
                if save_cloud && !pl.tracks.is_empty() {
                    app.create_cloud_playlist(&pl.title, false, pl.tracks.clone());
                }
                if play_all && !pl.tracks.is_empty() {
                    app.play_from_list(pl.tracks.clone(), 0);
                }

                if pl.tracks.is_empty() {
                    ui.add_space(48.0);
                    ui.vertical_centered(|ui| {
                        let msg = if app.rec_playlist_tracks_loading {
                            "Loading tracks..."
                        } else {
                            "No tracks in this mix"
                        };
                        ui.label(RichText::new(msg).font(regular(12.0)).color(TEXT_MUTED));
                    });
                    return;
                }

                let current_id = app.current_track().map(|t| t.id);
                let loading_id = app.loading_track_id();
                let is_playing = app.audio_snap.is_playing;
                let can_like = app.user.is_some();

                let mut play_idx: Option<usize> = None;
                let mut toggle_like: Option<(u64, bool)> = None;
                let mut copy_link_url: Option<String> = None;
                let mut enqueue_track: Option<Track> = None;
                let mut pick_playlist_track: Option<Track> = None;
                let mut open_artist: Option<u64> = None;

                ScrollArea::vertical()
                    .id_salt(("rec_playlist_tracks", pl.id))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add_space(4.0);
                        for (idx, track) in pl.tracks.iter().enumerate() {
                            let act = track_row_with_meta(
                                ui,
                                ctx,
                                &mut app.artwork,
                                idx,
                                track,
                                current_id == Some(track.id),
                                is_playing,
                                can_like,
                                TrackRowMode::Standard,
                                TrackRowMeta {
                                    is_loading: loading_id == Some(track.id),
                                    ..TrackRowMeta::default()
                                },
                                pal,
                            );
                            if act.play {
                                play_idx = Some(idx);
                            }
                            if act.toggle_like {
                                toggle_like = Some((track.id, !track.liked));
                            }
                            if act.copy_link {
                                copy_link_url = track.share_url();
                            }
                            if act.add_to_queue {
                                enqueue_track = Some(track.clone());
                            }
                            if act.add_to_playlist {
                                pick_playlist_track = Some(track.clone());
                            }
                            if let Some(aid) = act.open_artist {
                                open_artist = Some(aid);
                            }
                        }
                        ui.add_space(16.0);
                    });

                if let Some(idx) = play_idx {
                    app.play_from_list(pl.tracks, idx);
                }
                if let Some((tid, liked)) = toggle_like {
                    app.toggle_like(tid, liked);
                }
                if let Some(url) = copy_link_url {
                    app.copy_link(ctx, &url);
                }
                if let Some(track) = enqueue_track {
                    app.enqueue_track(track);
                }
                if let Some(track) = pick_playlist_track {
                    app.open_playlist_picker(track);
                }
                if let Some(aid) = open_artist {
                    app.open_artist(aid);
                }
                return;
            } else {
                app.close_recommended_playlist();
            }
        }
    }

    // ── Header + Segmented Sub-tab Toolbar ─────────────────────────────────────
    let (header_title, header_meta) = match app.for_you_tab {
        ForYouTab::MoreOfWhatYouLike => {
            let pl_count = app.rec_playlists.len();
            let tr_count = app.rec_tracks.len();
            let meta = if app.rec_loading && pl_count == 0 && tr_count == 0 {
                "Loading...".to_string()
            } else if pl_count > 0 && tr_count > 0 {
                format!(
                    "{} · {}",
                    mix_count_label(pl_count),
                    track_count_label(tr_count)
                )
            } else if pl_count > 0 {
                mix_count_label(pl_count)
            } else if tr_count > 0 {
                track_count_label(tr_count)
            } else {
                String::new()
            };
            ("Made for you", meta)
        }
        ForYouTab::RecentlyPlayed => {
            let meta = if !app.play_history.is_empty() {
                track_count_label(app.play_history.len())
            } else {
                String::new()
            };
            ("Recently played", meta)
        }
    };
    section_header(ui, header_title, &header_meta, pal);

    let mut trigger_refresh = false;
    let mut trigger_play_tracks = false;
    let mut trigger_play_history = false;
    let mut trigger_more_like_recent = false;
    let mut trigger_clear_history = false;
    let mut trigger_reset_basis = false;

    let sel_tab = match app.for_you_tab {
        ForYouTab::MoreOfWhatYouLike => 0,
        ForYouTab::RecentlyPlayed => 1,
    };
    let has_history = !app.play_history.is_empty();
    let has_rec_tracks = !app.rec_tracks.is_empty();

    egui::Frame::NONE
        .fill(pal.bg_inner_header)
        .inner_margin(egui::Margin::symmetric(20, 12))
        .show(ui, |ui| {
            let min_single_row_w = match app.for_you_tab {
                ForYouTab::MoreOfWhatYouLike => {
                    if has_rec_tracks {
                        540.0
                    } else {
                        430.0
                    }
                }
                ForYouTab::RecentlyPlayed => {
                    if has_history {
                        660.0
                    } else {
                        340.0
                    }
                }
            };
            let narrow = ui.available_width() < min_single_row_w;
            let show_subtab = |ui: &mut Ui, tab: &mut ForYouTab| {
                if let Some(next) = segmented_option(
                    ui,
                    "for_you_subtab",
                    &["Made for you", "Recently played"],
                    sel_tab,
                    pal,
                ) {
                    *tab = match next {
                        1 => ForYouTab::RecentlyPlayed,
                        _ => ForYouTab::MoreOfWhatYouLike,
                    };
                }
            };

            if narrow {
                show_subtab(ui, &mut app.for_you_tab);
                let has_actions = match app.for_you_tab {
                    ForYouTab::MoreOfWhatYouLike => true,
                    ForYouTab::RecentlyPlayed => has_history,
                };
                if has_actions {
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                        match app.for_you_tab {
                            ForYouTab::MoreOfWhatYouLike => {
                                if has_rec_tracks
                                    && ui_button(ui, "Play tracks", true, false, 32.0, pal)
                                        .clicked()
                                {
                                    trigger_play_tracks = true;
                                }
                                let lbl = if app.rec_loading { "Loading..." } else { "Refresh" };
                                if ui_button(ui, lbl, false, false, 32.0, pal).clicked()
                                    && !app.rec_loading
                                {
                                    trigger_refresh = true;
                                }
                            }
                            ForYouTab::RecentlyPlayed => {
                                if has_history
                                    && ui_button(ui, "Play all", true, false, 32.0, pal).clicked()
                                {
                                    trigger_play_history = true;
                                }
                                if has_history
                                    && ui_button(ui, "More like recent", false, false, 32.0, pal)
                                        .clicked()
                                {
                                    trigger_more_like_recent = true;
                                }
                                if has_history
                                    && ui_button(ui, "Clear", false, false, 32.0, pal).clicked()
                                {
                                    trigger_clear_history = true;
                                }
                            }
                        }
                    });
                }
            } else {
                ui.horizontal(|ui| {
                    show_subtab(ui, &mut app.for_you_tab);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        match app.for_you_tab {
                            ForYouTab::MoreOfWhatYouLike => {
                                let lbl = if app.rec_loading { "Loading..." } else { "Refresh" };
                                if ui_button(ui, lbl, false, false, 32.0, pal).clicked()
                                    && !app.rec_loading
                                {
                                    trigger_refresh = true;
                                }
                                if has_rec_tracks
                                    && ui_button(ui, "Play tracks", true, false, 32.0, pal)
                                        .clicked()
                                {
                                    trigger_play_tracks = true;
                                }
                            }
                            ForYouTab::RecentlyPlayed => {
                                if has_history
                                    && ui_button(ui, "Clear", false, false, 32.0, pal).clicked()
                                {
                                    trigger_clear_history = true;
                                }
                                if has_history
                                    && ui_button(ui, "More like recent", false, false, 32.0, pal)
                                        .clicked()
                                {
                                    trigger_more_like_recent = true;
                                }
                                if has_history
                                    && ui_button(ui, "Play all", true, false, 32.0, pal).clicked()
                                {
                                    trigger_play_history = true;
                                }
                            }
                        }
                    });
                });
            }

            if app.for_you_tab == ForYouTab::MoreOfWhatYouLike {
                if let Some(ref basis) = app.rec_basis_label {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(basis).font(regular(12.0)).color(TEXT_MUTED));
                        if app.rec_recent_only || app.rec_focus_track.is_some() {
                            ui.add_space(8.0);
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Blend with likes")
                                            .font(regular(11.0))
                                            .color(pal.accent),
                                    )
                                    .frame(false),
                                )
                                .clicked()
                            {
                                trigger_reset_basis = true;
                            }
                        }
                    });
                }
            }
        });

    if trigger_refresh {
        app.load_recommendations(true);
    }
    if trigger_reset_basis {
        app.reset_recommendations_basis();
    }
    if trigger_play_tracks && !app.rec_tracks.is_empty() {
        let list = app.rec_tracks.clone();
        app.play_from_list(list, 0);
    }
    if trigger_play_history && !app.play_history.is_empty() {
        let list = app.play_history.clone();
        app.play_from_list(list, 0);
    }
    if trigger_more_like_recent {
        app.discover_more_like_recent();
    }
    if trigger_clear_history {
        app.clear_play_history();
    }

    // ── Sub-tab 2: Recently Played ─────────────────────────────────────────────
    if app.for_you_tab == ForYouTab::RecentlyPlayed {
        if app.play_history.is_empty() {
            ui.add_space(48.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new("No recently played tracks yet")
                        .font(semibold(14.0))
                        .color(TEXT_SECONDARY),
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new("Tracks you listen to will appear here and shape your mixes")
                        .font(regular(12.0))
                        .color(TEXT_MUTED),
                );
            });
            return;
        }

        let current_id = app.current_track().map(|t| t.id);
        let loading_id = app.loading_track_id();
        let is_playing = app.audio_snap.is_playing;
        let can_like = app.user.is_some();

        let mut play_idx: Option<usize> = None;
        let mut toggle_like: Option<(u64, bool)> = None;
        let mut copy_link_url: Option<String> = None;
        let mut enqueue_track: Option<Track> = None;
        let mut pick_playlist_track: Option<Track> = None;
        let mut open_artist: Option<u64> = None;

        ScrollArea::vertical()
            .id_salt("recently_played_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(4.0);
                for (idx, track) in app.play_history.iter().enumerate() {
                    let act = track_row_with_meta(
                        ui,
                        ctx,
                        &mut app.artwork,
                        idx,
                        track,
                        current_id == Some(track.id),
                        is_playing,
                        can_like,
                        TrackRowMode::Standard,
                        TrackRowMeta {
                            is_loading: loading_id == Some(track.id),
                            ..TrackRowMeta::default()
                        },
                        pal,
                    );
                    if act.play {
                        play_idx = Some(idx);
                    }
                    if act.toggle_like {
                        toggle_like = Some((track.id, !track.liked));
                    }
                    if act.copy_link {
                        copy_link_url = track.share_url();
                    }
                    if act.add_to_queue {
                        enqueue_track = Some(track.clone());
                    }
                    if act.add_to_playlist {
                        pick_playlist_track = Some(track.clone());
                    }
                    if let Some(aid) = act.open_artist {
                        open_artist = Some(aid);
                    }
                }
                ui.add_space(16.0);
            });

        if let Some(idx) = play_idx {
            let list = app.play_history.clone();
            app.play_from_list(list, idx);
        }
        if let Some((tid, liked)) = toggle_like {
            app.toggle_like(tid, liked);
        }
        if let Some(url) = copy_link_url {
            app.copy_link(ctx, &url);
        }
        if let Some(track) = enqueue_track {
            app.enqueue_track(track);
        }
        if let Some(track) = pick_playlist_track {
            app.open_playlist_picker(track);
        }
        if let Some(aid) = open_artist {
            app.open_artist(aid);
        }
        return;
    }

    // ── Sub-tab 1: More of What You Like (Mixes/Stations top, Tracks bottom) ───
    if let Some(err) = app.rec_error.clone() {
        egui::Frame::NONE
            .fill(pal.bg_inner_header)
            .inner_margin(egui::Margin {
                left: 20,
                right: 20,
                top: 0,
                bottom: 8,
            })
            .show(ui, |ui| {
                egui::Frame::NONE
                    .fill(pal.bg_surface)
                    .corner_radius(RADIUS_CTRL)
                    .stroke(Stroke::new(1.0_f32, ERROR_RED))
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(err).font(regular(12.0)).color(ERROR_RED));
                    });
            });
    }

    if app.rec_playlists.is_empty() && app.rec_tracks.is_empty() {
        ui.add_space(48.0);
        ui.vertical_centered(|ui| {
            if app.rec_loading {
                ui.label(
                    RichText::new("Building mixes from your taste...")
                        .font(semibold(14.0))
                        .color(TEXT_SECONDARY),
                );
            } else {
                ui.label(
                    RichText::new("Nothing to match your taste yet")
                        .font(semibold(14.0))
                        .color(TEXT_SECONDARY),
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new(
                        "Play a few tracks or sign in so mixes reflect your likes and recent plays",
                    )
                    .font(regular(12.0))
                    .color(TEXT_MUTED),
                );
                ui.add_space(16.0);
                if app.user.is_none() {
                    if ui_button(ui, "Open account settings", true, false, 32.0, pal).clicked() {
                        app.nav_tab = crate::models::NavTab::Settings;
                    }
                } else if ui_button(ui, "Build mixes", true, false, 32.0, pal).clicked() {
                    app.load_recommendations(false);
                }
            }
        });
        return;
    }

    let current_id = app.current_track().map(|t| t.id);
    let loading_id = app.loading_track_id();
    let is_playing = app.audio_snap.is_playing;
    let can_like = app.user.is_some();

    let mut open_playlist: Option<(u64, bool)> = None;
    let mut play_track_idx: Option<usize> = None;
    let mut toggle_like: Option<(u64, bool)> = None;
    let mut copy_link_url: Option<String> = None;
    let mut enqueue_track: Option<Track> = None;
    let mut pick_playlist_track: Option<Track> = None;
    let mut open_artist: Option<u64> = None;

    ScrollArea::vertical()
        .id_salt("recommendations_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // ── TOP: Personalized Mixes & Stations Shelf ───────────────────────
            if !app.rec_playlists.is_empty() {
                egui::Frame::NONE
                    .inner_margin(egui::Margin {
                        left: 20,
                        right: 20,
                        top: 8,
                        bottom: 12,
                    })
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Made for you")
                                    .font(semibold(13.0))
                                    .color(TEXT_PRIMARY),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new(mix_count_label(app.rec_playlists.len()))
                                        .font(mono(11.0))
                                        .color(TEXT_MUTED),
                                );
                            });
                        });

                        ui.add_space(12.0);

                        ScrollArea::horizontal()
                            .id_salt("rec_playlists_shelf")
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 12.0;
                                    let card_w = 156.0;
                                    let card_h = 212.0;

                                    for rec in &app.rec_playlists {
                                        let pl = &rec.playlist;
                                        let (rect, resp) = ui.allocate_exact_size(
                                            vec2(card_w, card_h),
                                            Sense::click(),
                                        );

                                        let art_pad = 8.0;
                                        let art_side = card_w - art_pad * 2.0;
                                        let art_rect = Rect::from_min_size(
                                            pos2(rect.left() + art_pad, rect.top() + art_pad),
                                            vec2(art_side, art_side),
                                        );
                                        let play_chip = Rect::from_min_size(
                                            pos2(art_rect.right() - 34.0, art_rect.bottom() - 34.0),
                                            vec2(28.0, 28.0),
                                        );
                                        let chip_resp = ui.interact(
                                            play_chip,
                                            ui.id().with(("rec_pl_play", pl.id)),
                                            Sense::click(),
                                        );
                                        let card_hovered = resp.hovered() || chip_resp.hovered();

                                        if ui.is_rect_visible(rect) {
                                            let hov_t = ctx.animate_bool_with_time(
                                                resp.id.with("rec_pl_h"),
                                                card_hovered,
                                                0.10,
                                            );
                                            let bg = mix_color(pal.bg_surface, pal.bg_hover, hov_t);
                                            let border = mix_color(
                                                pal.border_subtle,
                                                pal.border_strong,
                                                hov_t,
                                            );
                                            let p = ui.painter();
                                            p.rect_filled(rect, RADIUS_CARD, bg);
                                            p.rect_stroke(
                                                rect,
                                                RADIUS_CARD,
                                                Stroke::new(1.0_f32, border),
                                                StrokeKind::Inside,
                                            );

                                            let tex = pl
                                                .artwork_url
                                                .as_deref()
                                                .and_then(|u| app.artwork.get_or_request(ctx, u));
                                            paint_square_cover(ui, art_rect, tex, false, pal);

                                            if hov_t > 0.02 {
                                                let p = ui.painter();
                                                let chip_fill = scale_alpha(pal.accent, hov_t);
                                                let chip_ink = scale_alpha(
                                                    contrast_ink_on(pal.accent),
                                                    hov_t,
                                                );
                                                p.rect_filled(play_chip, RADIUS_CTRL, chip_fill);
                                                icons::draw_play(
                                                    p,
                                                    pos2(
                                                        play_chip.center().x + 0.5,
                                                        play_chip.center().y,
                                                    ),
                                                    5.0,
                                                    chip_ink,
                                                );
                                            }

                                            let title_clip = Rect::from_min_size(
                                                pos2(rect.left() + art_pad, art_rect.bottom() + 8.0),
                                                vec2(card_w - art_pad * 2.0, 18.0),
                                            );
                                            paint_clipped_text(
                                                ui,
                                                title_clip,
                                                &pl.title,
                                                semibold(12.0),
                                                TEXT_PRIMARY,
                                            );

                                            let count_lbl =
                                                track_count_label(pl.track_count.max(pl.tracks.len()));
                                            let meta_txt = if let Some(ref sub) = rec.subtitle {
                                                sub.clone()
                                            } else if pl.track_count > 0 || !pl.tracks.is_empty() {
                                                format!("{} · {count_lbl}", pl.creator)
                                            } else {
                                                pl.creator.clone()
                                            };
                                            let meta_clip = Rect::from_min_size(
                                                pos2(rect.left() + art_pad, title_clip.bottom() + 4.0),
                                                vec2(card_w - art_pad * 2.0, 16.0),
                                            );
                                            paint_clipped_text(
                                                ui,
                                                meta_clip,
                                                &meta_txt,
                                                regular(11.0),
                                                TEXT_MUTED,
                                            );
                                        }

                                        if chip_resp.clicked() {
                                            open_playlist = Some((pl.id, true));
                                        } else if resp.clicked() {
                                            open_playlist = Some((pl.id, false));
                                        }
                                    }
                                });
                                ui.add_space(8.0);
                            });
                    });
            }

            // ── Section Separator ──────────────────────────────────────────────
            if !app.rec_playlists.is_empty() && !app.rec_tracks.is_empty() {
                egui::Frame::NONE
                    .inner_margin(egui::Margin::symmetric(20, 4))
                    .show(ui, |ui| {
                        let (div_r, _) = ui.allocate_exact_size(
                            vec2(ui.available_width(), 1.0),
                            Sense::hover(),
                        );
                        ui.painter().line_segment(
                            [
                                pos2(div_r.left(), div_r.center().y),
                                pos2(div_r.right(), div_r.center().y),
                            ],
                            Stroke::new(1.0_f32, pal.border_subtle),
                        );
                    });
            }

            // ── BOTTOM: Taste-Matched Tracks List ──────────────────────────────
            if !app.rec_tracks.is_empty() {
                egui::Frame::NONE
                    .inner_margin(egui::Margin {
                        left: 20,
                        right: 20,
                        top: 12,
                        bottom: 4,
                    })
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Tracks for you")
                                    .font(semibold(13.0))
                                    .color(TEXT_PRIMARY),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new(track_count_label(app.rec_tracks.len()))
                                        .font(mono(11.0))
                                        .color(TEXT_MUTED),
                                );
                            });
                        });
                    });

                for (idx, track) in app.rec_tracks.iter().enumerate() {
                    let act = track_row_with_meta(
                        ui,
                        ctx,
                        &mut app.artwork,
                        idx,
                        track,
                        current_id == Some(track.id),
                        is_playing,
                        can_like,
                        TrackRowMode::Standard,
                        TrackRowMeta {
                            is_loading: loading_id == Some(track.id),
                            ..TrackRowMeta::default()
                        },
                        pal,
                    );
                    if act.play {
                        play_track_idx = Some(idx);
                    }
                    if act.toggle_like {
                        toggle_like = Some((track.id, !track.liked));
                    }
                    if act.copy_link {
                        copy_link_url = track.share_url();
                    }
                    if act.add_to_queue {
                        enqueue_track = Some(track.clone());
                    }
                    if act.add_to_playlist {
                        pick_playlist_track = Some(track.clone());
                    }
                    if let Some(aid) = act.open_artist {
                        open_artist = Some(aid);
                    }
                }
                ui.add_space(16.0);
            }
        });

    if let Some((pl_id, auto_play)) = open_playlist {
        app.open_recommended_playlist(pl_id, auto_play);
    }
    if let Some(idx) = play_track_idx {
        let list = app.rec_tracks.clone();
        app.play_from_list(list, idx);
    }
    if let Some((tid, liked)) = toggle_like {
        app.toggle_like(tid, liked);
    }
    if let Some(url) = copy_link_url {
        app.copy_link(ctx, &url);
    }
    if let Some(track) = enqueue_track {
        app.enqueue_track(track);
    }
    if let Some(track) = pick_playlist_track {
        app.open_playlist_picker(track);
    }
    if let Some(aid) = open_artist {
        app.open_artist(aid);
    }
}

fn section_header(ui: &mut Ui, title: &str, right_text: &str, pal: &Palette) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::hover());
    ui.painter().rect_filled(rect, ZERO_RADIUS, pal.bg_inner_header);
    ui.painter().line_segment(
        [
            pos2(rect.left(), rect.bottom()),
            pos2(rect.right(), rect.bottom()),
        ],
        Stroke::new(1.0_f32, pal.border_subtle),
    );
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(rect.shrink2(vec2(20.0, 0.0)))
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            ui.label(
                RichText::new(title)
                    .font(semibold(14.0))
                    .color(TEXT_PRIMARY),
            );
            if !right_text.is_empty() {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(right_text).font(mono(11.0)).color(TEXT_MUTED));
                });
            }
        },
    );
}

pub fn show_search(app: &mut RustCloudApp, ui: &mut Ui, ctx: &egui::Context, pal: &Palette) {
    let count_str = match app.search_mode {
        SearchMode::Tracks => {
            if app.search_loading {
                "Searching...".to_string()
            } else if !app.search_results.is_empty() {
                track_count_label(app.search_results.len())
            } else {
                String::new()
            }
        }
        SearchMode::Artists => {
            if app.search_users_loading {
                "Searching...".to_string()
            } else if !app.search_users_results.is_empty() {
                let n = app.search_users_results.len();
                if n == 1 {
                    "1 artist".to_string()
                } else {
                    format!("{n} artists")
                }
            } else {
                String::new()
            }
        }
    };
    section_header(ui, "Search", &count_str, pal);

    // Aligned 36px search input + 36px primary Search button + Tracks / Artists mode switch.
    let mut switched_mode: Option<SearchMode> = None;
    let mut trigger_submit = false;
    egui::Frame::NONE
        .fill(pal.bg_inner_header)
        .inner_margin(egui::Margin {
            left: 20,
            right: 20,
            top: 16,
            bottom: 12,
        })
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let input_w = (ui.available_width() - 96.0).max(120.0);
                let hint = match app.search_mode {
                    SearchMode::Tracks => "Search tracks",
                    SearchMode::Artists => "Search artists",
                };
                let resp = styled_text_input(
                    ui,
                    "search_input",
                    &mut app.search_query,
                    hint,
                    input_w,
                    36.0,
                    true,
                    Some("Ctrl+F"),
                    false,
                    pal,
                );
                if app.focus_search_next_frame {
                    resp.request_focus();
                    app.focus_search_next_frame = false;
                }
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui_button(ui, "Search", true, false, 36.0, pal).clicked() || enter {
                    trigger_submit = true;
                }
            });
            ui.add_space(12.0);
            let sel = match app.search_mode {
                SearchMode::Tracks => 0,
                SearchMode::Artists => 1,
            };
            if let Some(next) = segmented_option(
                ui,
                "search_mode_toggle",
                &["Tracks", "Artists"],
                sel,
                pal,
            ) {
                switched_mode = Some(if next == 1 {
                    SearchMode::Artists
                } else {
                    SearchMode::Tracks
                });
            }
        });

    if let Some(mode) = switched_mode {
        app.search_mode = mode;
        if !app.search_query.trim().is_empty() {
            match mode {
                SearchMode::Tracks if app.search_results.is_empty() && !app.search_loading => {
                    app.trigger_search(false);
                }
                SearchMode::Artists
                    if app.search_users_results.is_empty() && !app.search_users_loading =>
                {
                    app.trigger_search_users(false);
                }
                _ => {}
            }
        }
    }

    if trigger_submit {
        match app.search_mode {
            SearchMode::Tracks => app.trigger_search(false),
            SearchMode::Artists => app.trigger_search_users(false),
        }
    }

    if app.search_mode == SearchMode::Artists {
        if app.search_users_results.is_empty() {
            ui.add_space(48.0);
            ui.vertical_centered(|ui| {
                if app.search_users_loading {
                    ui.label(
                        RichText::new("Searching artists...")
                            .font(semibold(14.0))
                            .color(TEXT_SECONDARY),
                    );
                } else if app.search_users_submitted {
                    ui.label(
                        RichText::new("No artists found")
                            .font(semibold(14.0))
                            .color(TEXT_SECONDARY),
                    );
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new("Try a different artist name or handle")
                            .font(regular(12.0))
                            .color(TEXT_MUTED),
                    );
                } else {
                    ui.label(
                        RichText::new("Find SoundCloud artists")
                            .font(semibold(14.0))
                            .color(TEXT_SECONDARY),
                    );
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new("Open any artist page to browse tracks, reposts, playlists, and likes")
                            .font(regular(12.0))
                            .color(TEXT_MUTED),
                    );
                }
            });
            return;
        }

        let users = app.search_users_results.clone();
        let mut open_artist_id: Option<u64> = None;
        let mut load_more = false;

        ScrollArea::vertical()
            .id_salt("search_artists_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Frame::NONE
                    .inner_margin(egui::Margin::symmetric(20, 8))
                    .show(ui, |ui| {
                        let avail = ui.available_width();
                        let cols = ((avail / 184.0).floor() as usize).max(2);
                        let gap = 16.0;
                        let card_w = ((avail - gap * (cols as f32 - 1.0)) / cols as f32).floor();

                        for row_chunk in users.chunks(cols) {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = gap;
                                for user in row_chunk {
                                    if profile_view::artist_card(
                                        ui,
                                        ctx,
                                        &mut app.artwork,
                                        user,
                                        card_w,
                                        pal,
                                    ) {
                                        open_artist_id = Some(user.id);
                                    }
                                }
                            });
                            ui.add_space(gap);
                        }

                        if app.search_users_has_more {
                            ui.add_space(4.0);
                            ui.vertical_centered(|ui| {
                                let lbl = if app.search_users_loading {
                                    "Loading..."
                                } else {
                                    "Load more"
                                };
                                if ui_button(ui, lbl, false, false, 32.0, pal).clicked()
                                    && !app.search_users_loading
                                {
                                    load_more = true;
                                }
                            });
                            ui.add_space(16.0);
                        }
                    });
            });

        if let Some(uid) = open_artist_id {
            app.open_artist(uid);
        }
        if load_more {
            app.trigger_search_users(true);
        }
        return;
    }

    if app.search_results.is_empty() {
        ui.add_space(48.0);
        ui.vertical_centered(|ui| {
            if app.search_loading {
                ui.label(
                    RichText::new("Searching SoundCloud...")
                        .font(semibold(14.0))
                        .color(TEXT_SECONDARY),
                );
            } else if app.search_submitted {
                ui.label(
                    RichText::new("No tracks found")
                        .font(semibold(14.0))
                        .color(TEXT_SECONDARY),
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new("Try a different track title or artist name")
                        .font(regular(12.0))
                        .color(TEXT_MUTED),
                );
            } else {
                ui.label(
                    RichText::new("Search SoundCloud")
                        .font(semibold(14.0))
                        .color(TEXT_SECONDARY),
                );
                ui.add_space(8.0);
                let hint_copy = if app.user.is_some() {
                    "Type a track, artist, or mix and press Enter"
                } else {
                    "Stream public tracks directly, or sign in via Settings for Following, Likes, and Playlists"
                };
                ui.label(RichText::new(hint_copy).font(regular(12.0)).color(TEXT_MUTED));
            }
        });
        return;
    }

    let current_id = app.current_track().map(|t| t.id);
    let loading_id = app.loading_track_id();
    let is_playing = app.audio_snap.is_playing;
    let can_like = app.user.is_some();

    let mut play_idx: Option<usize> = None;
    let mut toggle_like: Option<(u64, bool)> = None;
    let mut copy_link_url: Option<String> = None;
    let mut enqueue_track: Option<Track> = None;
    let mut pick_playlist_track: Option<Track> = None;
    let mut open_artist: Option<u64> = None;
    let mut load_more = false;

    ScrollArea::vertical()
        .id_salt("search_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(4.0);
            for (idx, track) in app.search_results.iter().enumerate() {
                let act = track_row_with_meta(
                    ui,
                    ctx,
                    &mut app.artwork,
                    idx,
                    track,
                    current_id == Some(track.id),
                    is_playing,
                    can_like,
                    TrackRowMode::Standard,
                    TrackRowMeta {
                        is_loading: loading_id == Some(track.id),
                        ..TrackRowMeta::default()
                    },
                    pal,
                );
                if act.play {
                    play_idx = Some(idx);
                }
                if act.toggle_like {
                    toggle_like = Some((track.id, !track.liked));
                }
                if act.copy_link {
                    copy_link_url = track.share_url();
                }
                if act.add_to_queue {
                    enqueue_track = Some(track.clone());
                }
                if act.add_to_playlist {
                    pick_playlist_track = Some(track.clone());
                }
                if let Some(aid) = act.open_artist {
                    open_artist = Some(aid);
                }
            }

            if app.search_has_more {
                ui.add_space(16.0);
                ui.vertical_centered(|ui| {
                    let lbl = if app.search_loading {
                        "Loading..."
                    } else {
                        "Load more"
                    };
                    if ui_button(ui, lbl, false, false, 32.0, pal).clicked() && !app.search_loading
                    {
                        load_more = true;
                    }
                });
                ui.add_space(20.0);
            }
        });

    if let Some(idx) = play_idx {
        let list = app.search_results.clone();
        app.play_from_list(list, idx);
    }
    if let Some((tid, liked)) = toggle_like {
        app.toggle_like(tid, liked);
    }
    if let Some(url) = copy_link_url {
        app.copy_link(ctx, &url);
    }
    if let Some(track) = enqueue_track {
        app.enqueue_track(track);
    }
    if let Some(track) = pick_playlist_track {
        app.open_playlist_picker(track);
    }
    if let Some(aid) = open_artist {
        app.open_artist(aid);
    }
    if load_more {
        app.trigger_search(true);
    }
}

pub fn show_following(app: &mut RustCloudApp, ui: &mut Ui, ctx: &egui::Context, pal: &Palette) {
    let visible_indices: Vec<usize> = app
        .feed_items
        .iter()
        .enumerate()
        .filter(|(_, item)| match app.feed_filter {
            FeedFilter::All => true,
            FeedFilter::UploadsOnly => !item.is_repost,
            FeedFilter::RepostsOnly => item.is_repost,
        })
        .map(|(idx, _)| idx)
        .collect();

    let count_str = if app.feed_loading {
        "Syncing...".to_string()
    } else if !app.feed_items.is_empty() {
        if app.feed_filter == FeedFilter::All {
            track_count_label(app.feed_items.len())
        } else {
            format!("{} of {}", visible_indices.len(), app.feed_items.len())
        }
    } else {
        String::new()
    };
    section_header(ui, "Following", &count_str, pal);

    if app.user.is_none() {
        ui.add_space(48.0);
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new("Sign in to view your Following feed")
                    .font(semibold(14.0))
                    .color(TEXT_SECONDARY),
            );
            ui.add_space(8.0);
            ui.label(
                RichText::new("Uploads and reposts from artists you follow")
                    .font(regular(12.0))
                    .color(TEXT_MUTED),
            );
            ui.add_space(16.0);
            if ui_button(ui, "Open account settings", true, false, 36.0, pal).clicked() {
                app.nav_tab = crate::models::NavTab::Settings;
            }
        });
        return;
    }

    let mut trigger_play_all = false;
    let mut trigger_refresh = false;

    egui::Frame::NONE
        .fill(pal.bg_inner_header)
        .inner_margin(egui::Margin::symmetric(20, 12))
        .show(ui, |ui| {
            let narrow = ui.available_width() < 460.0;
            let sel = match app.feed_filter {
                FeedFilter::All => 0,
                FeedFilter::UploadsOnly => 1,
                FeedFilter::RepostsOnly => 2,
            };
            let apply_filter = |next: usize, filter: &mut FeedFilter| {
                *filter = match next {
                    1 => FeedFilter::UploadsOnly,
                    2 => FeedFilter::RepostsOnly,
                    _ => FeedFilter::All,
                };
            };

            if narrow {
                if let Some(next) = segmented_option(
                    ui,
                    "following_filter",
                    &["All", "Uploads", "Reposts"],
                    sel,
                    pal,
                ) {
                    apply_filter(next, &mut app.feed_filter);
                }
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                    if ui_button(ui, "Play all", true, false, 32.0, pal).clicked() {
                        trigger_play_all = true;
                    }
                    let refresh_lbl = if app.feed_loading {
                        "Loading..."
                    } else {
                        "Refresh"
                    };
                    if ui_button(ui, refresh_lbl, false, false, 32.0, pal).clicked()
                        && !app.feed_loading
                    {
                        trigger_refresh = true;
                    }
                });
            } else {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if let Some(next) = segmented_option(
                        ui,
                        "following_filter",
                        &["All", "Uploads", "Reposts"],
                        sel,
                        pal,
                    ) {
                        apply_filter(next, &mut app.feed_filter);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let refresh_lbl = if app.feed_loading {
                            "Loading..."
                        } else {
                            "Refresh"
                        };
                        if ui_button(ui, refresh_lbl, false, false, 32.0, pal).clicked()
                            && !app.feed_loading
                        {
                            trigger_refresh = true;
                        }
                        if ui_button(ui, "Play all", true, false, 32.0, pal).clicked() {
                            trigger_play_all = true;
                        }
                    });
                });
            }
        });

    if let Some(err) = app.feed_error.clone() {
        egui::Frame::NONE
            .fill(pal.bg_inner_header)
            .inner_margin(egui::Margin {
                left: 20,
                right: 20,
                top: 0,
                bottom: 8,
            })
            .show(ui, |ui| {
                egui::Frame::NONE
                    .fill(pal.bg_surface)
                    .corner_radius(RADIUS_CTRL)
                    .stroke(Stroke::new(1.0_f32, ERROR_RED))
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(err).font(regular(12.0)).color(ERROR_RED));
                    });
            });
    }

    if trigger_refresh {
        app.load_following_feed(false);
    }

    if trigger_play_all && !visible_indices.is_empty() {
        let list: Vec<Track> = visible_indices
            .iter()
            .map(|&i| app.feed_items[i].track.clone())
            .collect();
        app.play_from_list(list, 0);
    }

    if visible_indices.is_empty() {
        ui.add_space(48.0);
        ui.vertical_centered(|ui| {
            if app.feed_loading {
                ui.label(
                    RichText::new("Loading Following feed...")
                        .font(semibold(14.0))
                        .color(TEXT_SECONDARY),
                );
            } else if !app.feed_items.is_empty() {
                let heading = match app.feed_filter {
                    FeedFilter::UploadsOnly => "No uploads in loaded feed",
                    FeedFilter::RepostsOnly => "No reposts in loaded feed",
                    FeedFilter::All => "Your Following feed is empty",
                };
                ui.label(
                    RichText::new(heading)
                        .font(semibold(14.0))
                        .color(TEXT_SECONDARY),
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new("Switch filter to All or load more items")
                        .font(regular(12.0))
                        .color(TEXT_MUTED),
                );
                if app.feed_next_href.is_some() && app.feed_items.len() < MAX_FEED_ITEMS {
                    ui.add_space(12.0);
                    if ui_button(ui, "Load more", false, false, 32.0, pal).clicked() {
                        app.load_following_feed(true);
                    }
                }
            } else {
                ui.label(
                    RichText::new("Your Following feed is empty")
                        .font(semibold(14.0))
                        .color(TEXT_SECONDARY),
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new("Follow artists on SoundCloud to see their uploads and reposts")
                        .font(regular(12.0))
                        .color(TEXT_MUTED),
                );
            }
        });
        return;
    }

    let current_id = app.current_track().map(|t| t.id);
    let loading_id = app.loading_track_id();
    let is_playing = app.audio_snap.is_playing;

    let mut play_display_idx: Option<usize> = None;
    let mut toggle_like: Option<(u64, bool)> = None;
    let mut copy_link_url: Option<String> = None;
    let mut enqueue_track: Option<Track> = None;
    let mut pick_playlist_track: Option<Track> = None;
    let mut open_artist: Option<u64> = None;
    let mut load_more = false;

    ScrollArea::vertical()
        .id_salt("following_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(4.0);
            for (display_idx, &orig_idx) in visible_indices.iter().enumerate() {
                let item = &app.feed_items[orig_idx];
                let age = item
                    .track
                    .created_at
                    .as_deref()
                    .and_then(format_relative_age);
                let act = track_row_with_meta(
                    ui,
                    ctx,
                    &mut app.artwork,
                    display_idx,
                    &item.track,
                    current_id == Some(item.track.id),
                    is_playing,
                    true,
                    TrackRowMode::Standard,
                    TrackRowMeta {
                        is_repost: item.is_repost,
                        reposter: item.reposter.as_deref(),
                        reposter_id: item.reposter_id,
                        age_label: age.as_deref(),
                        is_loading: loading_id == Some(item.track.id),
                    },
                    pal,
                );
                if act.play {
                    play_display_idx = Some(display_idx);
                }
                if act.toggle_like {
                    toggle_like = Some((item.track.id, !item.track.liked));
                }
                if act.copy_link {
                    copy_link_url = item.track.share_url();
                }
                if act.add_to_queue {
                    enqueue_track = Some(item.track.clone());
                }
                if act.add_to_playlist {
                    pick_playlist_track = Some(item.track.clone());
                }
                if let Some(aid) = act.open_artist {
                    open_artist = Some(aid);
                }
            }

            if app.feed_next_href.is_some() && app.feed_items.len() < MAX_FEED_ITEMS {
                ui.add_space(16.0);
                ui.vertical_centered(|ui| {
                    let lbl = if app.feed_loading {
                        "Loading..."
                    } else {
                        "Load more"
                    };
                    if ui_button(ui, lbl, false, false, 32.0, pal).clicked() && !app.feed_loading {
                        load_more = true;
                    }
                });
                ui.add_space(20.0);
            }
        });

    if let Some(display_idx) = play_display_idx {
        let list: Vec<Track> = visible_indices
            .iter()
            .map(|&i| app.feed_items[i].track.clone())
            .collect();
        app.play_from_list(list, display_idx);
    }
    if let Some((tid, liked)) = toggle_like {
        app.toggle_like(tid, liked);
    }
    if let Some(url) = copy_link_url {
        app.copy_link(ctx, &url);
    }
    if let Some(track) = enqueue_track {
        app.enqueue_track(track);
    }
    if let Some(track) = pick_playlist_track {
        app.open_playlist_picker(track);
    }
    if let Some(aid) = open_artist {
        app.open_artist(aid);
    }
    if load_more {
        app.load_following_feed(true);
    }
}

pub fn show_likes(app: &mut RustCloudApp, ui: &mut Ui, ctx: &egui::Context, pal: &Palette) {
    let count_str = if app.likes_loading {
        "Syncing...".to_string()
    } else if !app.likes.is_empty() {
        track_count_label(app.likes.len())
    } else {
        String::new()
    };
    section_header(ui, "Likes", &count_str, pal);

    if app.user.is_none() {
        ui.add_space(48.0);
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new("Sign in to sync your Likes")
                    .font(semibold(14.0))
                    .color(TEXT_SECONDARY),
            );
            ui.add_space(12.0);
            if ui_button(ui, "Open account settings", true, false, 36.0, pal).clicked() {
                app.nav_tab = crate::models::NavTab::Settings;
            }
        });
        return;
    }

    let mut trigger_play_all = false;
    let mut trigger_refresh = false;

    egui::Frame::NONE
        .fill(pal.bg_inner_header)
        .inner_margin(egui::Margin::symmetric(20, 12))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let w = (ui.available_width() - 188.0).max(120.0);
                styled_text_input(
                    ui,
                    "likes_filter_input",
                    &mut app.likes_filter,
                    "Filter likes",
                    w,
                    36.0,
                    true,
                    None,
                    false,
                    pal,
                );
                if ui_button(ui, "Play all", true, false, 36.0, pal).clicked() {
                    trigger_play_all = true;
                }
                if ui_button(ui, "Refresh", false, false, 36.0, pal).clicked() {
                    trigger_refresh = true;
                }
            });
        });

    if trigger_refresh {
        app.load_likes(false);
    }

    let filter = app.likes_filter.trim().to_lowercase();
    let filtered: Vec<Track> = if filter.is_empty() {
        app.likes.clone()
    } else {
        app.likes
            .iter()
            .filter(|t| {
                t.title.to_lowercase().contains(&filter)
                    || t.artist.to_lowercase().contains(&filter)
            })
            .cloned()
            .collect()
    };

    if trigger_play_all && !filtered.is_empty() {
        app.play_from_list(filtered.clone(), 0);
    }

    if filtered.is_empty() {
        ui.add_space(48.0);
        ui.vertical_centered(|ui| {
            if app.likes_loading {
                ui.label(
                    RichText::new("Loading likes...")
                        .font(semibold(14.0))
                        .color(TEXT_SECONDARY),
                );
            } else if !filter.is_empty() {
                ui.label(
                    RichText::new("No matching likes")
                        .font(semibold(14.0))
                        .color(TEXT_SECONDARY),
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new("Try a different filter query")
                        .font(regular(12.0))
                        .color(TEXT_MUTED),
                );
            } else {
                ui.label(
                    RichText::new("No liked tracks yet")
                        .font(semibold(14.0))
                        .color(TEXT_SECONDARY),
                );
            }
        });
        return;
    }

    let current_id = app.current_track().map(|t| t.id);
    let loading_id = app.loading_track_id();
    let is_playing = app.audio_snap.is_playing;

    let mut play_idx: Option<usize> = None;
    let mut toggle_like: Option<(u64, bool)> = None;
    let mut copy_link_url: Option<String> = None;
    let mut enqueue_track: Option<Track> = None;
    let mut pick_playlist_track: Option<Track> = None;
    let mut open_artist: Option<u64> = None;
    let mut load_more = false;

    ScrollArea::vertical()
        .id_salt("likes_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(4.0);
            for (idx, track) in filtered.iter().enumerate() {
                let act = track_row_with_meta(
                    ui,
                    ctx,
                    &mut app.artwork,
                    idx,
                    track,
                    current_id == Some(track.id),
                    is_playing,
                    true,
                    TrackRowMode::Standard,
                    TrackRowMeta {
                        is_loading: loading_id == Some(track.id),
                        ..TrackRowMeta::default()
                    },
                    pal,
                );
                if act.play {
                    play_idx = Some(idx);
                }
                if act.toggle_like {
                    toggle_like = Some((track.id, !track.liked));
                }
                if act.copy_link {
                    copy_link_url = track.share_url();
                }
                if act.add_to_queue {
                    enqueue_track = Some(track.clone());
                }
                if act.add_to_playlist {
                    pick_playlist_track = Some(track.clone());
                }
                if let Some(aid) = act.open_artist {
                    open_artist = Some(aid);
                }
            }

            if app.likes_next_href.is_some() && filter.is_empty() {
                ui.add_space(16.0);
                ui.vertical_centered(|ui| {
                    let lbl = if app.likes_loading {
                        "Loading..."
                    } else {
                        "Load more"
                    };
                    if ui_button(ui, lbl, false, false, 32.0, pal).clicked() && !app.likes_loading {
                        load_more = true;
                    }
                });
                ui.add_space(20.0);
            }
        });

    if let Some(idx) = play_idx {
        app.play_from_list(filtered, idx);
    }
    if let Some((tid, liked)) = toggle_like {
        app.toggle_like(tid, liked);
    }
    if let Some(url) = copy_link_url {
        app.copy_link(ctx, &url);
    }
    if let Some(track) = enqueue_track {
        app.enqueue_track(track);
    }
    if let Some(track) = pick_playlist_track {
        app.open_playlist_picker(track);
    }
    if let Some(aid) = open_artist {
        app.open_artist(aid);
    }
    if load_more {
        app.load_likes(true);
    }
}

pub fn show_playlists(app: &mut RustCloudApp, ui: &mut Ui, ctx: &egui::Context, pal: &Palette) {
    if let Some(pl_id) = app.selected_playlist_id {
        if let Some(pl) = app.find_playlist(pl_id).cloned() {
            let count_str = track_count_label(pl.tracks.len().max(pl.track_count));
            section_header(ui, &pl.title, &count_str, pal);

            let is_owned_cloud = app.is_owned_cloud_playlist(&pl);
            let can_edit_meta = pl.is_local || is_owned_cloud;
            let pl_share_url = pl.share_url();

            let mut go_back = false;
            let mut play_all = false;
            let mut copy_pl_url: Option<String> = None;
            let mut export_sc = false;
            let mut commit_rename = false;
            let mut confirm_delete = false;
            let mut open_creator: Option<u64> = None;

            egui::Frame::NONE
                .fill(pal.bg_inner_header)
                .inner_margin(egui::Margin::symmetric(20, 12))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                        if back_button(ui, ctx, pal) {
                            go_back = true;
                        }

                        if !pl.tracks.is_empty()
                            && ui_button(ui, "Play all", true, false, 32.0, pal).clicked()
                        {
                            play_all = true;
                        }

                        if let Some(ref url) = pl_share_url {
                            if ghost_icon_btn(
                                ui,
                                vec2(32.0, 32.0),
                                false,
                                false,
                                "Copy playlist link",
                                pal,
                                |p, c, col| icons::draw_link(p, c, 5.8, col),
                            )
                            .clicked()
                            {
                                copy_pl_url = Some(url.clone());
                            }
                        }

                        if can_edit_meta {
                            if !app.rename_playlist_open
                                && ui_button(ui, "Rename", false, false, 32.0, pal).clicked()
                            {
                                app.rename_playlist_open = true;
                                app.rename_playlist_name = pl.title.clone();
                                app.delete_playlist_confirm = false;
                            }
                            if pl.is_local && app.user.is_some() && !pl.tracks.is_empty() {
                                let exp_lbl = if app.playlist_exporting {
                                    "Syncing..."
                                } else {
                                    "Upload to SC"
                                };
                                if ui_button(ui, exp_lbl, false, false, 32.0, pal).clicked()
                                    && !app.playlist_exporting
                                {
                                    export_sc = true;
                                }
                            }
                            if app.delete_playlist_confirm {
                                if ui_button(ui, "Confirm delete", false, true, 32.0, pal).clicked()
                                {
                                    confirm_delete = true;
                                }
                                if ui_button(ui, "Cancel", false, false, 32.0, pal).clicked() {
                                    app.delete_playlist_confirm = false;
                                }
                            } else if ui_button(ui, "Delete", false, false, 32.0, pal).clicked() {
                                app.delete_playlist_confirm = true;
                                app.rename_playlist_open = false;
                            }
                            if pl.is_local {
                                mono_tag(ui, "Local", TEXT_MUTED, pal);
                            }
                        } else if let Some(cid) = pl.creator_id {
                            let lbl = format!("by {}", pl.creator);
                            let resp = ui.add(
                                egui::Button::new(
                                    RichText::new(lbl)
                                        .font(regular(12.0))
                                        .color(TEXT_SECONDARY),
                                )
                                .frame(false),
                            );
                            if resp.clicked() {
                                open_creator = Some(cid);
                            }
                        } else {
                            ui.label(
                                RichText::new(format!("by {}", pl.creator))
                                    .font(regular(12.0))
                                    .color(TEXT_SECONDARY),
                            );
                        }
                    });

                    if can_edit_meta && app.rename_playlist_open {
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            let w = (ui.available_width() - 168.0).clamp(140.0, 320.0);
                            let resp = styled_text_input(
                                ui,
                                "rename_playlist_input",
                                &mut app.rename_playlist_name,
                                "Playlist name",
                                w,
                                32.0,
                                false,
                                None,
                                false,
                                pal,
                            );
                            let enter =
                                resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            if ui_button(ui, "Save", true, false, 32.0, pal).clicked() || enter {
                                commit_rename = true;
                            }
                            if ui_button(ui, "Cancel", false, false, 32.0, pal).clicked() {
                                app.rename_playlist_open = false;
                            }
                        });
                    }
                });

            if go_back {
                app.close_playlist_detail();
                return;
            }
            if let Some(cid) = open_creator {
                app.open_artist(cid);
                return;
            }
            if let Some(url) = copy_pl_url {
                app.copy_link(ctx, &url);
            }
            if confirm_delete {
                app.delete_playlist(pl.id);
                return;
            }
            if commit_rename {
                let new_title = app.rename_playlist_name.clone();
                app.rename_playlist(pl.id, &new_title);
                app.rename_playlist_open = false;
            }
            if export_sc {
                app.export_local_playlist_to_soundcloud(pl.id);
            }
            if play_all && !pl.tracks.is_empty() {
                app.play_from_list(pl.tracks.clone(), 0);
            }

            if pl.tracks.is_empty() {
                ui.add_space(40.0);
                ui.vertical_centered(|ui| {
                    if !pl.is_local && app.playlist_tracks_loading {
                        ui.label(
                            RichText::new("Loading tracks...")
                                .font(regular(12.0))
                                .color(TEXT_MUTED),
                        );
                    } else if can_edit_meta {
                        ui.label(
                            RichText::new("This playlist is empty")
                                .font(semibold(14.0))
                                .color(TEXT_SECONDARY),
                        );
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(
                                "Use the playlist icon on any track in Made for you, Search, Following, Likes, or Queue",
                            )
                            .font(regular(12.0))
                            .color(TEXT_MUTED),
                        );
                        ui.add_space(16.0);
                        if ui_button(ui, "Go to Search", true, false, 32.0, pal).clicked() {
                            app.nav_tab = crate::models::NavTab::Search;
                            app.focus_search_next_frame = true;
                        }
                    } else {
                        ui.label(
                            RichText::new("No tracks in this playlist")
                                .font(semibold(14.0))
                                .color(TEXT_SECONDARY),
                        );
                    }
                });
                return;
            }

            let current_id = app.current_track().map(|t| t.id);
            let loading_id = app.loading_track_id();
            let is_playing = app.audio_snap.is_playing;
            let can_like = app.user.is_some();
            let track_len = pl.tracks.len();

            let mut play_idx: Option<usize> = None;
            let mut toggle_like: Option<(u64, bool)> = None;
            let mut copy_link_url: Option<String> = None;
            let mut enqueue_track: Option<Track> = None;
            let mut pick_playlist_track: Option<Track> = None;
            let mut remove_idx: Option<usize> = None;
            let mut move_action: Option<(usize, isize)> = None;
            let mut open_artist: Option<u64> = None;

            ScrollArea::vertical()
                .id_salt(("playlist_detail", pl.id))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(4.0);
                    for (idx, track) in pl.tracks.iter().enumerate() {
                        let mode = if can_edit_meta {
                            TrackRowMode::EditablePlaylist {
                                can_move_up: idx > 0,
                                can_move_down: idx + 1 < track_len,
                            }
                        } else {
                            TrackRowMode::Standard
                        };
                        let act = track_row_with_meta(
                            ui,
                            ctx,
                            &mut app.artwork,
                            idx,
                            track,
                            current_id == Some(track.id),
                            is_playing,
                            can_like,
                            mode,
                            TrackRowMeta {
                                is_loading: loading_id == Some(track.id),
                                ..TrackRowMeta::default()
                            },
                            pal,
                        );
                        if act.play {
                            play_idx = Some(idx);
                        }
                        if act.toggle_like {
                            toggle_like = Some((track.id, !track.liked));
                        }
                        if act.copy_link {
                            copy_link_url = track.share_url();
                        }
                        if act.add_to_queue {
                            enqueue_track = Some(track.clone());
                        }
                        if act.add_to_playlist {
                            pick_playlist_track = Some(track.clone());
                        }
                        if act.remove {
                            remove_idx = Some(idx);
                        }
                        if act.move_up {
                            move_action = Some((idx, -1));
                        }
                        if act.move_down {
                            move_action = Some((idx, 1));
                        }
                        if let Some(aid) = act.open_artist {
                            open_artist = Some(aid);
                        }
                    }
                });

            if let Some(idx) = play_idx {
                app.play_from_list(pl.tracks, idx);
            }
            if let Some((tid, liked)) = toggle_like {
                app.toggle_like(tid, liked);
            }
            if let Some(url) = copy_link_url {
                app.copy_link(ctx, &url);
            }
            if let Some(track) = enqueue_track {
                app.enqueue_track(track);
            }
            if let Some(track) = pick_playlist_track {
                app.open_playlist_picker(track);
            }
            if let Some(idx) = remove_idx {
                app.remove_track_from_playlist(pl.id, idx);
            }
            if let Some((idx, delta)) = move_action {
                app.move_playlist_track(pl.id, idx, delta);
            }
            if let Some(aid) = open_artist {
                app.open_artist(aid);
            }
            return;
        }
    }

    let total_count = app.playlists.len() + app.local_playlists.len();
    let count_str = if app.playlists_loading && total_count == 0 {
        "Loading...".to_string()
    } else if total_count > 0 {
        if total_count == 1 {
            "1 playlist".to_string()
        } else {
            format!("{total_count} playlists")
        }
    } else {
        String::new()
    };
    section_header(ui, "Playlists", &count_str, pal);

    // Top toolbar: Cloud playlist creator + Refresh (+ filter only if legacy local playlists exist).
    let mut create_name: Option<String> = None;
    let mut trigger_refresh = false;
    let has_legacy_local = !app.local_playlists.is_empty();
    let has_both_sources = has_legacy_local && !app.playlists.is_empty();
    egui::Frame::NONE
        .fill(pal.bg_inner_header)
        .inner_margin(egui::Margin::symmetric(20, 12))
        .show(ui, |ui| {
            if app.new_playlist_open {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                    let w = (ui.available_width() - 316.0).clamp(160.0, 320.0);
                    let resp = styled_text_input(
                        ui,
                        "new_playlist_input",
                        &mut app.new_playlist_name,
                        "New SoundCloud playlist",
                        w,
                        32.0,
                        false,
                        None,
                        false,
                        pal,
                    );
                    if let Some(vis) = segmented_option(
                        ui,
                        "new_playlist_visibility",
                        &["Private", "Public"],
                        usize::from(app.new_playlist_public),
                        pal,
                    ) {
                        app.new_playlist_public = vis == 1;
                    }
                    let enter =
                        resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let create_lbl = if app.playlist_exporting {
                        "Creating..."
                    } else {
                        "Create"
                    };
                    if (ui_button(ui, create_lbl, true, false, 32.0, pal).clicked() || enter)
                        && !app.playlist_exporting
                    {
                        create_name = Some(app.new_playlist_name.clone());
                    }
                    if ui_button(ui, "Cancel", false, false, 32.0, pal).clicked() {
                        app.new_playlist_open = false;
                        app.new_playlist_name.clear();
                    }
                });
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                    if app.user.is_some() {
                        if ui_button(ui, "New playlist", true, false, 32.0, pal).clicked() {
                            app.new_playlist_open = true;
                            app.new_playlist_name.clear();
                            app.new_playlist_public = false;
                        }
                        let ref_lbl = if app.playlists_loading {
                            "Loading..."
                        } else {
                            "Refresh"
                        };
                        if ui_button(ui, ref_lbl, false, false, 32.0, pal).clicked()
                            && !app.playlists_loading
                        {
                            trigger_refresh = true;
                        }
                    } else if ui_button(ui, "Sign in to sync", true, false, 32.0, pal).clicked() {
                        app.nav_tab = crate::models::NavTab::Settings;
                    }
                    if has_both_sources {
                        let sel = match app.playlist_filter {
                            PlaylistFilter::All => 0,
                            PlaylistFilter::Cloud => 1,
                            PlaylistFilter::Local => 2,
                        };
                        if let Some(next) = segmented_option(
                            ui,
                            "playlist_source_filter",
                            &["All", "SoundCloud", "Local"],
                            sel,
                            pal,
                        ) {
                            app.playlist_filter = match next {
                                1 => PlaylistFilter::Cloud,
                                2 => PlaylistFilter::Local,
                                _ => PlaylistFilter::All,
                            };
                        }
                    }
                });
            }
        });

    if trigger_refresh {
        app.load_playlists();
    }

    if let Some(name) = create_name {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            let is_public = app.new_playlist_public;
            app.create_cloud_playlist(trimmed, is_public, Vec::new());
            app.new_playlist_open = false;
            app.new_playlist_name.clear();
            return;
        }
    }

    let filter = if has_both_sources {
        app.playlist_filter
    } else {
        PlaylistFilter::All
    };
    let mut visible_playlists = Vec::with_capacity(total_count);
    if matches!(filter, PlaylistFilter::All | PlaylistFilter::Cloud) {
        visible_playlists.extend(app.playlists.iter().cloned());
    }
    if matches!(filter, PlaylistFilter::All | PlaylistFilter::Local) {
        visible_playlists.extend(app.local_playlists.iter().cloned());
    }

    if visible_playlists.is_empty() {
        ui.add_space(48.0);
        ui.vertical_centered(|ui| {
            let msg = if app.playlists_loading {
                "Loading playlists..."
            } else if app.user.is_none() {
                "Sign in to sync your SoundCloud playlists"
            } else {
                "No SoundCloud playlists yet"
            };
            ui.label(RichText::new(msg).font(semibold(14.0)).color(TEXT_SECONDARY));
            if !app.playlists_loading {
                ui.add_space(8.0);
                let hint = if app.user.is_none() {
                    "Connect your SoundCloud account in Settings to create and manage cloud playlists"
                } else {
                    "Create a SoundCloud playlist above or add tracks from any list"
                };
                ui.label(RichText::new(hint).font(regular(12.0)).color(TEXT_MUTED));
            }
        });
        return;
    }

    let mut open_id: Option<u64> = None;

    ScrollArea::vertical()
        .id_salt("playlists_grid")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(egui::Margin::symmetric(20, 8))
                .show(ui, |ui| {
                    let avail = ui.available_width();
                    let cols = ((avail / 184.0).floor() as usize).max(2);
                    let gap = 16.0;
                    let card_w = ((avail - gap * (cols as f32 - 1.0)) / cols as f32).floor();

                    for row_chunk in visible_playlists.chunks(cols) {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = gap;
                            for pl in row_chunk {
                                let card_h = card_w + 56.0;
                                let (rect, resp) =
                                    ui.allocate_exact_size(vec2(card_w, card_h), Sense::click());
                                if ui.is_rect_visible(rect) {
                                    let hov_t = ctx.animate_bool_with_time(
                                        resp.id.with("pl_h"),
                                        resp.hovered(),
                                        0.10,
                                    );
                                    let bg = mix_color(pal.bg_surface, pal.bg_hover, hov_t);
                                    let border =
                                        mix_color(pal.border_subtle, pal.border_strong, hov_t);
                                    ui.painter().rect_filled(rect, RADIUS_CARD, bg);
                                    ui.painter().rect_stroke(
                                        rect,
                                        RADIUS_CARD,
                                        Stroke::new(1.0_f32, border),
                                        StrokeKind::Inside,
                                    );

                                    let art_pad = 8.0;
                                    let art_side = (card_w - art_pad * 2.0).max(40.0);
                                    let art_rect = Rect::from_min_size(
                                        pos2(rect.left() + art_pad, rect.top() + art_pad),
                                        vec2(art_side, art_side),
                                    );
                                    let tex = pl
                                        .artwork_url
                                        .as_deref()
                                        .and_then(|u| app.artwork.get_or_request(ctx, u));
                                    paint_square_cover(ui, art_rect, tex, false, pal);

                                    let title_clip = Rect::from_min_size(
                                        pos2(rect.left() + art_pad, art_rect.bottom() + 8.0),
                                        vec2(card_w - art_pad * 2.0, 20.0),
                                    );
                                    paint_clipped_text(
                                        ui,
                                        title_clip,
                                        &pl.title,
                                        semibold(12.0),
                                        TEXT_PRIMARY,
                                    );

                                    let count_lbl =
                                        track_count_label(pl.track_count.max(pl.tracks.len()));
                                    let meta = if pl.is_local {
                                        format!("Local · {count_lbl}")
                                    } else if pl.is_album {
                                        format!("Album · {count_lbl}")
                                    } else {
                                        count_lbl
                                    };
                                    let meta_clip = Rect::from_min_size(
                                        pos2(rect.left() + art_pad, title_clip.bottom()),
                                        vec2(card_w - art_pad * 2.0, 16.0),
                                    );
                                    paint_clipped_text(
                                        ui,
                                        meta_clip,
                                        &meta,
                                        mono(11.0),
                                        TEXT_MUTED,
                                    );
                                }
                                if resp.clicked() {
                                    open_id = Some(pl.id);
                                }
                            }
                        });
                        ui.add_space(gap);
                    }
                });
        });

    if let Some(id) = open_id {
        app.open_playlist(id);
    }
}

pub fn show_queue(app: &mut RustCloudApp, ui: &mut Ui, ctx: &egui::Context, pal: &Palette) {
    let count_str = if !app.queue.is_empty() {
        track_count_label(app.queue.len())
    } else {
        String::new()
    };
    section_header(ui, "Queue", &count_str, pal);

    if app.queue.is_empty() {
        ui.add_space(48.0);
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new("Queue is empty")
                    .font(semibold(14.0))
                    .color(TEXT_SECONDARY),
            );
            ui.add_space(8.0);
            ui.label(
                RichText::new("Play or add tracks from Search, Following, Likes, or Playlists")
                    .font(regular(12.0))
                    .color(TEXT_MUTED),
            );
        });
        return;
    }

    let mut clear_queue = false;
    let mut save_queue_name: Option<String> = None;
    egui::Frame::NONE
        .fill(pal.bg_inner_header)
        .inner_margin(egui::Margin::symmetric(20, 12))
        .show(ui, |ui| {
            if app.queue_save_open {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let w = (ui.available_width() - 168.0).clamp(140.0, 320.0);
                    let resp = styled_text_input(
                        ui,
                        "queue_save_pl_input",
                        &mut app.queue_save_name,
                        "Playlist name",
                        w,
                        32.0,
                        false,
                        None,
                        false,
                        pal,
                    );
                    let enter =
                        resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if ui_button(ui, "Save", true, false, 32.0, pal).clicked() || enter {
                        save_queue_name = Some(app.queue_save_name.clone());
                    }
                    if ui_button(ui, "Cancel", false, false, 32.0, pal).clicked() {
                        app.queue_save_open = false;
                    }
                });
            } else {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if app.user.is_some()
                        && ui_button(ui, "Save as playlist", true, false, 32.0, pal).clicked()
                    {
                        app.queue_save_open = true;
                        app.queue_save_name = format!("Queue ({})", app.queue.len());
                    }
                    if ui_button(ui, "Clear queue", false, false, 32.0, pal).clicked() {
                        clear_queue = true;
                    }
                });
            }
        });

    if let Some(name) = save_queue_name {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            let tracks = app.queue.clone();
            app.create_cloud_playlist(trimmed, false, tracks);
            app.queue_save_open = false;
            app.queue_save_name.clear();
        }
    }

    if clear_queue {
        app.clear_queue();
        return;
    }

    let current_idx = app.queue_index;
    let has_playing = app.current_track().is_some();
    let loading_queue_idx = app.loading_queue_index();
    let is_playing = app.audio_snap.is_playing;
    let can_like = app.user.is_some();

    let mut play_idx: Option<usize> = None;
    let mut remove_idx: Option<usize> = None;
    let mut toggle_like: Option<(u64, bool)> = None;
    let mut copy_link_url: Option<String> = None;
    let mut pick_playlist_track: Option<Track> = None;
    let mut open_artist: Option<u64> = None;

    ScrollArea::vertical()
        .id_salt("queue_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(4.0);
            for (idx, track) in app.queue.iter().enumerate() {
                let act = track_row_with_meta(
                    ui,
                    ctx,
                    &mut app.artwork,
                    idx,
                    track,
                    current_idx == Some(idx) && has_playing,
                    is_playing,
                    can_like,
                    TrackRowMode::Queue,
                    TrackRowMeta {
                        is_loading: loading_queue_idx == Some(idx),
                        ..TrackRowMeta::default()
                    },
                    pal,
                );
                if act.play {
                    play_idx = Some(idx);
                }
                if act.remove {
                    remove_idx = Some(idx);
                }
                if act.toggle_like {
                    toggle_like = Some((track.id, !track.liked));
                }
                if act.copy_link {
                    copy_link_url = track.share_url();
                }
                if act.add_to_playlist {
                    pick_playlist_track = Some(track.clone());
                }
                if let Some(aid) = act.open_artist {
                    open_artist = Some(aid);
                }
            }
        });

    if let Some(idx) = play_idx {
        app.play_queue_index(idx);
    }
    if let Some(idx) = remove_idx {
        app.remove_queue_index(idx);
    }
    if let Some((tid, liked)) = toggle_like {
        app.toggle_like(tid, liked);
    }
    if let Some(url) = copy_link_url {
        app.copy_link(ctx, &url);
    }
    if let Some(track) = pick_playlist_track {
        app.open_playlist_picker(track);
    }
    if let Some(aid) = open_artist {
        app.open_artist(aid);
    }
}

pub fn show_settings(app: &mut RustCloudApp, ui: &mut Ui, pal: &Palette) {
    section_header(ui, "Settings", &format!("v{APP_VERSION}"), pal);

    let panel_w = ui.available_width();
    let content_w = (panel_w - 48.0).clamp(320.0, 680.0);

    ScrollArea::vertical()
        .id_salt("settings_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(egui::Margin::same(24))
                .show(ui, |ui| {
                    ui.set_width(content_w);
                    ui.set_max_width(content_w);
                    ui.spacing_mut().item_spacing.y = 0.0;

                    // ── Appearance ─────────────────────────────────────────────
                    settings_section_label(ui, "Appearance", true);
                    settings_card(ui, content_w, pal, |ui| {
                        let sub = match app.cfg.theme_mode {
                            ThemeMode::CoverArt => "Adaptive tint from active track cover",
                            ThemeMode::Mono => "Neutral graphite with white accent",
                        };
                        setting_row(ui, "Color theme", Some(sub), 168.0, |ui| {
                            let sel = match app.cfg.theme_mode {
                                ThemeMode::CoverArt => 0,
                                ThemeMode::Mono => 1,
                            };
                            if let Some(next) = segmented_option(
                                ui,
                                "settings_theme_mode",
                                &["Cover art", "Mono"],
                                sel,
                                pal,
                            ) {
                                app.cfg.theme_mode = match next {
                                    0 => ThemeMode::CoverArt,
                                    _ => ThemeMode::Mono,
                                };
                                app.save_config();
                            }
                        });

                        card_divider(ui, pal);

                        let win_pct = (app.cfg.window_opacity * 100.0).round() as u32;
                        setting_row(
                            ui,
                            "Window opacity",
                            Some("Background translucency — text and artwork stay opaque"),
                            196.0,
                            |ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                ui.label(
                                    RichText::new(format!("{win_pct}%"))
                                        .font(mono(11.0))
                                        .color(TEXT_SECONDARY),
                                );
                                let mut next_op = app.cfg.window_opacity;
                                let (changed, committed) = studio_slider(
                                    ui,
                                    "settings_window_opacity",
                                    &mut next_op,
                                    MIN_WINDOW_OPACITY,
                                    1.0,
                                    140.0,
                                    pal,
                                );
                                if changed || committed {
                                    app.apply_window_opacity(next_op, committed);
                                }
                            },
                        );

                        card_divider(ui, pal);

                        let os_blur_disabled =
                            app.cfg.backdrop_blur && !app.system_transparency_enabled;
                        let blur_sub = if !app.cfg.backdrop_blur {
                            "Plain transparent background without blur"
                        } else if app.cfg.window_opacity >= 0.995 {
                            "Blurs background once window opacity is below 100%"
                        } else if os_blur_disabled {
                            "Windows Transparency effects are off — plain transparency"
                        } else {
                            "Frosted-glass acrylic blur active behind window"
                        };
                        let blur_ctrl_w = if os_blur_disabled { 244.0 } else { 112.0 };
                        setting_row(ui, "Backdrop blur", Some(blur_sub), blur_ctrl_w, |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            let sel = usize::from(app.cfg.backdrop_blur);
                            if let Some(next) = segmented_option(
                                ui,
                                "settings_backdrop_blur",
                                &["Off", "On"],
                                sel,
                                pal,
                            ) {
                                app.set_backdrop_blur(next == 1);
                            }
                            if os_blur_disabled
                                && ui_button(ui, "Windows settings", false, false, 30.0, pal)
                                    .on_hover_text(
                                        "Enable Transparency effects in Windows Personalization → Colors",
                                    )
                                    .clicked()
                            {
                                crate::platform::open_system_transparency_settings();
                            }
                        });
                    });

                    // ── Account ────────────────────────────────────────────────
                    settings_section_label(ui, "Account", false);
                    settings_card(ui, content_w, pal, |ui| {
                        if let Some(user) = app.user.clone() {
                            setting_row(
                                ui,
                                &user.username,
                                Some("Credentials sealed locally with Windows DPAPI"),
                                140.0,
                                |ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    if ui_button(ui, "Sign out", false, false, 32.0, pal).clicked()
                                    {
                                        app.sign_out();
                                    }
                                    if user.is_go_plus {
                                        mono_tag(ui, "Go+", HQ_GREEN, pal);
                                    }
                                },
                            );
                        } else {
                            egui::Frame::NONE
                                .inner_margin(egui::Margin::same(16))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(
                                        RichText::new(
                                            "Connect SoundCloud to sync Following, Likes, Playlists, and Go+ streams",
                                        )
                                        .font(regular(12.0))
                                        .color(TEXT_SECONDARY),
                                    );
                                    ui.add_space(12.0);
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                                        let lbl = if app.oauth_in_progress {
                                            "Waiting for browser..."
                                        } else {
                                            "Sign in with browser"
                                        };
                                        if ui_button(ui, lbl, true, false, 32.0, pal).clicked()
                                            && !app.oauth_in_progress
                                        {
                                            app.start_browser_oauth(
                                                OAuthLoginMode::PrimaryWithFallback,
                                            );
                                        }
                                        if app.oauth_in_progress {
                                            if ui_button(ui, "Cancel", false, false, 32.0, pal)
                                                .clicked()
                                            {
                                                app.cancel_browser_oauth();
                                            }
                                        } else {
                                            if ui_button(
                                                ui,
                                                "Import Chrome/Edge",
                                                false,
                                                false,
                                                32.0,
                                                pal,
                                            )
                                            .on_hover_text(
                                                "Scans Chrome, Edge, Helium, Brave, Vivaldi, Opera, Arc, and other Chromium browsers",
                                            )
                                            .clicked()
                                            {
                                                app.import_chromium_cookie();
                                            }
                                            if ui_button(
                                                ui,
                                                "Import Firefox/Zen",
                                                false,
                                                false,
                                                32.0,
                                                pal,
                                            )
                                            .on_hover_text(
                                                "Scans Firefox, Zen, LibreWolf, Floorp, and Waterfox profiles",
                                            )
                                            .clicked()
                                            {
                                                app.import_firefox_cookie();
                                            }
                                        }
                                    });
                                    if let Some(url) = &app.oauth_pending_url {
                                        ui.add_space(8.0);
                                        ui.label(
                                            RichText::new(format!("Opened {url}"))
                                                .font(mono(11.0))
                                                .color(TEXT_MUTED),
                                        );
                                    }
                                });

                            card_divider(ui, pal);

                            egui::Frame::NONE
                                .inner_margin(egui::Margin::same(16))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(
                                        RichText::new("Or paste oauth_token / Cookie header")
                                            .font(regular(11.0))
                                            .color(TEXT_MUTED),
                                    );
                                    ui.add_space(8.0);
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 8.0;
                                        let w = (ui.available_width() - 88.0).max(120.0);
                                        let resp = styled_text_input(
                                            ui,
                                            "manual_token_input",
                                            &mut app.token_input,
                                            "2-... or Cookie header",
                                            w,
                                            32.0,
                                            false,
                                            None,
                                            true,
                                            pal,
                                        );
                                        let enter = resp.lost_focus()
                                            && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                        if ui_button(ui, "Sign in", false, false, 32.0, pal)
                                            .clicked()
                                            || enter
                                        {
                                            app.submit_manual_token();
                                        }
                                    });
                                });
                        }
                    });

                    // ── Audio ──────────────────────────────────────────────────
                    settings_section_label(ui, "Audio", false);
                    settings_card(ui, content_w, pal, |ui| {
                        let current_dev = app
                            .cfg
                            .output_device
                            .clone()
                            .unwrap_or_else(|| "System default".to_string());
                        let combo_w = (content_w - 280.0).clamp(140.0, 224.0);
                        setting_row(ui, "Output device", None, combo_w + 84.0, |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            if ui_button(ui, "Rescan", false, false, 32.0, pal).clicked() {
                                app.refresh_audio_devices();
                            }
                            ui.scope(|ui| {
                                ui.spacing_mut().interact_size.y = 32.0;
                                ui.spacing_mut().button_padding = vec2(10.0, 7.0);
                                egui::ComboBox::from_id_salt("output_device_combo")
                                    .width(combo_w)
                                    .height(220.0)
                                    .selected_text(RichText::new(&current_dev).font(regular(12.0)))
                                    .show_ui(ui, |ui| {
                                        if ui
                                            .selectable_label(
                                                app.cfg.output_device.is_none(),
                                                "System default",
                                            )
                                            .clicked()
                                        {
                                            app.set_output_device(None);
                                        }
                                        for dev in app.audio_devices.clone() {
                                            let selected = app.cfg.output_device.as_deref()
                                                == Some(dev.as_str());
                                            if ui.selectable_label(selected, &dev).clicked() {
                                                app.set_output_device(Some(dev));
                                            }
                                        }
                                    });
                            });
                        });

                        card_divider(ui, pal);

                        setting_row(
                            ui,
                            "Prefer HQ streams",
                            Some("AAC 256k / 160k when available"),
                            112.0,
                            |ui| {
                                let sel = usize::from(app.cfg.prefer_hq);
                                if let Some(next) = segmented_option(
                                    ui,
                                    "settings_prefer_hq",
                                    &["Off", "On"],
                                    sel,
                                    pal,
                                ) {
                                    app.cfg.prefer_hq = next == 1;
                                    app.sync_headless();
                                    app.save_config();
                                }
                            },
                        );

                        card_divider(ui, pal);

                        let (bytes, files) = app.cached_disk_usage();
                        let mb = bytes as f64 / (1024.0 * 1024.0);
                        let limit_mb = app.cfg.audio_cache_limit_mb;
                        let cache_sub = if limit_mb > 0 {
                            let limit_lbl = if limit_mb >= 1024 && limit_mb % 1024 == 0 {
                                format!("{} GB", limit_mb / 1024)
                            } else {
                                format!("{limit_mb} MB")
                            };
                            format!("{mb:.1} MB / {limit_lbl} · {files} files")
                        } else {
                            format!("{mb:.1} MB · {files} files · Unlimited")
                        };
                        setting_row(ui, "Audio disk cache", Some(&cache_sub), 120.0, |ui| {
                            if ui_button(ui, "Clear cache", false, false, 32.0, pal).clicked() {
                                app.clear_audio_cache();
                            }
                        });

                        if limit_mb > 0 {
                            egui::Frame::NONE
                                .inner_margin(egui::Margin {
                                    left: 16,
                                    right: 16,
                                    top: 0,
                                    bottom: 12,
                                })
                                .show(ui, |ui| {
                                    let frac = (mb / limit_mb as f64).clamp(0.0, 1.0) as f32;
                                    let (bar_r, _) = ui.allocate_exact_size(
                                        vec2(ui.available_width(), 3.0),
                                        Sense::hover(),
                                    );
                                    ui.painter().rect_filled(bar_r, RADIUS_SM, pal.bg_active);
                                    if frac > 0.0 {
                                        let fill = Rect::from_min_size(
                                            bar_r.left_top(),
                                            vec2((bar_r.width() * frac).max(2.0), bar_r.height()),
                                        );
                                        let bar_col = if frac > 0.9 {
                                            ERROR_RED
                                        } else {
                                            pal.accent
                                        };
                                        ui.painter().rect_filled(fill, RADIUS_SM, bar_col);
                                    }
                                });
                        }

                        card_divider(ui, pal);

                        egui::Frame::NONE
                            .inner_margin(egui::Margin::same(16))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(
                                    RichText::new("Max cache size")
                                        .font(regular(13.0))
                                        .color(TEXT_PRIMARY),
                                );
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new(
                                        "Automatically clears oldest cached tracks once exceeded",
                                    )
                                    .font(regular(11.0))
                                    .color(TEXT_MUTED),
                                );
                                ui.add_space(12.0);
                                let preset_labels =
                                    ["50 MB", "100 MB", "250 MB", "500 MB", "1 GB", "Off"];
                                let sel = CACHE_LIMIT_PRESETS_MB
                                    .iter()
                                    .position(|&p| p == limit_mb)
                                    .unwrap_or_else(|| {
                                        // Snap custom config value to nearest non-zero preset visually.
                                        CACHE_LIMIT_PRESETS_MB
                                            .iter()
                                            .enumerate()
                                            .filter(|(_, &p)| p > 0)
                                            .min_by_key(|(_, &p)| p.abs_diff(limit_mb))
                                            .map(|(i, _)| i)
                                            .unwrap_or(2)
                                    });
                                if let Some(next) = segmented_option(
                                    ui,
                                    "settings_cache_limit",
                                    &preset_labels,
                                    sel,
                                    pal,
                                ) {
                                    if let Some(&mb_val) = CACHE_LIMIT_PRESETS_MB.get(next) {
                                        app.set_audio_cache_limit_mb(mb_val);
                                    }
                                }
                            });
                    });

                    // ── Equalizer ──────────────────────────────────────────────
                    settings_section_label(ui, "Equalizer", false);
                    settings_card(ui, content_w, pal, |ui| {
                        egui::Frame::NONE
                            .inner_margin(egui::Margin::same(16))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                let eq_res = equalizer::show_equalizer_body(
                                    ui,
                                    "settings_eq",
                                    &mut app.cfg.eq_enabled,
                                    &mut app.cfg.eq_no_clip,
                                    &mut app.cfg.eq_gains,
                                    false,
                                    pal,
                                );
                                if eq_res.changed {
                                    app.apply_eq();
                                }
                                if eq_res.commit_config {
                                    app.save_config();
                                }
                            });
                    });

                    // ── Window ─────────────────────────────────────────────────
                    settings_section_label(ui, "Window", false);
                    settings_card(ui, content_w, pal, |ui| {
                        setting_row(
                            ui,
                            "Minimize to tray on close",
                            Some("Releases GPU textures and trims RAM in background"),
                            112.0,
                            |ui| {
                                let sel = usize::from(app.cfg.close_to_tray);
                                if let Some(next) = segmented_option(
                                    ui,
                                    "settings_close_to_tray",
                                    &["Off", "On"],
                                    sel,
                                    pal,
                                ) {
                                    app.cfg.close_to_tray = next == 1;
                                    app.save_config();
                                }
                            },
                        );

                        card_divider(ui, pal);

                        egui::Frame::NONE
                            .inner_margin(egui::Margin::symmetric(16, 12))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                                    keycap(ui, "Space", pal);
                                    ui.label(
                                        RichText::new("Play").font(regular(11.0)).color(TEXT_MUTED),
                                    );
                                    ui.add_space(8.0);
                                    keycap(ui, "Ctrl+F", pal);
                                    ui.label(
                                        RichText::new("Search")
                                            .font(regular(11.0))
                                            .color(TEXT_MUTED),
                                    );
                                    ui.add_space(8.0);
                                    keycap(ui, "Ctrl+L", pal);
                                    ui.label(
                                        RichText::new("Lyrics")
                                            .font(regular(11.0))
                                            .color(TEXT_MUTED),
                                    );
                                    ui.add_space(8.0);
                                    keycap(ui, "Ctrl+E", pal);
                                    ui.label(
                                        RichText::new("Equalizer")
                                            .font(regular(11.0))
                                            .color(TEXT_MUTED),
                                    );
                                    ui.add_space(8.0);
                                    keycap(ui, "Ctrl+Left/Right", pal);
                                    ui.label(
                                        RichText::new("Track")
                                            .font(regular(11.0))
                                            .color(TEXT_MUTED),
                                    );
                                });
                            });
                    });

                    // ── Updates ────────────────────────────────────────────────
                    settings_section_label(ui, "Updates", false);
                    settings_card(ui, content_w, pal, |ui| {
                        let checking = matches!(app.update_status, UpdateStatus::Checking);
                        let subtitle = match &app.update_status {
                            UpdateStatus::Idle => format!("Current version: v{APP_VERSION}"),
                            UpdateStatus::Checking => {
                                format!("v{APP_VERSION} · Checking GitHub releases...")
                            }
                            UpdateStatus::UpToDate { latest } => {
                                format!("v{APP_VERSION} · Up to date ({latest})")
                            }
                            UpdateStatus::UpdateAvailable { latest, .. } => {
                                format!("v{APP_VERSION} · New version {latest} available")
                            }
                            UpdateStatus::NoReleasesYet => {
                                format!("v{APP_VERSION} · No public releases published yet")
                            }
                            UpdateStatus::Error(err) => {
                                format!("v{APP_VERSION} · {err}")
                            }
                        };

                        let download_info = match &app.update_status {
                            UpdateStatus::UpdateAvailable {
                                latest,
                                download_url,
                                release_url,
                            } => Some((latest.clone(), download_url.clone(), release_url.clone())),
                            _ => None,
                        };

                        setting_row(
                            ui,
                            "RustCloud updates",
                            Some(&subtitle),
                            152.0,
                            |ui| {
                                let lbl = if checking {
                                    "Checking..."
                                } else {
                                    "Check for updates"
                                };
                                if ui_button(
                                    ui,
                                    lbl,
                                    download_info.is_none(),
                                    false,
                                    32.0,
                                    pal,
                                )
                                .clicked()
                                    && !checking
                                {
                                    app.check_for_updates();
                                }
                            },
                        );

                        if let Some((latest, download_url, release_url)) = download_info {
                            card_divider(ui, pal);
                            egui::Frame::NONE
                                .inner_margin(egui::Margin::symmetric(16, 12))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal_wrapped(|ui| {
                                        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                                        if ui_button(
                                            ui,
                                            &format!("Download {latest}"),
                                            true,
                                            false,
                                            32.0,
                                            pal,
                                        )
                                        .clicked()
                                        {
                                            let _ = webbrowser::open(&download_url);
                                        }
                                        if release_url != download_url
                                            && ui_button(
                                                ui,
                                                "Release notes",
                                                false,
                                                false,
                                                32.0,
                                                pal,
                                            )
                                            .clicked()
                                        {
                                            let _ = webbrowser::open(&release_url);
                                        }
                                    });
                                });
                        }
                    });

                    ui.add_space(20.0);
                    ui.label(
                        RichText::new(format!(
                            "RustCloud v{APP_VERSION} · Engine base from MotlySCL (GPL-3.0) · Lyrics by LRCLIB"
                        ))
                        .font(mono(11.0))
                        .color(TEXT_MUTED),
                    );
                });
        });
}

fn settings_section_label(ui: &mut Ui, title: &str, first: bool) {
    if !first {
        ui.add_space(24.0);
    }
    ui.label(
        RichText::new(title)
            .font(regular(12.0))
            .color(TEXT_SECONDARY),
    );
    ui.add_space(8.0);
}

fn settings_card(ui: &mut Ui, outer_w: f32, pal: &Palette, body: impl FnOnce(&mut Ui)) {
    egui::Frame::NONE
        .fill(pal.bg_surface)
        .stroke(Stroke::new(1.0_f32, pal.border_subtle))
        .corner_radius(RADIUS_CARD)
        .inner_margin(egui::Margin::ZERO)
        .show(ui, |ui| {
            ui.set_width(outer_w);
            ui.set_max_width(outer_w);
            ui.spacing_mut().item_spacing.y = 0.0;
            body(ui);
        });
}

fn card_divider(ui: &mut Ui, pal: &Palette) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().line_segment(
        [pos2(rect.left(), rect.center().y), pos2(rect.right(), rect.center().y)],
        Stroke::new(1.0_f32, pal.border_subtle),
    );
}

/// Disciplined single settings row: tightly coupled `(title + 3px + subtitle)` on the left,
/// vertically centered opposite the right-aligned control.
fn setting_row(
    ui: &mut Ui,
    title: &str,
    subtitle: Option<&str>,
    control_reserve: f32,
    control: impl FnOnce(&mut Ui),
) {
    egui::Frame::NONE
        .inner_margin(egui::Margin::symmetric(16, 12))
        .show(ui, |ui| {
            let full_w = ui.available_width();
            let row_h = if subtitle.is_some() { 36.0 } else { 32.0 };
            let (rect, _) = ui.allocate_exact_size(vec2(full_w, row_h), Sense::hover());

            let left_w = (full_w - control_reserve - 12.0).max(120.0);
            let left_rect = Rect::from_min_size(rect.left_top(), vec2(left_w, row_h));
            let right_rect = Rect::from_min_max(
                pos2(left_rect.right() + 12.0, rect.top()),
                rect.right_bottom(),
            );

            // Left text column (tightly grouped, optically centered vertically inside `left_rect`).
            let p = ui.painter();
            let title_g = p.layout_no_wrap(title.to_string(), regular(13.0), TEXT_PRIMARY);
            if let Some(sub) = subtitle {
                let sub_g = p.layout_no_wrap(sub.to_string(), regular(11.0), TEXT_MUTED);
                let total_h = title_g.size().y + 3.0 + sub_g.size().y;
                let top_y = left_rect.center().y - total_h * 0.5;
                let title_h = title_g.size().y;
                p.with_clip_rect(left_rect)
                    .galley(pos2(left_rect.left(), top_y), title_g, TEXT_PRIMARY);
                p.with_clip_rect(left_rect).galley(
                    pos2(left_rect.left(), top_y + title_h + 3.0),
                    sub_g,
                    TEXT_MUTED,
                );
            } else {
                let y = left_rect.center().y - title_g.size().y * 0.5;
                p.with_clip_rect(left_rect)
                    .galley(pos2(left_rect.left(), y), title_g, TEXT_PRIMARY);
            }

            // Right control column (vertically centered in row_h, isolated unique ID per row).
            let mut right_ui = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("setting_row", title))
                    .max_rect(right_rect)
                    .layout(Layout::right_to_left(Align::Center)),
            );
            control(&mut right_ui);
        });
}
