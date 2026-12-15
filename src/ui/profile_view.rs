//! Artist / Creator profile page and Search artist cards.
//! Built strictly on RustCloud's quiet obsidian-graphite 4px grid with 1px hairlines.

use egui::{
    pos2, vec2, Align, Layout, Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, Ui,
};

use crate::models::{ProfileTab, Track, UserProfile};
use crate::ui::icons;
use crate::ui::theme::{
    format_relative_age, mix_color, mono, regular, semibold, Palette, ERROR_RED, RADIUS_CARD,
    RADIUS_CTRL, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, ZERO_RADIUS,
};
use crate::ui::widgets::{
    ghost_icon_btn, mono_tag, paint_square_avatar, paint_square_cover, segmented_option,
    track_row_with_meta, ui_button, TrackRowMeta, TrackRowMode,
};
use crate::ui::RustCloudApp;

pub fn format_compact_count(n: u64) -> String {
    if n >= 999_950 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 10_000 {
        format!("{:.0}K", n as f64 / 1_000.0)
    } else if n >= 1_000 {
        format!("{:.1}K", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

pub fn profile_display_name(p: &UserProfile) -> &str {
    let f = p.full_name.trim();
    if f.is_empty() {
        p.username.as_str()
    } else {
        f
    }
}

fn back_button(ui: &mut Ui, ctx: &egui::Context, pal: &Palette) -> bool {
    let (b_rect, b_resp) = ui.allocate_exact_size(vec2(80.0, 32.0), Sense::click());
    if ui.is_rect_visible(b_rect) {
        let hov_t = ctx.animate_bool_with_time(b_resp.id.with("h"), b_resp.hovered(), 0.10);
        let prs_t = ctx.animate_bool_with_time(
            b_resp.id.with("p"),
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
        let g = p.layout_no_wrap("Back".to_string(), regular(12.0), fg);
        p.galley(
            pos2(b_rect.left() + 32.0, b_rect.center().y - g.size().y * 0.5),
            g,
            fg,
        );
    }
    b_resp.clicked()
}

/// Crisp artist card used in `Search -> Artists`.
pub fn artist_card(
    ui: &mut Ui,
    ctx: &egui::Context,
    artwork: &mut crate::artwork::ArtworkCache,
    user: &UserProfile,
    card_w: f32,
    pal: &Palette,
) -> bool {
    let card_h = card_w + 56.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(card_w, card_h), Sense::click());
    if ui.is_rect_visible(rect) {
        let hov_t = ctx.animate_bool_with_time(resp.id.with("ar_h"), resp.hovered(), 0.10);
        let bg = mix_color(pal.bg_surface, pal.bg_hover, hov_t);
        let border = mix_color(pal.border_subtle, pal.border_strong, hov_t);
        ui.painter().rect_filled(rect, RADIUS_CARD, bg);
        ui.painter().rect_stroke(
            rect,
            RADIUS_CARD,
            Stroke::new(1.0_f32, border),
            StrokeKind::Inside,
        );

        let pad = 8.0;
        let art_side = (card_w - pad * 2.0).max(40.0);
        let art_rect = Rect::from_min_size(
            pos2(rect.left() + pad, rect.top() + pad),
            vec2(art_side, art_side),
        );
        let tex = user
            .avatar_url
            .as_deref()
            .and_then(|u| artwork.get_or_request(ctx, u));
        let display = profile_display_name(user);
        paint_square_avatar(ui, art_rect, tex, display, pal);

        let p = ui.painter();
        let text_w = (card_w - 20.0).max(40.0);
        let name_clip = Rect::from_min_size(
            pos2(rect.left() + 10.0, art_rect.bottom() + 8.0),
            vec2(text_w, 20.0),
        );
        let mut name_job = egui::text::LayoutJob::single_section(
            display.to_string(),
            egui::TextFormat {
                font_id: semibold(12.0),
                color: TEXT_PRIMARY,
                ..Default::default()
            },
        );
        name_job.wrap = egui::text::TextWrapping::truncate_at_width(text_w);
        let ng = p.layout_job(name_job);
        p.with_clip_rect(name_clip)
            .galley(name_clip.left_top(), ng, TEXT_PRIMARY);

        let track_word = if user.track_count == 1 {
            "track"
        } else {
            "tracks"
        };
        let meta = format!(
            "{} · {} {}",
            format_compact_count(user.followers_count),
            user.track_count,
            track_word,
        );
        let meta_clip = Rect::from_min_size(
            pos2(rect.left() + 10.0, name_clip.bottom()),
            vec2(text_w, 16.0),
        );
        let mut meta_job = egui::text::LayoutJob::single_section(
            meta,
            egui::TextFormat {
                font_id: mono(11.0),
                color: TEXT_MUTED,
                ..Default::default()
            },
        );
        meta_job.wrap = egui::text::TextWrapping::truncate_at_width(text_w);
        let mg = p.layout_job(meta_job);
        p.with_clip_rect(meta_clip)
            .galley(meta_clip.left_top(), mg, TEXT_MUTED);
    }
    resp.clicked()
}

pub fn show_profile(app: &mut RustCloudApp, ui: &mut Ui, ctx: &egui::Context, pal: &Palette) {
    // Sub-view: inspecting one of the artist's playlists / albums.
    if let Some(pl_id) = app.profile_selected_playlist_id {
        if let Some(pl) = app
            .profile_playlists
            .iter()
            .find(|p| p.id == pl_id)
            .cloned()
        {
            show_artist_playlist_detail(app, ui, ctx, pl, pal);
            return;
        }
    }

    let header_title = app
        .active_profile
        .as_ref()
        .map(|p| profile_display_name(p).to_string())
        .unwrap_or_else(|| "Artist".to_string());
    let permalink = app
        .active_profile
        .as_ref()
        .and_then(|p| p.permalink_url.clone());

    let mut go_back = false;
    let mut trigger_refresh = false;
    let mut open_url: Option<String> = None;

    // 48px Studio header with Back + Artist name + Refresh / External link.
    let (h_rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::hover());
    ui.painter().rect_filled(h_rect, ZERO_RADIUS, pal.bg_inner_header);
    ui.painter().line_segment(
        [
            pos2(h_rect.left(), h_rect.bottom()),
            pos2(h_rect.right(), h_rect.bottom()),
        ],
        Stroke::new(1.0_f32, pal.border_subtle),
    );
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(h_rect.shrink2(vec2(20.0, 0.0)))
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            if back_button(ui, ctx, pal) {
                go_back = true;
            }
            let title_max_w = (h_rect.width() - 40.0 - 44.0 - 150.0).max(80.0);
            ui.scope(|ui| {
                ui.set_max_width(title_max_w);
                ui.add(
                    egui::Label::new(
                        RichText::new(&header_title)
                            .font(semibold(14.0))
                            .color(TEXT_PRIMARY),
                    )
                    .truncate(),
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if let Some(ref url) = permalink {
                    if ghost_icon_btn(
                        ui,
                        vec2(32.0, 32.0),
                        false,
                        false,
                        "Open on SoundCloud",
                        pal,
                        |p, c, col| icons::draw_external_link(p, c, 6.0, col),
                    )
                    .clicked()
                    {
                        open_url = Some(url.clone());
                    }
                }
                let refresh_lbl = if app.profile_loading {
                    "Loading..."
                } else {
                    "Refresh"
                };
                if ui_button(ui, refresh_lbl, false, false, 32.0, pal).clicked()
                    && !app.profile_loading
                {
                    trigger_refresh = true;
                }
            });
        },
    );

    if go_back {
        app.navigate_profile_back();
        return;
    }
    if let Some(url) = open_url {
        let _ = webbrowser::open(&url);
    }
    if trigger_refresh {
        if let Some(uid) = app.active_profile_id {
            app.refresh_artist_profile(uid);
        }
    }

    if app.profile_loading && app.active_profile.is_none() {
        ui.add_space(48.0);
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new("Loading artist profile...")
                    .font(semibold(14.0))
                    .color(TEXT_SECONDARY),
            );
        });
        return;
    }

    if let Some(ref err) = app.profile_error {
        if app.active_profile.is_none() {
            ui.add_space(48.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new("Could not load artist profile")
                        .font(semibold(14.0))
                        .color(ERROR_RED),
                );
                ui.add_space(8.0);
                ui.label(RichText::new(err).font(regular(12.0)).color(TEXT_MUTED));
            });
            return;
        }
    }

    let Some(profile) = app.active_profile.clone() else {
        return;
    };

    let mut trigger_play_artist = false;
    let mut trigger_follow: Option<(u64, bool)> = None;
    let can_follow = app.user.as_ref().is_some_and(|u| u.id != profile.id);

    // Compact studio profile summary card.
    egui::Frame::NONE
        .fill(pal.bg_inner_header)
        .inner_margin(egui::Margin {
            left: 20,
            right: 20,
            top: 16,
            bottom: 12,
        })
        .show(ui, |ui| {
            egui::Frame::NONE
                .fill(pal.bg_surface)
                .corner_radius(RADIUS_CARD)
                .stroke(Stroke::new(1.0_f32, pal.border_subtle))
                .inner_margin(egui::Margin::same(16))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 16.0;

                        let (av_rect, _) =
                            ui.allocate_exact_size(vec2(80.0, 80.0), Sense::hover());
                        let tex = profile
                            .avatar_url
                            .as_deref()
                            .and_then(|u| app.artwork.get_or_request(ctx, u));
                        paint_square_avatar(
                            ui,
                            av_rect,
                            tex,
                            profile_display_name(&profile),
                            pal,
                        );

                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
                                ui.label(
                                    RichText::new(profile_display_name(&profile))
                                        .font(semibold(16.0))
                                        .color(TEXT_PRIMARY),
                                );
                                if profile.verified {
                                    mono_tag(ui, "Verified", pal.accent, pal);
                                }
                            });

                            let mut sub_parts = Vec::new();
                            if !profile.username.is_empty()
                                && !profile
                                    .username
                                    .eq_ignore_ascii_case(profile_display_name(&profile))
                            {
                                sub_parts.push(format!("@{}", profile.username));
                            }
                            match (&profile.city, &profile.country_code) {
                                (Some(c), Some(cc)) => sub_parts.push(format!("{c}, {cc}")),
                                (Some(c), None) => sub_parts.push(c.clone()),
                                (None, Some(cc)) => sub_parts.push(cc.clone()),
                                (None, None) => {}
                            }
                            if !sub_parts.is_empty() {
                                ui.label(
                                    RichText::new(sub_parts.join(" · "))
                                        .font(regular(12.0))
                                        .color(TEXT_MUTED),
                                );
                            }

                            let follower_word = if profile.followers_count == 1 {
                                "follower"
                            } else {
                                "followers"
                            };
                            let track_word = if profile.track_count == 1 {
                                "track"
                            } else {
                                "tracks"
                            };
                            let pl_word = if profile.playlist_count == 1 {
                                "playlist"
                            } else {
                                "playlists"
                            };
                            let stats = format!(
                                "{} {} · {} {} · {} {}",
                                format_compact_count(profile.followers_count),
                                follower_word,
                                profile.track_count,
                                track_word,
                                profile.playlist_count,
                                pl_word,
                            );
                            ui.label(
                                RichText::new(stats)
                                    .font(mono(11.0))
                                    .color(TEXT_SECONDARY),
                            );

                            if let Some(ref desc) = profile.description {
                                let clean: String =
                                    desc.split_whitespace().collect::<Vec<_>>().join(" ");
                                if !clean.is_empty() {
                                    let is_long = clean.chars().count() > 140;
                                    let shown = if is_long && !app.profile_bio_expanded {
                                        let cut: String = clean.chars().take(140).collect();
                                        format!("{cut}...")
                                    } else {
                                        clean
                                    };
                                    ui.add_space(2.0);
                                    ui.label(
                                        RichText::new(shown)
                                            .font(regular(12.0))
                                            .color(TEXT_SECONDARY),
                                    );
                                    if is_long {
                                        let lbl = if app.profile_bio_expanded {
                                            "Show less"
                                        } else {
                                            "Show more"
                                        };
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new(lbl)
                                                        .font(mono(11.0))
                                                        .color(TEXT_MUTED),
                                                )
                                                .frame(false),
                                            )
                                            .clicked()
                                        {
                                            app.profile_bio_expanded = !app.profile_bio_expanded;
                                        }
                                    }
                                }
                            }

                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                                let has_tracks = !app.profile_top_tracks.is_empty()
                                    || !app.profile_tracks.is_empty();
                                if ui_button(ui, "Play", true, false, 32.0, pal).clicked()
                                    && has_tracks
                                {
                                    trigger_play_artist = true;
                                }
                                if can_follow {
                                    let f_lbl = if app.profile_follow_busy {
                                        "Updating..."
                                    } else if profile.is_following {
                                        "Following"
                                    } else {
                                        "Follow"
                                    };
                                    if ui_button(
                                        ui,
                                        f_lbl,
                                        false,
                                        profile.is_following,
                                        32.0,
                                        pal,
                                    )
                                    .clicked()
                                        && !app.profile_follow_busy
                                    {
                                        trigger_follow =
                                            Some((profile.id, !profile.is_following));
                                    }
                                }
                            });
                        });
                    });
                });
        });

    if trigger_play_artist {
        let list = if !app.profile_top_tracks.is_empty() {
            app.profile_top_tracks.clone()
        } else {
            app.profile_tracks.clone()
        };
        if !list.is_empty() {
            app.play_from_list(list, 0);
        }
    }
    if let Some((uid, follow)) = trigger_follow {
        app.toggle_follow_artist(uid, follow);
    }

    // Sub-tabs bar: Popular | Tracks | Reposts | Playlists | Likes
    let mut switched_tab: Option<ProfileTab> = None;
    egui::Frame::NONE
        .fill(pal.bg_inner_header)
        .inner_margin(egui::Margin {
            left: 20,
            right: 20,
            top: 0,
            bottom: 8,
        })
        .show(ui, |ui| {
            let sel = match app.profile_tab {
                ProfileTab::Popular => 0,
                ProfileTab::Tracks => 1,
                ProfileTab::Reposts => 2,
                ProfileTab::Playlists => 3,
                ProfileTab::Likes => 4,
            };
            if let Some(next) = segmented_option(
                ui,
                "artist_profile_tabs",
                &["Popular", "Tracks", "Reposts", "Playlists", "Likes"],
                sel,
                pal,
            ) {
                switched_tab = Some(match next {
                    1 => ProfileTab::Tracks,
                    2 => ProfileTab::Reposts,
                    3 => ProfileTab::Playlists,
                    4 => ProfileTab::Likes,
                    _ => ProfileTab::Popular,
                });
            }
        });

    if let Some(tab) = switched_tab {
        app.profile_tab = tab;
        if tab == ProfileTab::Reposts
            && !app.profile_reposts_loaded
            && !app.profile_reposts_loading
        {
            app.load_profile_reposts(false);
        } else if tab == ProfileTab::Likes
            && !app.profile_likes_loaded
            && !app.profile_likes_loading
        {
            app.load_profile_likes(false);
        }
    }

    match app.profile_tab {
        ProfileTab::Popular => {
            show_profile_track_list(
                app,
                ui,
                ctx,
                "profile_popular_scroll",
                app.profile_top_tracks.clone(),
                false,
                app.profile_loading,
                false,
                "No popular tracks",
                pal,
            );
        }
        ProfileTab::Tracks => {
            let has_more = app.profile_tracks_next_href.is_some();
            let load_more = show_profile_track_list(
                app,
                ui,
                ctx,
                "profile_tracks_scroll",
                app.profile_tracks.clone(),
                false,
                app.profile_tracks_loading,
                has_more,
                "No tracks uploaded yet",
                pal,
            );
            if load_more {
                app.load_profile_tracks(true);
            }
        }
        ProfileTab::Reposts => {
            let has_more = app.profile_reposts_next_href.is_some();
            let load_more = show_profile_track_list(
                app,
                ui,
                ctx,
                "profile_reposts_scroll",
                app.profile_reposts.clone(),
                true,
                app.profile_reposts_loading,
                has_more,
                "No reposted tracks",
                pal,
            );
            if load_more {
                app.load_profile_reposts(true);
            }
        }
        ProfileTab::Playlists => {
            show_profile_playlists_grid(app, ui, ctx, pal);
        }
        ProfileTab::Likes => {
            let has_more = app.profile_likes_next_href.is_some();
            let load_more = show_profile_track_list(
                app,
                ui,
                ctx,
                "profile_likes_scroll",
                app.profile_likes.clone(),
                false,
                app.profile_likes_loading,
                has_more,
                "No public liked tracks",
                pal,
            );
            if load_more {
                app.load_profile_likes(true);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn show_profile_track_list(
    app: &mut RustCloudApp,
    ui: &mut Ui,
    ctx: &egui::Context,
    scroll_id: &str,
    tracks: Vec<Track>,
    is_repost_list: bool,
    loading: bool,
    has_more: bool,
    empty_label: &str,
    pal: &Palette,
) -> bool {
    if tracks.is_empty() {
        ui.add_space(40.0);
        ui.vertical_centered(|ui| {
            let msg = if loading { "Loading..." } else { empty_label };
            ui.label(
                RichText::new(msg)
                    .font(semibold(13.0))
                    .color(TEXT_SECONDARY),
            );
        });
        return false;
    }

    let current_id = app.current_track().map(|t| t.id);
    let loading_id = app.loading_track_id();
    let is_playing = app.audio_snap.is_playing;
    let can_like = app.user.is_some();

    let mut play_idx: Option<usize> = None;
    let mut toggle_like: Option<(u64, bool)> = None;
    let mut enqueue_track: Option<Track> = None;
    let mut pick_playlist_track: Option<Track> = None;
    let mut open_artist: Option<u64> = None;
    let mut load_more = false;

    ScrollArea::vertical()
        .id_salt(scroll_id)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(4.0);
            for (idx, track) in tracks.iter().enumerate() {
                let age = track.created_at.as_deref().and_then(format_relative_age);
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
                        is_repost: is_repost_list,
                        reposter: None,
                        reposter_id: None,
                        age_label: age.as_deref(),
                        is_loading: loading_id == Some(track.id),
                    },
                    pal,
                );
                if act.play {
                    play_idx = Some(idx);
                }
                if act.toggle_like {
                    toggle_like = Some((track.id, !track.liked));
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

            if has_more {
                ui.add_space(16.0);
                ui.vertical_centered(|ui| {
                    let lbl = if loading { "Loading..." } else { "Load more" };
                    if ui_button(ui, lbl, false, false, 32.0, pal).clicked() && !loading {
                        load_more = true;
                    }
                });
                ui.add_space(20.0);
            }
        });

    if let Some(idx) = play_idx {
        app.play_from_list(tracks, idx);
    }
    if let Some((tid, liked)) = toggle_like {
        app.toggle_like(tid, liked);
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

    load_more
}

fn show_profile_playlists_grid(
    app: &mut RustCloudApp,
    ui: &mut Ui,
    ctx: &egui::Context,
    pal: &Palette,
) {
    let playlists = app.profile_playlists.clone();
    if playlists.is_empty() {
        ui.add_space(40.0);
        ui.vertical_centered(|ui| {
            let msg = if app.profile_loading {
                "Loading playlists..."
            } else {
                "No public playlists or albums"
            };
            ui.label(
                RichText::new(msg)
                    .font(semibold(13.0))
                    .color(TEXT_SECONDARY),
            );
        });
        return;
    }

    let mut open_id: Option<u64> = None;

    ScrollArea::vertical()
        .id_salt("profile_playlists_grid")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(egui::Margin::symmetric(20, 12))
                .show(ui, |ui| {
                    let avail = ui.available_width();
                    let cols = ((avail / 184.0).floor() as usize).max(2);
                    let gap = 16.0;
                    let card_w = ((avail - gap * (cols as f32 - 1.0)) / cols as f32).floor();

                    for row_chunk in playlists.chunks(cols) {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = gap;
                            for pl in row_chunk {
                                let card_h = card_w + 56.0;
                                let (rect, resp) =
                                    ui.allocate_exact_size(vec2(card_w, card_h), Sense::click());
                                if ui.is_rect_visible(rect) {
                                    let hov_t = ctx.animate_bool_with_time(
                                        resp.id.with("ppl_h"),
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

                                    let p = ui.painter();
                                    let title_clip = Rect::from_min_size(
                                        pos2(rect.left() + 10.0, art_rect.bottom() + 8.0),
                                        vec2(card_w - 20.0, 20.0),
                                    );
                                    let tg = p.layout_no_wrap(
                                        pl.title.clone(),
                                        semibold(12.0),
                                        TEXT_PRIMARY,
                                    );
                                    p.with_clip_rect(title_clip).galley(
                                        title_clip.left_top(),
                                        tg,
                                        TEXT_PRIMARY,
                                    );

                                    let count = pl.track_count.max(pl.tracks.len());
                                    let kind = if pl.is_album { "Album" } else { "Playlist" };
                                    let meta = format!("{kind} · {count} tracks");
                                    let meta_clip = Rect::from_min_size(
                                        pos2(rect.left() + 10.0, title_clip.bottom()),
                                        vec2(card_w - 20.0, 16.0),
                                    );
                                    let mg = p.layout_no_wrap(meta, mono(11.0), TEXT_MUTED);
                                    p.with_clip_rect(meta_clip).galley(
                                        meta_clip.left_top(),
                                        mg,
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
        app.open_profile_playlist(id);
    }
}

fn show_artist_playlist_detail(
    app: &mut RustCloudApp,
    ui: &mut Ui,
    ctx: &egui::Context,
    pl: crate::models::Playlist,
    pal: &Palette,
) {
    let count = pl.tracks.len().max(pl.track_count);
    let count_str = if count == 1 {
        "1 track".to_string()
    } else {
        format!("{count} tracks")
    };

    let (h_rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::hover());
    ui.painter().rect_filled(h_rect, ZERO_RADIUS, pal.bg_inner_header);
    ui.painter().line_segment(
        [
            pos2(h_rect.left(), h_rect.bottom()),
            pos2(h_rect.right(), h_rect.bottom()),
        ],
        Stroke::new(1.0_f32, pal.border_subtle),
    );
    let mut go_back = false;
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(h_rect.shrink2(vec2(20.0, 0.0)))
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            if back_button(ui, ctx, pal) {
                go_back = true;
            }
            ui.label(
                RichText::new(&pl.title)
                    .font(semibold(14.0))
                    .color(TEXT_PRIMARY),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(&count_str).font(mono(11.0)).color(TEXT_MUTED));
            });
        },
    );

    if go_back {
        app.profile_selected_playlist_id = None;
        return;
    }

    let mut play_all = false;
    let mut copy_local = false;
    egui::Frame::NONE
        .fill(pal.bg_inner_header)
        .inner_margin(egui::Margin::symmetric(20, 12))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                if ui_button(ui, "Play all", true, false, 32.0, pal).clicked() {
                    play_all = true;
                }
                if !pl.tracks.is_empty()
                    && ui_button(ui, "Copy to local", false, false, 32.0, pal).clicked()
                {
                    copy_local = true;
                }
                ui.label(
                    RichText::new(format!("by {}", pl.creator))
                        .font(regular(12.0))
                        .color(TEXT_SECONDARY),
                );
            });
        });

    if play_all && !pl.tracks.is_empty() {
        app.play_from_list(pl.tracks.clone(), 0);
    }
    if copy_local && !pl.tracks.is_empty() {
        app.duplicate_playlist_to_local(&pl.title, pl.tracks.clone());
    }

    show_profile_track_list(
        app,
        ui,
        ctx,
        "profile_pl_detail_scroll",
        pl.tracks,
        false,
        app.profile_playlist_tracks_loading,
        false,
        "No tracks in playlist",
        pal,
    );
}
