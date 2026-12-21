//! Main center content views: For You, Search, Following, Likes, Playlists, Queue, and Settings.
//! Built on a strict 4px spacing grid with Sentence case copy and quiet chrome.

use egui::{
    pos2, vec2, Align, Layout, Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, Ui,
};

use crate::api::feed::MAX_FEED_ITEMS;
use crate::api::history::PlayContext;
use crate::api::updates::{UpdateStatus, APP_VERSION};
use crate::config::{Language, ThemeMode, CACHE_LIMIT_PRESETS_MB, MIN_WINDOW_OPACITY};
use crate::i18n::{
    count_artists, count_files, count_items, count_playlists, count_shelves, count_tracks,
    format_limit_label, tr,
};
use crate::models::{
    FeedFilter, ForYouTab, HomeItem, RecommendedPlaylistSource, SearchMode, Track,
};
use crate::ui::equalizer;
use crate::ui::icons;
use crate::ui::profile_view;
use crate::ui::theme::{
    contrast_ink_on, format_relative_age, mix_color, mono, regular, scale_alpha, semibold,
    Palette, ERROR_RED, HQ_GREEN, PREVIEW_AMBER, RADIUS_CARD, RADIUS_CTRL, RADIUS_SM, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY, ZERO_RADIUS,
};
use crate::ui::widgets::{
    back_button, ghost_icon_btn, keycap, mono_tag, paint_clipped_text, paint_square_avatar,
    paint_square_cover, segmented_option, studio_slider, styled_text_input, track_row_with_meta,
    ui_button, TrackRowMeta, TrackRowMode,
};
use crate::ui::RustCloudApp;

const OAUTH_GUIDE_URL_EN: &str =
    "https://github.com/wellymode/rustcloud/blob/main/docs/OAUTH_TOKEN_GUIDE.md";
const OAUTH_GUIDE_URL_RU: &str =
    "https://github.com/wellymode/rustcloud/blob/main/docs/OAUTH_TOKEN_GUIDE.md#как-получить-oauth_token-из-браузера";

fn oauth_guide_url(lang: Language) -> &'static str {
    match lang {
        Language::En => OAUTH_GUIDE_URL_EN,
        Language::Ru => OAUTH_GUIDE_URL_RU,
    }
}

pub fn show_recommendations(
    app: &mut RustCloudApp,
    ui: &mut Ui,
    ctx: &egui::Context,
    pal: &Palette,
) {
    let lang = app.lang();
    let has_direct_token = app.user.is_some();

    // ── Recommended Mix / Album / Playlist Detail View ─────────────────────────
    if app.for_you_tab == ForYouTab::MoreOfWhatYouLike {
        if let Some(pl_id) = app.rec_selected_playlist_id {
            if let Some(rec) = app.find_recommended_playlist(pl_id).cloned() {
                let pl = rec.playlist;
                let count_str = if pl.tracks.is_empty() && pl.track_count == 0 {
                    if app.rec_playlist_tracks_loading {
                        tr(lang, "Loading...", "Загрузка...").to_string()
                    } else {
                        String::new()
                    }
                } else {
                    count_tracks(lang, pl.tracks.len().max(pl.track_count))
                };
                section_header(ui, &pl.title, &count_str, pal);

                let mut go_back = false;
                let mut play_all = false;
                let mut save_cloud = false;
                let mut toggle_like_pl = false;
                let mut copy_pl_url: Option<String> = None;
                let mut open_creator: Option<u64> = None;
                let pl_share_url = pl.share_url();
                let is_regular_sc_pl = rec.source.is_regular_soundcloud_playlist();
                let is_owned = app.is_owned_cloud_playlist(&pl);
                let is_saved = app.is_playlist_saved(pl.id);
                let save_busy = app.is_playlist_like_busy(pl.id);

                egui::Frame::NONE
                    .fill(pal.bg_inner_header)
                    .inner_margin(egui::Margin::symmetric(20, 12))
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                            if back_button(ui, ctx, lang, pal) {
                                go_back = true;
                            }

                            if !pl.tracks.is_empty()
                                && ui_button(
                                    ui,
                                    tr(lang, "Play all", "Слушать всё"),
                                    true,
                                    false,
                                    32.0,
                                    pal,
                                )
                                .clicked()
                            {
                                play_all = true;
                            }

                            if app.user.is_some() && !is_owned {
                                if is_regular_sc_pl {
                                    let lbl = if save_busy {
                                        tr(lang, "Saving...", "Сохранение...")
                                    } else if is_saved {
                                        tr(lang, "Saved in playlists", "В плейлистах")
                                    } else {
                                        tr(lang, "Save to playlists", "В мои плейлисты")
                                    };
                                    let tip = if is_saved {
                                        tr(
                                            lang,
                                            "Remove from your playlists",
                                            "Убрать из моих плейлистов",
                                        )
                                    } else {
                                        tr(
                                            lang,
                                            "Add this playlist to your SoundCloud library",
                                            "Добавить этот плейлист в вашу библиотеку SoundCloud",
                                        )
                                    };
                                    if ui_button(ui, lbl, false, is_saved, 32.0, pal)
                                        .on_hover_text(tip)
                                        .clicked()
                                        && !save_busy
                                    {
                                        toggle_like_pl = true;
                                    }
                                } else if !pl.tracks.is_empty()
                                    && ui_button(
                                        ui,
                                        tr(lang, "Save to playlists", "В мои плейлисты"),
                                        false,
                                        false,
                                        32.0,
                                        pal,
                                    )
                                    .clicked()
                                {
                                    save_cloud = true;
                                }
                            }

                            if let Some(ref url) = pl_share_url {
                                if ghost_icon_btn(
                                    ui,
                                    vec2(32.0, 32.0),
                                    false,
                                    false,
                                    tr(lang, "Copy link", "Скопировать ссылку"),
                                    pal,
                                    |p, c, col| icons::draw_link(p, c, 5.8, col),
                                )
                                .clicked()
                                {
                                    copy_pl_url = Some(url.clone());
                                }
                            }

                            if pl.is_album {
                                mono_tag(ui, tr(lang, "Album", "Альбом"), TEXT_SECONDARY, pal);
                            }

                            if let Some(cid) = pl.creator_id {
                                if !pl.creator.is_empty() {
                                    let resp = ui.add(
                                        egui::Button::new(
                                            RichText::new(format!(
                                                "{} {}",
                                                tr(lang, "by", "от"),
                                                pl.creator
                                            ))
                                            .font(regular(12.0))
                                            .color(TEXT_SECONDARY),
                                        )
                                        .frame(false),
                                    );
                                    if resp.clicked() {
                                        open_creator = Some(cid);
                                    }
                                }
                            } else if let Some(ref sub) = rec.subtitle {
                                ui.label(
                                    RichText::new(sub).font(regular(12.0)).color(TEXT_MUTED),
                                );
                            } else if !pl.creator.is_empty() {
                                ui.label(
                                    RichText::new(format!(
                                        "{} {}",
                                        tr(lang, "by", "от"),
                                        pl.creator
                                    ))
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
                if toggle_like_pl {
                    app.toggle_playlist_saved(pl.clone());
                }
                if save_cloud && !pl.tracks.is_empty() {
                    app.create_cloud_playlist(&pl.title, false, pl.tracks.clone());
                }
                if play_all && !pl.tracks.is_empty() {
                    let play_ctx = PlayContext::recommended_playlist(pl.id, &rec.source);
                    app.play_from_list_with_context(pl.tracks.clone(), 0, play_ctx);
                }

                if pl.tracks.is_empty() {
                    ui.add_space(48.0);
                    ui.vertical_centered(|ui| {
                        let msg = if app.rec_playlist_tracks_loading {
                            tr(lang, "Loading tracks...", "Загрузка треков...")
                        } else {
                            tr(lang, "No tracks in this mix", "В этом миксе нет треков")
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
                let mut download_track: Option<Track> = None;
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
                                    is_downloading: app.downloading_track_ids.contains(&track.id),
                                    ..TrackRowMeta::default()
                                },
                                lang,
                                pal,
                            );
                            if act.play {
                                play_idx = Some(idx);
                            }
                            if act.toggle_like {
                                toggle_like = Some((track.id, !track.liked));
                            }
                            if act.download {
                                download_track = Some(track.clone());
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
                    let play_ctx = PlayContext::recommended_playlist(pl.id, &rec.source);
                    app.play_from_list_with_context(pl.tracks, idx, play_ctx);
                }
                if let Some((tid, liked)) = toggle_like {
                    app.toggle_like(tid, liked);
                }
                if let Some(track) = download_track {
                    app.prompt_download_track(track);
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
    let recent_len = app.cloud_play_history.len();
    let (header_title, header_meta) = match app.for_you_tab {
        ForYouTab::MoreOfWhatYouLike => {
            let shelf_count = app.rec_shelves.len();
            let meta = if app.rec_loading && shelf_count == 0 {
                tr(lang, "Loading...", "Загрузка...").to_string()
            } else if shelf_count > 0 {
                count_shelves(lang, shelf_count)
            } else {
                String::new()
            };
            (tr(lang, "For you", "Для вас"), meta)
        }
        ForYouTab::RecentlyPlayed => {
            let meta = if recent_len > 0 {
                format!("SoundCloud · {}", count_tracks(lang, recent_len))
            } else if app.rec_loading && has_direct_token {
                tr(lang, "Loading...", "Загрузка...").to_string()
            } else {
                String::new()
            };
            (tr(lang, "Recently played", "Недавно прослушанные"), meta)
        }
    };
    section_header(ui, header_title, &header_meta, pal);

    let mut trigger_refresh = false;
    let mut trigger_play_history = false;
    let mut trigger_clear_history = false;

    let sel_tab = match app.for_you_tab {
        ForYouTab::MoreOfWhatYouLike => 0,
        ForYouTab::RecentlyPlayed => 1,
    };
    let has_history = has_direct_token && recent_len > 0;

    egui::Frame::NONE
        .fill(pal.bg_inner_header)
        .inner_margin(egui::Margin::symmetric(20, 12))
        .show(ui, |ui| {
            let subtab_labels = [
                tr(lang, "For you", "Для вас"),
                tr(lang, "Recently played", "Недавно"),
            ];
            let narrow = ui.available_width() < 540.0;
            let show_subtab = |ui: &mut Ui, tab: &mut ForYouTab, confirm: &mut bool| {
                if let Some(next) =
                    segmented_option(ui, "for_you_subtab", &subtab_labels, sel_tab, pal)
                {
                    *tab = match next {
                        1 => ForYouTab::RecentlyPlayed,
                        _ => ForYouTab::MoreOfWhatYouLike,
                    };
                    *confirm = false;
                }
            };

            if narrow {
                show_subtab(ui, &mut app.for_you_tab, &mut app.history_clear_confirm);
                if has_direct_token {
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                        match app.for_you_tab {
                            ForYouTab::MoreOfWhatYouLike => {
                                let lbl = if app.rec_loading {
                                    tr(lang, "Loading...", "Загрузка...")
                                } else {
                                    tr(lang, "Refresh", "Обновить")
                                };
                                if ui_button(ui, lbl, false, false, 32.0, pal).clicked()
                                    && !app.rec_loading
                                {
                                    trigger_refresh = true;
                                }
                            }
                            ForYouTab::RecentlyPlayed => {
                                if has_history
                                    && ui_button(
                                        ui,
                                        tr(lang, "Play all", "Слушать всё"),
                                        true,
                                        false,
                                        32.0,
                                        pal,
                                    )
                                    .clicked()
                                {
                                    trigger_play_history = true;
                                }
                                let lbl = if app.rec_loading {
                                    tr(lang, "Loading...", "Загрузка...")
                                } else {
                                    tr(lang, "Refresh", "Обновить")
                                };
                                if ui_button(ui, lbl, false, false, 32.0, pal).clicked()
                                    && !app.rec_loading
                                {
                                    trigger_refresh = true;
                                }
                                if has_history && app.has_direct_token() {
                                    if app.history_clear_confirm {
                                        if ui_button(
                                            ui,
                                            tr(lang, "Confirm clear", "Подтвердить"),
                                            false,
                                            true,
                                            32.0,
                                            pal,
                                        )
                                        .clicked()
                                            && !app.history_clearing
                                        {
                                            trigger_clear_history = true;
                                        }
                                        if ui_button(
                                            ui,
                                            tr(lang, "Cancel", "Отмена"),
                                            false,
                                            false,
                                            32.0,
                                            pal,
                                        )
                                        .clicked()
                                        {
                                            app.history_clear_confirm = false;
                                        }
                                    } else {
                                        let clr_lbl = if app.history_clearing {
                                            tr(lang, "Clearing...", "Очистка...")
                                        } else {
                                            tr(lang, "Clear history", "Очистить")
                                        };
                                        if ui_button(ui, clr_lbl, false, false, 32.0, pal)
                                            .clicked()
                                            && !app.history_clearing
                                        {
                                            app.history_clear_confirm = true;
                                        }
                                    }
                                }
                            }
                        }
                    });
                }
            } else {
                ui.horizontal(|ui| {
                    show_subtab(ui, &mut app.for_you_tab, &mut app.history_clear_confirm);
                    if has_direct_token {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            match app.for_you_tab {
                                ForYouTab::MoreOfWhatYouLike => {
                                    let lbl = if app.rec_loading {
                                        tr(lang, "Loading...", "Загрузка...")
                                    } else {
                                        tr(lang, "Refresh", "Обновить")
                                    };
                                    if ui_button(ui, lbl, false, false, 32.0, pal).clicked()
                                        && !app.rec_loading
                                    {
                                        trigger_refresh = true;
                                    }
                                }
                                ForYouTab::RecentlyPlayed => {
                                    if has_history && app.has_direct_token() {
                                        if app.history_clear_confirm {
                                            if ui_button(
                                                ui,
                                                tr(lang, "Cancel", "Отмена"),
                                                false,
                                                false,
                                                32.0,
                                                pal,
                                            )
                                            .clicked()
                                            {
                                                app.history_clear_confirm = false;
                                            }
                                            if ui_button(
                                                ui,
                                                tr(lang, "Confirm clear", "Подтвердить"),
                                                false,
                                                true,
                                                32.0,
                                                pal,
                                            )
                                            .clicked()
                                                && !app.history_clearing
                                            {
                                                trigger_clear_history = true;
                                            }
                                        } else {
                                            let clr_lbl = if app.history_clearing {
                                                tr(lang, "Clearing...", "Очистка...")
                                            } else {
                                                tr(lang, "Clear history", "Очистить")
                                            };
                                            if ui_button(ui, clr_lbl, false, false, 32.0, pal)
                                                .clicked()
                                                && !app.history_clearing
                                            {
                                                app.history_clear_confirm = true;
                                            }
                                        }
                                    }
                                    let lbl = if app.rec_loading {
                                        tr(lang, "Loading...", "Загрузка...")
                                    } else {
                                        tr(lang, "Refresh", "Обновить")
                                    };
                                    if ui_button(ui, lbl, false, false, 32.0, pal).clicked()
                                        && !app.rec_loading
                                    {
                                        trigger_refresh = true;
                                    }
                                    if has_history
                                        && ui_button(
                                            ui,
                                            tr(lang, "Play all", "Слушать всё"),
                                            true,
                                            false,
                                            32.0,
                                            pal,
                                        )
                                        .clicked()
                                    {
                                        trigger_play_history = true;
                                    }
                                }
                            }
                        });
                    }
                });
            }
        });

    if trigger_refresh {
        app.history_clear_confirm = false;
        app.load_recommendations();
    }
    if trigger_clear_history {
        app.clear_cloud_play_history();
    }
    if trigger_play_history {
        let list = app.cloud_play_history.clone();
        if !list.is_empty() {
            app.play_from_list_with_context(list, 0, PlayContext::history());
        }
    }

    // ── Auth required gate (1-click OAuth 2.1 primary + direct cookie option) ─
    if !has_direct_token {
        if app.auth_verifying {
            ui.add_space(48.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(tr(
                        lang,
                        "Restoring SoundCloud session...",
                        "Восстановление сессии SoundCloud...",
                    ))
                    .font(semibold(14.0))
                    .color(TEXT_SECONDARY),
                );
            });
            return;
        }
        let card_w = (ui.available_width() - 40.0).clamp(300.0, 560.0);
        ui.add_space(32.0);
        ui.vertical_centered(|ui| {
            egui::Frame::NONE
                .fill(pal.bg_surface)
                .stroke(Stroke::new(1.0_f32, pal.border_subtle))
                .corner_radius(RADIUS_CARD)
                .inner_margin(egui::Margin::same(20))
                .show(ui, |ui| {
                    ui.set_width(card_w);
                    ui.set_max_width(card_w);
                    ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                        ui.label(
                            RichText::new(tr(
                                lang,
                                "Sign in to SoundCloud",
                                "Войдите в SoundCloud",
                            ))
                            .font(semibold(14.0))
                            .color(TEXT_PRIMARY),
                        );
                        ui.add_space(8.0);
                        let desc = match app.for_you_tab {
                            ForYouTab::MoreOfWhatYouLike => tr(
                                lang,
                                "One-click SoundCloud OAuth 2.1 keeps your session alive for 90 days with automatic token refresh and loads your personal mixes, likes, and history.",
                                "Вход в один клик через SoundCloud OAuth 2.1 держит сессию до 90 дней с автообновлением токена и загружает ваши персональные миксы, лайки и историю.",
                            ),
                            ForYouTab::RecentlyPlayed => tr(
                                lang,
                                "Sign in via SoundCloud OAuth 2.1 (auto-refreshing 90-day session) or browser cookie to sync your cloud listening history.",
                                "Войдите через SoundCloud OAuth 2.1 (сессия на 90 дней с автообновлением) или cookie браузера для синхронизации облачной истории.",
                            ),
                        };
                        ui.label(RichText::new(desc).font(regular(12.0)).color(TEXT_MUTED));
                        ui.add_space(16.0);

                        if app.oauth_in_progress {
                            ui.label(
                                RichText::new(tr(
                                    lang,
                                    "Waiting for approval in your browser...",
                                    "Ожидаем подтверждения входа в браузере...",
                                ))
                                .font(semibold(12.0))
                                .color(pal.accent),
                            );
                            ui.add_space(8.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                                if let Some(ref url) = app.oauth_pending_url.clone() {
                                    if ui_button(
                                        ui,
                                        tr(lang, "Open link again", "Открыть ссылку снова"),
                                        false,
                                        false,
                                        32.0,
                                        pal,
                                    )
                                    .clicked()
                                    {
                                        let _ = webbrowser::open(url);
                                    }
                                    if ui_button(
                                        ui,
                                        tr(lang, "Copy link", "Скопировать ссылку"),
                                        false,
                                        false,
                                        32.0,
                                        pal,
                                    )
                                    .clicked()
                                    {
                                        app.copy_link(ctx, url);
                                    }
                                }
                                if ui_button(
                                    ui,
                                    tr(lang, "Cancel", "Отмена"),
                                    false,
                                    false,
                                    32.0,
                                    pal,
                                )
                                .clicked()
                                {
                                    app.cancel_browser_oauth_login();
                                }
                            });
                        } else {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                                if ui_button(
                                    ui,
                                    tr(
                                        lang,
                                        "Sign in with SoundCloud (OAuth 2.1)",
                                        "Войти через SoundCloud (OAuth 2.1)",
                                    ),
                                    true,
                                    false,
                                    32.0,
                                    pal,
                                )
                                .clicked()
                                {
                                    app.start_browser_oauth_login();
                                }
                                let toggle_lbl = if app.show_cookie_login {
                                    tr(lang, "Hide cookie input", "Скрыть вход по cookie")
                                } else {
                                    tr(lang, "Use cookie token", "Войти по cookie")
                                };
                                if ui_button(ui, toggle_lbl, false, false, 32.0, pal).clicked() {
                                    app.show_cookie_login = !app.show_cookie_login;
                                }
                            });
                        }

                        if app.show_cookie_login && !app.oauth_in_progress {
                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                let w = (ui.available_width() - 96.0).max(120.0);
                                let resp = styled_text_input(
                                    ui,
                                    "for_you_token_input",
                                    &mut app.token_input,
                                    tr(lang, "oauth_token or Cookie header", "oauth_token или Cookie"),
                                    w,
                                    32.0,
                                    false,
                                    None,
                                    true,
                                    pal,
                                );
                                let enter =
                                    resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                if ui_button(
                                    ui,
                                    tr(lang, "Sign in", "Войти"),
                                    false,
                                    false,
                                    32.0,
                                    pal,
                                )
                                .clicked()
                                    || enter
                                {
                                    app.submit_manual_token();
                                }
                            });
                            ui.add_space(8.0);
                            if ui_button(
                                ui,
                                tr(
                                    lang,
                                    "How to get oauth_token (GitHub guide)",
                                    "Как получить oauth_token (гайд на GitHub)",
                                ),
                                false,
                                false,
                                28.0,
                                pal,
                            )
                            .clicked()
                            {
                                let _ = webbrowser::open(oauth_guide_url(lang));
                            }
                        }
                    });
                });
        });
        return;
    }

    // ── Sub-tab 2: Cloud Recently Played (/me/play-history/tracks) ─────────────
    if app.for_you_tab == ForYouTab::RecentlyPlayed {
        let recent_tracks = app.cloud_play_history.clone();
        if recent_tracks.is_empty() {
            ui.add_space(48.0);
            ui.vertical_centered(|ui| {
                if app.rec_loading {
                    ui.label(
                        RichText::new(tr(
                            lang,
                            "Loading SoundCloud history...",
                            "Загрузка истории SoundCloud...",
                        ))
                        .font(semibold(14.0))
                        .color(TEXT_SECONDARY),
                    );
                } else {
                    ui.label(
                        RichText::new(tr(
                            lang,
                            "No SoundCloud listening history yet",
                            "История прослушиваний SoundCloud пока пуста",
                        ))
                        .font(semibold(14.0))
                        .color(TEXT_SECONDARY),
                    );
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(tr(
                            lang,
                            "Tracks played on SoundCloud (web, mobile, or RustCloud) will appear here",
                            "Треки, прослушанные в SoundCloud (браузере, приложении или RustCloud), появятся здесь",
                        ))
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
        let can_like = app.user.is_some();

        let mut play_idx: Option<usize> = None;
        let mut toggle_like: Option<(u64, bool)> = None;
        let mut download_track: Option<Track> = None;
        let mut copy_link_url: Option<String> = None;
        let mut enqueue_track: Option<Track> = None;
        let mut pick_playlist_track: Option<Track> = None;
        let mut open_artist: Option<u64> = None;

        ScrollArea::vertical()
            .id_salt("recently_played_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(4.0);
                for (idx, track) in recent_tracks.iter().enumerate() {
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
                            is_downloading: app.downloading_track_ids.contains(&track.id),
                            ..TrackRowMeta::default()
                        },
                        lang,
                        pal,
                    );
                    if act.play {
                        play_idx = Some(idx);
                    }
                    if act.toggle_like {
                        toggle_like = Some((track.id, !track.liked));
                    }
                    if act.download {
                        download_track = Some(track.clone());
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
            app.play_from_list_with_context(recent_tracks, idx, PlayContext::history());
        }
        if let Some((tid, liked)) = toggle_like {
            app.toggle_like(tid, liked);
        }
        if let Some(track) = download_track {
            app.prompt_download_track(track);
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

    // ── Sub-tab 1: Native SoundCloud Home Shelves ──────────────────────────────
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

    if app.rec_shelves.is_empty() {
        ui.add_space(48.0);
        ui.vertical_centered(|ui| {
            if app.rec_loading {
                ui.label(
                    RichText::new(tr(
                        lang,
                        "Loading your SoundCloud Home...",
                        "Загрузка главной SoundCloud...",
                    ))
                    .font(semibold(14.0))
                    .color(TEXT_SECONDARY),
                );
            } else {
                ui.label(
                    RichText::new(tr(
                        lang,
                        "No SoundCloud shelves loaded",
                        "Полки SoundCloud не загружены",
                    ))
                    .font(semibold(14.0))
                    .color(TEXT_SECONDARY),
                );
                ui.add_space(12.0);
                if ui_button(
                    ui,
                    tr(lang, "Refresh", "Обновить"),
                    true,
                    false,
                    32.0,
                    pal,
                )
                .clicked()
                {
                    app.load_recommendations();
                }
            }
        });
        return;
    }

    let mut open_playlist: Option<(u64, bool)> = None;
    let mut play_single_track: Option<Track> = None;
    let mut open_artist: Option<u64> = None;

    ScrollArea::vertical()
        .id_salt("recommendations_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (shelf_idx, shelf) in app.rec_shelves.iter().enumerate() {
                if shelf.items.is_empty() {
                    continue;
                }
                if shelf_idx > 0 {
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

                egui::Frame::NONE
                    .inner_margin(egui::Margin {
                        left: 20,
                        right: 20,
                        top: 12,
                        bottom: 12,
                    })
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(&shelf.title)
                                    .font(semibold(13.0))
                                    .color(TEXT_PRIMARY),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new(count_items(lang, shelf.items.len()))
                                        .font(mono(11.0))
                                        .color(TEXT_MUTED),
                                );
                            });
                        });

                        if let Some(ref desc) = shelf.description {
                            ui.add_space(2.0);
                            ui.label(RichText::new(desc).font(regular(11.0)).color(TEXT_MUTED));
                        }

                        ui.add_space(12.0);

                        ScrollArea::horizontal()
                            .id_salt(("home_shelf", &shelf.id, shelf_idx))
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 12.0;
                                    let card_w = 156.0;
                                    let card_h = 212.0;

                                    for (item_idx, item) in shelf.items.iter().enumerate() {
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

                                        match item {
                                            HomeItem::Playlist(rec) => {
                                                let pl = &rec.playlist;
                                                let chip_resp = ui.interact(
                                                    play_chip,
                                                    ui.id().with((
                                                        "home_pl_play",
                                                        shelf_idx,
                                                        pl.id,
                                                        item_idx,
                                                    )),
                                                    Sense::click(),
                                                );
                                                let card_hovered =
                                                    resp.hovered() || chip_resp.hovered();

                                                if ui.is_rect_visible(rect) {
                                                    let hov_t = ctx.animate_bool_with_time(
                                                        resp.id.with("h"),
                                                        card_hovered,
                                                        0.10,
                                                    );
                                                    let bg = mix_color(
                                                        pal.bg_surface,
                                                        pal.bg_hover,
                                                        hov_t,
                                                    );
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

                                                    let tex = pl.artwork_url.as_deref().and_then(
                                                        |u| app.artwork.get_or_request(ctx, u),
                                                    );
                                                    paint_square_cover(
                                                        ui, art_rect, tex, false, pal,
                                                    );

                                                    if hov_t > 0.02 {
                                                        let p = ui.painter();
                                                        let chip_fill =
                                                            scale_alpha(pal.accent, hov_t);
                                                        let chip_ink = scale_alpha(
                                                            contrast_ink_on(pal.accent),
                                                            hov_t,
                                                        );
                                                        p.rect_filled(
                                                            play_chip,
                                                            RADIUS_CTRL,
                                                            chip_fill,
                                                        );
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
                                                        pos2(
                                                            rect.left() + art_pad,
                                                            art_rect.bottom() + 8.0,
                                                        ),
                                                        vec2(card_w - art_pad * 2.0, 18.0),
                                                    );
                                                    paint_clipped_text(
                                                        ui,
                                                        title_clip,
                                                        &pl.title,
                                                        semibold(12.0),
                                                        TEXT_PRIMARY,
                                                    );

                                                    let kind_lbl = if pl.is_album {
                                                        tr(lang, "Album", "Альбом")
                                                    } else if matches!(
                                                        rec.source,
                                                        RecommendedPlaylistSource::SystemPlaylist { .. }
                                                            | RecommendedPlaylistSource::TrackSeededMix { .. }
                                                    ) {
                                                        tr(lang, "Mix", "Микс")
                                                    } else {
                                                        tr(lang, "Playlist", "Плейлист")
                                                    };
                                                    let count_n =
                                                        pl.track_count.max(pl.tracks.len());
                                                    let meta_txt = if !pl.creator.is_empty() {
                                                        format!("{kind_lbl} · {}", pl.creator)
                                                    } else if let Some(ref sub) = rec.subtitle {
                                                        sub.clone()
                                                    } else if count_n > 0 {
                                                        format!(
                                                            "{kind_lbl} · {}",
                                                            count_tracks(lang, count_n)
                                                        )
                                                    } else {
                                                        kind_lbl.to_string()
                                                    };
                                                    let meta_clip = Rect::from_min_size(
                                                        pos2(
                                                            rect.left() + art_pad,
                                                            title_clip.bottom() + 4.0,
                                                        ),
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
                                            HomeItem::Track(track) => {
                                                let card_hovered = resp.hovered();
                                                if ui.is_rect_visible(rect) {
                                                    let hov_t = ctx.animate_bool_with_time(
                                                        resp.id.with("h"),
                                                        card_hovered,
                                                        0.10,
                                                    );
                                                    let bg = mix_color(
                                                        pal.bg_surface,
                                                        pal.bg_hover,
                                                        hov_t,
                                                    );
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

                                                    let tex = track
                                                        .artwork_url
                                                        .as_deref()
                                                        .and_then(|u| {
                                                            app.artwork.get_or_request(ctx, u)
                                                        });
                                                    paint_square_cover(
                                                        ui, art_rect, tex, false, pal,
                                                    );

                                                    if hov_t > 0.02 {
                                                        let p = ui.painter();
                                                        let chip_fill =
                                                            scale_alpha(pal.accent, hov_t);
                                                        let chip_ink = scale_alpha(
                                                            contrast_ink_on(pal.accent),
                                                            hov_t,
                                                        );
                                                        p.rect_filled(
                                                            play_chip,
                                                            RADIUS_CTRL,
                                                            chip_fill,
                                                        );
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
                                                        pos2(
                                                            rect.left() + art_pad,
                                                            art_rect.bottom() + 8.0,
                                                        ),
                                                        vec2(card_w - art_pad * 2.0, 18.0),
                                                    );
                                                    paint_clipped_text(
                                                        ui,
                                                        title_clip,
                                                        &track.title,
                                                        semibold(12.0),
                                                        TEXT_PRIMARY,
                                                    );
                                                    let meta_clip = Rect::from_min_size(
                                                        pos2(
                                                            rect.left() + art_pad,
                                                            title_clip.bottom() + 4.0,
                                                        ),
                                                        vec2(card_w - art_pad * 2.0, 16.0),
                                                    );
                                                    paint_clipped_text(
                                                        ui,
                                                        meta_clip,
                                                        &track.artist,
                                                        regular(11.0),
                                                        TEXT_MUTED,
                                                    );
                                                }

                                                if resp.clicked() {
                                                    play_single_track = Some(track.clone());
                                                }
                                            }
                                            HomeItem::Artist(artist) => {
                                                if ui.is_rect_visible(rect) {
                                                    let hov_t = ctx.animate_bool_with_time(
                                                        resp.id.with("h"),
                                                        resp.hovered(),
                                                        0.10,
                                                    );
                                                    let bg = mix_color(
                                                        pal.bg_surface,
                                                        pal.bg_hover,
                                                        hov_t,
                                                    );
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

                                                    let tex = artist
                                                        .avatar_url
                                                        .as_deref()
                                                        .and_then(|u| {
                                                            app.artwork.get_or_request(ctx, u)
                                                        });
                                                    paint_square_avatar(
                                                        ui,
                                                        art_rect,
                                                        tex,
                                                        &artist.username,
                                                        pal,
                                                    );

                                                    let title_clip = Rect::from_min_size(
                                                        pos2(
                                                            rect.left() + art_pad,
                                                            art_rect.bottom() + 8.0,
                                                        ),
                                                        vec2(card_w - art_pad * 2.0, 18.0),
                                                    );
                                                    paint_clipped_text(
                                                        ui,
                                                        title_clip,
                                                        &artist.username,
                                                        semibold(12.0),
                                                        TEXT_PRIMARY,
                                                    );
                                                    let meta_clip = Rect::from_min_size(
                                                        pos2(
                                                            rect.left() + art_pad,
                                                            title_clip.bottom() + 4.0,
                                                        ),
                                                        vec2(card_w - art_pad * 2.0, 16.0),
                                                    );
                                                    paint_clipped_text(
                                                        ui,
                                                        meta_clip,
                                                        tr(lang, "Artist", "Артист"),
                                                        regular(11.0),
                                                        TEXT_MUTED,
                                                    );
                                                }

                                                if resp.clicked() {
                                                    open_artist = Some(artist.id);
                                                }
                                            }
                                        }
                                    }
                                });
                                ui.add_space(8.0);
                            });
                    });
            }
            ui.add_space(16.0);
        });

    if let Some((pl_id, auto_play)) = open_playlist {
        app.open_recommended_playlist(pl_id, auto_play);
    }
    if let Some(track) = play_single_track {
        app.play_from_list_with_context(vec![track], 0, PlayContext::homepage());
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
    let lang = app.lang();
    let count_str = match app.search_mode {
        SearchMode::Tracks => {
            if app.search_loading {
                tr(lang, "Searching...", "Поиск...").to_string()
            } else if !app.search_results.is_empty() {
                count_tracks(lang, app.search_results.len())
            } else {
                String::new()
            }
        }
        SearchMode::Artists => {
            if app.search_users_loading {
                tr(lang, "Searching...", "Поиск...").to_string()
            } else if !app.search_users_results.is_empty() {
                count_artists(lang, app.search_users_results.len())
            } else {
                String::new()
            }
        }
    };
    section_header(ui, tr(lang, "Search", "Поиск"), &count_str, pal);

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
                    SearchMode::Tracks => tr(lang, "Search tracks", "Поиск треков"),
                    SearchMode::Artists => tr(lang, "Search artists", "Поиск артистов"),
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
                if ui_button(
                    ui,
                    tr(lang, "Search", "Найти"),
                    true,
                    false,
                    36.0,
                    pal,
                )
                .clicked()
                    || enter
                {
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
                &[tr(lang, "Tracks", "Треки"), tr(lang, "Artists", "Артисты")],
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
                        RichText::new(tr(lang, "Searching artists...", "Поиск артистов..."))
                            .font(semibold(14.0))
                            .color(TEXT_SECONDARY),
                    );
                } else if app.search_users_submitted {
                    ui.label(
                        RichText::new(tr(lang, "No artists found", "Артисты не найдены"))
                            .font(semibold(14.0))
                            .color(TEXT_SECONDARY),
                    );
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(tr(
                            lang,
                            "Try a different artist name or handle",
                            "Попробуйте другое имя или ник артиста",
                        ))
                        .font(regular(12.0))
                        .color(TEXT_MUTED),
                    );
                } else {
                    ui.label(
                        RichText::new(tr(
                            lang,
                            "Find SoundCloud artists",
                            "Найдите артистов SoundCloud",
                        ))
                        .font(semibold(14.0))
                        .color(TEXT_SECONDARY),
                    );
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(tr(
                            lang,
                            "Open any artist page to browse tracks, reposts, playlists, and likes",
                            "Откройте страницу артиста, чтобы смотреть треки, репосты, плейлисты и лайки",
                        ))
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
                                        lang,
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
                                    tr(lang, "Loading...", "Загрузка...")
                                } else {
                                    tr(lang, "Load more", "Загрузить ещё")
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
                    RichText::new(tr(
                        lang,
                        "Searching SoundCloud...",
                        "Поиск в SoundCloud...",
                    ))
                    .font(semibold(14.0))
                    .color(TEXT_SECONDARY),
                );
            } else if app.search_submitted {
                ui.label(
                    RichText::new(tr(lang, "No tracks found", "Треки не найдены"))
                        .font(semibold(14.0))
                        .color(TEXT_SECONDARY),
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new(tr(
                        lang,
                        "Try a different track title or artist name",
                        "Попробуйте другое название трека или имя артиста",
                    ))
                    .font(regular(12.0))
                    .color(TEXT_MUTED),
                );
            } else {
                ui.label(
                    RichText::new(tr(lang, "Search SoundCloud", "Поиск в SoundCloud"))
                        .font(semibold(14.0))
                        .color(TEXT_SECONDARY),
                );
                ui.add_space(8.0);
                let hint_copy = if app.user.is_some() {
                    tr(
                        lang,
                        "Type a track, artist, or mix and press Enter",
                        "Введите трек, артиста или микс и нажмите Enter",
                    )
                } else {
                    tr(
                        lang,
                        "Stream public tracks directly, or sign in via Settings for Following, Likes, and Playlists",
                        "Слушайте открытые треки сразу или войдите в Настройках для Подписок, Лайков и Плейлистов",
                    )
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
    let mut download_track: Option<Track> = None;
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
                        is_downloading: app.downloading_track_ids.contains(&track.id),
                        ..TrackRowMeta::default()
                    },
                    lang,
                    pal,
                );
                if act.play {
                    play_idx = Some(idx);
                }
                if act.toggle_like {
                    toggle_like = Some((track.id, !track.liked));
                }
                if act.download {
                    download_track = Some(track.clone());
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
                        tr(lang, "Loading...", "Загрузка...")
                    } else {
                        tr(lang, "Load more", "Загрузить ещё")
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
        app.play_from_list_with_context(list, idx, PlayContext::search());
    }
    if let Some((tid, liked)) = toggle_like {
        app.toggle_like(tid, liked);
    }
    if let Some(track) = download_track {
        app.prompt_download_track(track);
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
    let lang = app.lang();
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
        tr(lang, "Syncing...", "Синхронизация...").to_string()
    } else if !app.feed_items.is_empty() {
        if app.feed_filter == FeedFilter::All {
            count_tracks(lang, app.feed_items.len())
        } else {
            format!(
                "{} {} {}",
                visible_indices.len(),
                tr(lang, "of", "из"),
                app.feed_items.len()
            )
        }
    } else {
        String::new()
    };
    section_header(ui, tr(lang, "Following", "Подписки"), &count_str, pal);

    if app.user.is_none() {
        ui.add_space(48.0);
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new(tr(
                    lang,
                    "Sign in to view your Following feed",
                    "Войдите, чтобы смотреть ленту подписок",
                ))
                .font(semibold(14.0))
                .color(TEXT_SECONDARY),
            );
            ui.add_space(8.0);
            ui.label(
                RichText::new(tr(
                    lang,
                    "Uploads and reposts from artists you follow",
                    "Новые треки и репосты артистов, на которых вы подписаны",
                ))
                .font(regular(12.0))
                .color(TEXT_MUTED),
            );
            ui.add_space(16.0);
            if ui_button(
                ui,
                tr(lang, "Open account settings", "Настройки аккаунта"),
                true,
                false,
                36.0,
                pal,
            )
            .clicked()
            {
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
            let narrow = ui.available_width() < 480.0;
            let sel = match app.feed_filter {
                FeedFilter::All => 0,
                FeedFilter::UploadsOnly => 1,
                FeedFilter::RepostsOnly => 2,
            };
            let filter_labels = [
                tr(lang, "All", "Все"),
                tr(lang, "Uploads", "Загрузки"),
                tr(lang, "Reposts", "Репосты"),
            ];
            let apply_filter = |next: usize, filter: &mut FeedFilter| {
                *filter = match next {
                    1 => FeedFilter::UploadsOnly,
                    2 => FeedFilter::RepostsOnly,
                    _ => FeedFilter::All,
                };
            };

            if narrow {
                if let Some(next) =
                    segmented_option(ui, "following_filter", &filter_labels, sel, pal)
                {
                    apply_filter(next, &mut app.feed_filter);
                }
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                    if ui_button(
                        ui,
                        tr(lang, "Play all", "Слушать всё"),
                        true,
                        false,
                        32.0,
                        pal,
                    )
                    .clicked()
                    {
                        trigger_play_all = true;
                    }
                    let refresh_lbl = if app.feed_loading {
                        tr(lang, "Loading...", "Загрузка...")
                    } else {
                        tr(lang, "Refresh", "Обновить")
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
                    if let Some(next) =
                        segmented_option(ui, "following_filter", &filter_labels, sel, pal)
                    {
                        apply_filter(next, &mut app.feed_filter);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let refresh_lbl = if app.feed_loading {
                            tr(lang, "Loading...", "Загрузка...")
                        } else {
                            tr(lang, "Refresh", "Обновить")
                        };
                        if ui_button(ui, refresh_lbl, false, false, 32.0, pal).clicked()
                            && !app.feed_loading
                        {
                            trigger_refresh = true;
                        }
                        if ui_button(
                            ui,
                            tr(lang, "Play all", "Слушать всё"),
                            true,
                            false,
                            32.0,
                            pal,
                        )
                        .clicked()
                        {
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
        app.play_from_list_with_context(list, 0, PlayContext::following());
    }

    if visible_indices.is_empty() {
        ui.add_space(48.0);
        ui.vertical_centered(|ui| {
            if app.feed_loading {
                ui.label(
                    RichText::new(tr(
                        lang,
                        "Loading Following feed...",
                        "Загрузка ленты подписок...",
                    ))
                    .font(semibold(14.0))
                    .color(TEXT_SECONDARY),
                );
            } else if !app.feed_items.is_empty() {
                let heading = match app.feed_filter {
                    FeedFilter::UploadsOnly => {
                        tr(lang, "No uploads in loaded feed", "В ленте нет загрузок")
                    }
                    FeedFilter::RepostsOnly => {
                        tr(lang, "No reposts in loaded feed", "В ленте нет репостов")
                    }
                    FeedFilter::All => {
                        tr(lang, "Your Following feed is empty", "Лента подписок пуста")
                    }
                };
                ui.label(
                    RichText::new(heading)
                        .font(semibold(14.0))
                        .color(TEXT_SECONDARY),
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new(tr(
                        lang,
                        "Switch filter to All or load more items",
                        "Переключите фильтр на «Все» или загрузите ещё",
                    ))
                    .font(regular(12.0))
                    .color(TEXT_MUTED),
                );
                if app.feed_next_href.is_some() && app.feed_items.len() < MAX_FEED_ITEMS {
                    ui.add_space(12.0);
                    if ui_button(
                        ui,
                        tr(lang, "Load more", "Загрузить ещё"),
                        false,
                        false,
                        32.0,
                        pal,
                    )
                    .clicked()
                    {
                        app.load_following_feed(true);
                    }
                }
            } else {
                ui.label(
                    RichText::new(tr(
                        lang,
                        "Your Following feed is empty",
                        "Лента подписок пуста",
                    ))
                    .font(semibold(14.0))
                    .color(TEXT_SECONDARY),
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new(tr(
                        lang,
                        "Follow artists on SoundCloud to see their uploads and reposts",
                        "Подпишитесь на артистов на SoundCloud, чтобы видеть их треки и репосты",
                    ))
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
    let mut download_track: Option<Track> = None;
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
                    .and_then(|ts| format_relative_age(ts, lang));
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
                        is_downloading: app.downloading_track_ids.contains(&item.track.id),
                    },
                    lang,
                    pal,
                );
                if act.play {
                    play_display_idx = Some(display_idx);
                }
                if act.toggle_like {
                    toggle_like = Some((item.track.id, !item.track.liked));
                }
                if act.download {
                    download_track = Some(item.track.clone());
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
                        tr(lang, "Loading...", "Загрузка...")
                    } else {
                        tr(lang, "Load more", "Загрузить ещё")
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
        app.play_from_list_with_context(list, display_idx, PlayContext::following());
    }
    if let Some((tid, liked)) = toggle_like {
        app.toggle_like(tid, liked);
    }
    if let Some(track) = download_track {
        app.prompt_download_track(track);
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
    let lang = app.lang();
    let count_str = if app.likes_loading {
        tr(lang, "Syncing...", "Синхронизация...").to_string()
    } else if !app.likes.is_empty() {
        count_tracks(lang, app.likes.len())
    } else {
        String::new()
    };
    section_header(ui, tr(lang, "Likes", "Лайки"), &count_str, pal);

    if app.user.is_none() {
        ui.add_space(48.0);
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new(tr(
                    lang,
                    "Sign in to sync your Likes",
                    "Войдите, чтобы синхронизировать лайки",
                ))
                .font(semibold(14.0))
                .color(TEXT_SECONDARY),
            );
            ui.add_space(12.0);
            if ui_button(
                ui,
                tr(lang, "Open account settings", "Настройки аккаунта"),
                true,
                false,
                36.0,
                pal,
            )
            .clicked()
            {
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
                let w = (ui.available_width() - 216.0).max(120.0);
                styled_text_input(
                    ui,
                    "likes_filter_input",
                    &mut app.likes_filter,
                    tr(lang, "Filter likes", "Фильтр лайков"),
                    w,
                    36.0,
                    true,
                    None,
                    false,
                    pal,
                );
                if ui_button(
                    ui,
                    tr(lang, "Play all", "Слушать всё"),
                    true,
                    false,
                    36.0,
                    pal,
                )
                .clicked()
                {
                    trigger_play_all = true;
                }
                if ui_button(
                    ui,
                    tr(lang, "Refresh", "Обновить"),
                    false,
                    false,
                    36.0,
                    pal,
                )
                .clicked()
                {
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
        app.play_from_list_with_context(filtered.clone(), 0, PlayContext::likes());
    }

    if filtered.is_empty() {
        ui.add_space(48.0);
        ui.vertical_centered(|ui| {
            if app.likes_loading {
                ui.label(
                    RichText::new(tr(lang, "Loading likes...", "Загрузка лайков..."))
                        .font(semibold(14.0))
                        .color(TEXT_SECONDARY),
                );
            } else if !filter.is_empty() {
                ui.label(
                    RichText::new(tr(lang, "No matching likes", "Совпадений не найдено"))
                        .font(semibold(14.0))
                        .color(TEXT_SECONDARY),
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new(tr(
                        lang,
                        "Try a different filter query",
                        "Попробуйте другой запрос фильтра",
                    ))
                    .font(regular(12.0))
                    .color(TEXT_MUTED),
                );
            } else {
                ui.label(
                    RichText::new(tr(lang, "No liked tracks yet", "Лайков пока нет"))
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
    let mut download_track: Option<Track> = None;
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
                        is_downloading: app.downloading_track_ids.contains(&track.id),
                        ..TrackRowMeta::default()
                    },
                    lang,
                    pal,
                );
                if act.play {
                    play_idx = Some(idx);
                }
                if act.toggle_like {
                    toggle_like = Some((track.id, !track.liked));
                }
                if act.download {
                    download_track = Some(track.clone());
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
                        tr(lang, "Loading...", "Загрузка...")
                    } else {
                        tr(lang, "Load more", "Загрузить ещё")
                    };
                    if ui_button(ui, lbl, false, false, 32.0, pal).clicked() && !app.likes_loading {
                        load_more = true;
                    }
                });
                ui.add_space(20.0);
            }
        });

    if let Some(idx) = play_idx {
        app.play_from_list_with_context(filtered, idx, PlayContext::likes());
    }
    if let Some((tid, liked)) = toggle_like {
        app.toggle_like(tid, liked);
    }
    if let Some(track) = download_track {
        app.prompt_download_track(track);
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
    let lang = app.lang();
    if let Some(pl_id) = app.selected_playlist_id {
        if let Some(pl) = app.find_playlist(pl_id).cloned() {
            let count_str = count_tracks(lang, pl.tracks.len().max(pl.track_count));
            section_header(ui, &pl.title, &count_str, pal);

            let can_edit_meta = app.is_owned_cloud_playlist(&pl);
            let pl_share_url = pl.share_url();

            let mut go_back = false;
            let mut play_all = false;
            let mut copy_pl_url: Option<String> = None;
            let mut commit_rename = false;
            let mut confirm_delete = false;
            let mut open_creator: Option<u64> = None;
            let mut remove_saved_pl = false;
            let remove_saved_busy = app.is_playlist_like_busy(pl.id);

            egui::Frame::NONE
                .fill(pal.bg_inner_header)
                .inner_margin(egui::Margin::symmetric(20, 12))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                        if back_button(ui, ctx, lang, pal) {
                            go_back = true;
                        }

                        if !pl.tracks.is_empty()
                            && ui_button(
                                ui,
                                tr(lang, "Play all", "Слушать всё"),
                                true,
                                false,
                                32.0,
                                pal,
                            )
                            .clicked()
                        {
                            play_all = true;
                        }

                        if let Some(ref url) = pl_share_url {
                            if ghost_icon_btn(
                                ui,
                                vec2(32.0, 32.0),
                                false,
                                false,
                                tr(lang, "Copy playlist link", "Скопировать ссылку плейлиста"),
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
                                && ui_button(
                                    ui,
                                    tr(lang, "Rename", "Переименовать"),
                                    false,
                                    false,
                                    32.0,
                                    pal,
                                )
                                .clicked()
                            {
                                app.rename_playlist_open = true;
                                app.rename_playlist_name = pl.title.clone();
                                app.delete_playlist_confirm = false;
                            }
                            if app.delete_playlist_confirm {
                                if ui_button(
                                    ui,
                                    tr(lang, "Confirm delete", "Подтвердить удаление"),
                                    false,
                                    true,
                                    32.0,
                                    pal,
                                )
                                .clicked()
                                {
                                    confirm_delete = true;
                                }
                                if ui_button(
                                    ui,
                                    tr(lang, "Cancel", "Отмена"),
                                    false,
                                    false,
                                    32.0,
                                    pal,
                                )
                                .clicked()
                                {
                                    app.delete_playlist_confirm = false;
                                }
                            } else if ui_button(
                                ui,
                                tr(lang, "Delete", "Удалить"),
                                false,
                                false,
                                32.0,
                                pal,
                            )
                            .clicked()
                            {
                                app.delete_playlist_confirm = true;
                                app.rename_playlist_open = false;
                            }
                        } else {
                            if app.user.is_some() {
                                let lbl = if remove_saved_busy {
                                    tr(lang, "Removing...", "Удаление...")
                                } else {
                                    tr(lang, "Remove from playlists", "Убрать из плейлистов")
                                };
                                if ui_button(ui, lbl, false, false, 32.0, pal).clicked()
                                    && !remove_saved_busy
                                {
                                    remove_saved_pl = true;
                                }
                            }
                            if let Some(cid) = pl.creator_id {
                                let lbl = format!("{} {}", tr(lang, "by", "от"), pl.creator);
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
                                    RichText::new(format!(
                                        "{} {}",
                                        tr(lang, "by", "от"),
                                        pl.creator
                                    ))
                                    .font(regular(12.0))
                                    .color(TEXT_SECONDARY),
                                );
                            }
                        }
                    });

                    if can_edit_meta && app.rename_playlist_open {
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            let w = (ui.available_width() - 196.0).clamp(140.0, 320.0);
                            let resp = styled_text_input(
                                ui,
                                "rename_playlist_input",
                                &mut app.rename_playlist_name,
                                tr(lang, "Playlist name", "Название плейлиста"),
                                w,
                                32.0,
                                false,
                                None,
                                false,
                                pal,
                            );
                            let enter =
                                resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            if ui_button(
                                ui,
                                tr(lang, "Save", "Сохранить"),
                                true,
                                false,
                                32.0,
                                pal,
                            )
                            .clicked()
                                || enter
                            {
                                commit_rename = true;
                            }
                            if ui_button(
                                ui,
                                tr(lang, "Cancel", "Отмена"),
                                false,
                                false,
                                32.0,
                                pal,
                            )
                            .clicked()
                            {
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
            if remove_saved_pl {
                app.toggle_playlist_saved(pl.clone());
                return;
            }
            if commit_rename {
                let new_title = app.rename_playlist_name.clone();
                app.rename_playlist(pl.id, &new_title);
                app.rename_playlist_open = false;
            }
            if play_all && !pl.tracks.is_empty() {
                app.play_from_list_with_context(pl.tracks.clone(), 0, PlayContext::playlist(pl.id));
            }

            if pl.tracks.is_empty() {
                ui.add_space(40.0);
                ui.vertical_centered(|ui| {
                    if app.playlist_tracks_loading {
                        ui.label(
                            RichText::new(tr(lang, "Loading tracks...", "Загрузка треков..."))
                                .font(regular(12.0))
                                .color(TEXT_MUTED),
                        );
                    } else if can_edit_meta {
                        ui.label(
                            RichText::new(tr(lang, "This playlist is empty", "Плейлист пуст"))
                                .font(semibold(14.0))
                                .color(TEXT_SECONDARY),
                        );
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(tr(
                                lang,
                                "Use the playlist icon on any track in For you, Search, Following, Likes, or Queue",
                                "Нажмите иконку плейлиста на любом треке в разделах Для вас, Поиск, Подписки, Лайки или Очередь",
                            ))
                            .font(regular(12.0))
                            .color(TEXT_MUTED),
                        );
                        ui.add_space(16.0);
                        if ui_button(
                            ui,
                            tr(lang, "Go to Search", "Перейти к поиску"),
                            true,
                            false,
                            32.0,
                            pal,
                        )
                        .clicked()
                        {
                            app.nav_tab = crate::models::NavTab::Search;
                            app.focus_search_next_frame = true;
                        }
                    } else {
                        ui.label(
                            RichText::new(tr(
                                lang,
                                "No tracks in this playlist",
                                "В этом плейлисте нет треков",
                            ))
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
            let mut download_track: Option<Track> = None;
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
                                is_downloading: app.downloading_track_ids.contains(&track.id),
                                ..TrackRowMeta::default()
                            },
                            lang,
                            pal,
                        );
                        if act.play {
                            play_idx = Some(idx);
                        }
                        if act.toggle_like {
                            toggle_like = Some((track.id, !track.liked));
                        }
                        if act.download {
                            download_track = Some(track.clone());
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
                app.play_from_list_with_context(pl.tracks, idx, PlayContext::playlist(pl.id));
            }
            if let Some((tid, liked)) = toggle_like {
                app.toggle_like(tid, liked);
            }
            if let Some(track) = download_track {
                app.prompt_download_track(track);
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

    let total_count = app.playlists.len();
    let count_str = if app.playlists_loading && total_count == 0 {
        tr(lang, "Loading...", "Загрузка...").to_string()
    } else if total_count > 0 {
        count_playlists(lang, total_count)
    } else {
        String::new()
    };
    section_header(ui, tr(lang, "Playlists", "Плейлисты"), &count_str, pal);

    // Top toolbar: Cloud playlist creator + Refresh.
    let mut create_name: Option<String> = None;
    let mut trigger_refresh = false;
    egui::Frame::NONE
        .fill(pal.bg_inner_header)
        .inner_margin(egui::Margin::symmetric(20, 12))
        .show(ui, |ui| {
            if app.new_playlist_open {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                    let w = (ui.available_width() - 340.0).clamp(160.0, 320.0);
                    let resp = styled_text_input(
                        ui,
                        "new_playlist_input",
                        &mut app.new_playlist_name,
                        tr(lang, "New SoundCloud playlist", "Новый плейлист SoundCloud"),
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
                        &[
                            tr(lang, "Private", "Приватный"),
                            tr(lang, "Public", "Публичный"),
                        ],
                        usize::from(app.new_playlist_public),
                        pal,
                    ) {
                        app.new_playlist_public = vis == 1;
                    }
                    let enter =
                        resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let create_lbl = if app.playlist_exporting {
                        tr(lang, "Creating...", "Создание...")
                    } else {
                        tr(lang, "Create", "Создать")
                    };
                    if (ui_button(ui, create_lbl, true, false, 32.0, pal).clicked() || enter)
                        && !app.playlist_exporting
                    {
                        create_name = Some(app.new_playlist_name.clone());
                    }
                    if ui_button(ui, tr(lang, "Cancel", "Отмена"), false, false, 32.0, pal)
                        .clicked()
                    {
                        app.new_playlist_open = false;
                        app.new_playlist_name.clear();
                    }
                });
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                    if app.user.is_some() {
                        if ui_button(
                            ui,
                            tr(lang, "New playlist", "Новый плейлист"),
                            true,
                            false,
                            32.0,
                            pal,
                        )
                        .clicked()
                        {
                            app.new_playlist_open = true;
                            app.new_playlist_name.clear();
                            app.new_playlist_public = false;
                        }
                        let ref_lbl = if app.playlists_loading {
                            tr(lang, "Loading...", "Загрузка...")
                        } else {
                            tr(lang, "Refresh", "Обновить")
                        };
                        if ui_button(ui, ref_lbl, false, false, 32.0, pal).clicked()
                            && !app.playlists_loading
                        {
                            trigger_refresh = true;
                        }
                    } else if ui_button(
                        ui,
                        tr(lang, "Sign in to sync", "Войти для синхронизации"),
                        true,
                        false,
                        32.0,
                        pal,
                    )
                    .clicked()
                    {
                        app.nav_tab = crate::models::NavTab::Settings;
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

    let visible_playlists = app.playlists.clone();

    if visible_playlists.is_empty() {
        ui.add_space(48.0);
        ui.vertical_centered(|ui| {
            let msg = if app.playlists_loading {
                tr(lang, "Loading playlists...", "Загрузка плейлистов...")
            } else if app.user.is_none() {
                tr(
                    lang,
                    "Sign in to sync your SoundCloud playlists",
                    "Войдите для синхронизации плейлистов SoundCloud",
                )
            } else {
                tr(
                    lang,
                    "No SoundCloud playlists yet",
                    "Плейлистов SoundCloud пока нет",
                )
            };
            ui.label(RichText::new(msg).font(semibold(14.0)).color(TEXT_SECONDARY));
            if !app.playlists_loading {
                ui.add_space(8.0);
                let hint = if app.user.is_none() {
                    tr(
                        lang,
                        "Connect your SoundCloud account in Settings to create and manage cloud playlists",
                        "Подключите аккаунт SoundCloud в Настройках, чтобы создавать и редактировать плейлисты",
                    )
                } else {
                    tr(
                        lang,
                        "Create a SoundCloud playlist above or add tracks from any list",
                        "Создайте плейлист выше или добавьте треки из любого списка",
                    )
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
                                        count_tracks(lang, pl.track_count.max(pl.tracks.len()));
                                    let meta = if pl.is_album {
                                        format!("{} · {count_lbl}", tr(lang, "Album", "Альбом"))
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
    let lang = app.lang();
    let count_str = if !app.queue.is_empty() {
        count_tracks(lang, app.queue.len())
    } else {
        String::new()
    };
    section_header(ui, tr(lang, "Queue", "Очередь"), &count_str, pal);

    if app.queue.is_empty() {
        ui.add_space(48.0);
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new(tr(lang, "Queue is empty", "Очередь пуста"))
                    .font(semibold(14.0))
                    .color(TEXT_SECONDARY),
            );
            ui.add_space(8.0);
            ui.label(
                RichText::new(tr(
                    lang,
                    "Play or add tracks from Search, Following, Likes, or Playlists",
                    "Включите или добавьте треки из Поиска, Подписок, Лайков или Плейлистов",
                ))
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
                    let w = (ui.available_width() - 196.0).clamp(140.0, 320.0);
                    let resp = styled_text_input(
                        ui,
                        "queue_save_pl_input",
                        &mut app.queue_save_name,
                        tr(lang, "Playlist name", "Название плейлиста"),
                        w,
                        32.0,
                        false,
                        None,
                        false,
                        pal,
                    );
                    let enter =
                        resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if ui_button(
                        ui,
                        tr(lang, "Save", "Сохранить"),
                        true,
                        false,
                        32.0,
                        pal,
                    )
                    .clicked()
                        || enter
                    {
                        save_queue_name = Some(app.queue_save_name.clone());
                    }
                    if ui_button(ui, tr(lang, "Cancel", "Отмена"), false, false, 32.0, pal)
                        .clicked()
                    {
                        app.queue_save_open = false;
                    }
                });
            } else {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if app.user.is_some()
                        && ui_button(
                            ui,
                            tr(lang, "Save as playlist", "Сохранить как плейлист"),
                            true,
                            false,
                            32.0,
                            pal,
                        )
                        .clicked()
                    {
                        app.queue_save_open = true;
                        app.queue_save_name = format!(
                            "{} ({})",
                            tr(lang, "Queue", "Очередь"),
                            app.queue.len()
                        );
                    }
                    if ui_button(
                        ui,
                        tr(lang, "Clear queue", "Очистить очередь"),
                        false,
                        false,
                        32.0,
                        pal,
                    )
                    .clicked()
                    {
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
    let mut download_track: Option<Track> = None;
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
                        is_downloading: app.downloading_track_ids.contains(&track.id),
                        ..TrackRowMeta::default()
                    },
                    lang,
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
                if act.download {
                    download_track = Some(track.clone());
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
    if let Some(track) = download_track {
        app.prompt_download_track(track);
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
    let lang = app.lang();
    section_header(ui, tr(lang, "Settings", "Настройки"), &format!("v{APP_VERSION}"), pal);

    let panel_w = ui.available_width();
    let content_w = (panel_w - 48.0).clamp(320.0, 680.0);
    let on_off = [tr(lang, "Off", "Выкл"), tr(lang, "On", "Вкл")];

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
                    settings_section_label(ui, tr(lang, "Appearance", "Внешний вид"), true);
                    settings_card(ui, content_w, pal, |ui| {
                        setting_row(
                            ui,
                            tr(lang, "Language", "Язык"),
                            Some(tr(
                                lang,
                                "Interface language (applies immediately)",
                                "Язык интерфейса (применяется сразу)",
                            )),
                            180.0,
                            |ui| {
                                let sel = match app.cfg.language {
                                    Language::En => 0,
                                    Language::Ru => 1,
                                };
                                if let Some(next) = segmented_option(
                                    ui,
                                    "settings_language",
                                    &["English", "Русский"],
                                    sel,
                                    pal,
                                ) {
                                    app.set_language(if next == 1 {
                                        Language::Ru
                                    } else {
                                        Language::En
                                    });
                                }
                            },
                        );

                        card_divider(ui, pal);

                        let sub = match app.cfg.theme_mode {
                            ThemeMode::CoverArt => tr(
                                lang,
                                "Adaptive tint from active track cover",
                                "Адаптивный оттенок от обложки трека",
                            ),
                            ThemeMode::Mono => tr(
                                lang,
                                "Neutral graphite with white accent",
                                "Нейтральный графит с белым акцентом",
                            ),
                        };
                        setting_row(
                            ui,
                            tr(lang, "Color theme", "Цветовая тема"),
                            Some(sub),
                            184.0,
                            |ui| {
                                let sel = match app.cfg.theme_mode {
                                    ThemeMode::CoverArt => 0,
                                    ThemeMode::Mono => 1,
                                };
                                if let Some(next) = segmented_option(
                                    ui,
                                    "settings_theme_mode",
                                    &[
                                        tr(lang, "Cover art", "Обложка"),
                                        tr(lang, "Mono", "Моно"),
                                    ],
                                    sel,
                                    pal,
                                ) {
                                    app.cfg.theme_mode = match next {
                                        0 => ThemeMode::CoverArt,
                                        _ => ThemeMode::Mono,
                                    };
                                    app.save_config();
                                }
                            },
                        );

                        card_divider(ui, pal);

                        let win_pct = (app.cfg.window_opacity * 100.0).round() as u32;
                        setting_row(
                            ui,
                            tr(lang, "Window opacity", "Прозрачность окна"),
                            Some(tr(
                                lang,
                                "Background translucency — text and artwork stay opaque",
                                "Прозрачный фон — текст и обложки остаются чёткими",
                            )),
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
                            tr(
                                lang,
                                "Plain transparent background without blur",
                                "Обычная прозрачность фона без размытия",
                            )
                        } else if app.cfg.window_opacity >= 0.995 {
                            tr(
                                lang,
                                "Blurs background once window opacity is below 100%",
                                "Размытие включится, когда прозрачность ниже 100%",
                            )
                        } else if os_blur_disabled {
                            tr(
                                lang,
                                "Windows Transparency effects are off — plain transparency",
                                "Эффекты прозрачности Windows выключены — обычная прозрачность",
                            )
                        } else {
                            tr(
                                lang,
                                "Frosted-glass acrylic blur active behind window",
                                "Размытие фона Acrylic активно за окном",
                            )
                        };
                        setting_row(
                            ui,
                            tr(lang, "Backdrop blur", "Размытие фона"),
                            Some(blur_sub),
                            132.0,
                            |ui| {
                                let sel = usize::from(app.cfg.backdrop_blur);
                                if let Some(next) = segmented_option(
                                    ui,
                                    "settings_backdrop_blur",
                                    &on_off,
                                    sel,
                                    pal,
                                ) {
                                    app.set_backdrop_blur(next == 1);
                                }
                            },
                        );

                        if os_blur_disabled {
                            egui::Frame::NONE
                                .inner_margin(egui::Margin {
                                    left: 16,
                                    right: 16,
                                    top: 0,
                                    bottom: 12,
                                })
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(
                                        RichText::new(tr(
                                            lang,
                                            "Enable Transparency effects in Windows Settings → Personalization → Colors for frosted blur.",
                                            "Включите «Эффекты прозрачности» в Параметрах Windows → Персонализация → Цвета для работы размытия.",
                                        ))
                                        .font(regular(11.0))
                                        .color(PREVIEW_AMBER),
                                    );
                                });
                        }
                    });

                    // ── Account ────────────────────────────────────────────────
                    settings_section_label(ui, tr(lang, "Account", "Аккаунт"), false);
                    settings_card(ui, content_w, pal, |ui| {
                        if let Some(user) = app.user.clone() {
                            let session_sub = if app.has_oauth_session() && !app.has_direct_token() {
                                tr(
                                    lang,
                                    "OAuth 2.1 gateway · 90-day auto-refreshing session · DPAPI sealed",
                                    "OAuth 2.1 шлюз · сессия на 90 дней с автообновлением · DPAPI",
                                )
                            } else {
                                tr(
                                    lang,
                                    "Browser cookie · sealed locally with Windows DPAPI",
                                    "Cookie браузера · защищено локально через Windows DPAPI",
                                )
                            };
                            setting_row(
                                ui,
                                &user.username,
                                Some(session_sub),
                                156.0,
                                |ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    if ui_button(
                                        ui,
                                        tr(lang, "Sign out", "Выйти"),
                                        false,
                                        false,
                                        32.0,
                                        pal,
                                    )
                                    .clicked()
                                    {
                                        app.sign_out();
                                    }
                                    if user.is_go_plus {
                                        mono_tag(ui, "Go+", HQ_GREEN, pal);
                                    }
                                },
                            );

                            if app.has_oauth_session() && !app.has_direct_token() {
                                ui.painter().hline(
                                    ui.available_rect_before_wrap().x_range(),
                                    ui.cursor().top(),
                                    Stroke::new(1.0_f32, pal.border_subtle),
                                );
                                egui::Frame::NONE
                                    .inner_margin(egui::Margin::same(16))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(tr(
                                                    lang,
                                                    "Web Discover Boost (optional)",
                                                    "Web Discover Boost (опционально)",
                                                ))
                                                .font(semibold(12.0))
                                                .color(TEXT_PRIMARY),
                                            );
                                            if app.has_web_discover_boost() {
                                                mono_tag(
                                                    ui,
                                                    tr(lang, "Active", "Активен"),
                                                    HQ_GREEN,
                                                    pal,
                                                );
                                            }
                                        });
                                        ui.add_space(4.0);
                                        ui.label(
                                            RichText::new(tr(
                                                lang,
                                                "Optional SoundCloud web cookie for exact Get back to it contexts & web play telemetry. If it expires, it clears automatically without signing you out.",
                                                "Опциональная cookie SoundCloud для точной полки «Вернуться» и веб-телеметрии. Если токен истечёт, он очистится сам без выхода из OAuth-сессии.",
                                            ))
                                            .font(regular(11.0))
                                            .color(TEXT_MUTED),
                                        );
                                        ui.add_space(10.0);
                                        if app.has_web_discover_boost() {
                                            if ui_button(
                                                ui,
                                                tr(lang, "Remove boost token", "Удалить boost-токен"),
                                                false,
                                                false,
                                                30.0,
                                                pal,
                                            )
                                            .clicked()
                                            {
                                                app.clear_web_discover_boost();
                                            }
                                        } else {
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 8.0;
                                                let w = (ui.available_width() - 104.0).max(120.0);
                                                let resp = styled_text_input(
                                                    ui,
                                                    "web_discover_boost_input",
                                                    &mut app.web_discover_input,
                                                    tr(
                                                        lang,
                                                        "oauth_token or Cookie header",
                                                        "oauth_token или Cookie",
                                                    ),
                                                    w,
                                                    30.0,
                                                    false,
                                                    None,
                                                    true,
                                                    pal,
                                                );
                                                let enter = resp.lost_focus()
                                                    && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                                let btn_lbl = if app.web_discover_verifying {
                                                    tr(lang, "Checking...", "Проверка...")
                                                } else {
                                                    tr(lang, "Enable", "Подключить")
                                                };
                                                if (ui_button(ui, btn_lbl, false, false, 30.0, pal)
                                                    .clicked()
                                                    || enter)
                                                    && !app.web_discover_verifying
                                                {
                                                    app.submit_web_discover_boost();
                                                }
                                            });
                                        }
                                    });
                            }
                        } else if app.auth_verifying {
                            egui::Frame::NONE
                                .inner_margin(egui::Margin::same(16))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(
                                        RichText::new(tr(
                                            lang,
                                            "Verifying SoundCloud session...",
                                            "Проверка сессии SoundCloud...",
                                        ))
                                        .font(regular(12.0))
                                        .color(TEXT_SECONDARY),
                                    );
                                });
                        } else {
                            egui::Frame::NONE
                                .inner_margin(egui::Margin::same(16))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(
                                        RichText::new(tr(
                                            lang,
                                            "Sign in with SoundCloud (OAuth 2.1)",
                                            "Войти через SoundCloud (OAuth 2.1)",
                                        ))
                                        .font(semibold(13.0))
                                        .color(TEXT_PRIMARY),
                                    );
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new(tr(
                                            lang,
                                            "Recommended: 90-day session with automatic refresh token rotation via motlysuana.org (or self-hosted gateway). Syncs personal mixes, history, Likes, Following, Playlists, and Go+.",
                                            "Рекомендуется: сессия на 90 дней с автоматическим обновлением refresh-токена через motlysuana.org (или свой шлюз). Синхронизирует миксы, историю, лайки, подписки, плейлисты и Go+.",
                                        ))
                                        .font(regular(12.0))
                                        .color(TEXT_SECONDARY),
                                    );
                                    ui.add_space(12.0);
                                    if app.oauth_in_progress {
                                        ui.label(
                                            RichText::new(tr(
                                                lang,
                                                "Waiting for approval in your browser...",
                                                "Ожидаем подтверждения входа в браузере...",
                                            ))
                                            .font(semibold(12.0))
                                            .color(pal.accent),
                                        );
                                        ui.add_space(8.0);
                                        ui.horizontal_wrapped(|ui| {
                                            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                                            if let Some(ref url) = app.oauth_pending_url.clone() {
                                                if ui_button(
                                                    ui,
                                                    tr(lang, "Open link again", "Открыть снова"),
                                                    false,
                                                    false,
                                                    32.0,
                                                    pal,
                                                )
                                                .clicked()
                                                {
                                                    let _ = webbrowser::open(url);
                                                }
                                                if ui_button(
                                                    ui,
                                                    tr(lang, "Copy link", "Скопировать ссылку"),
                                                    false,
                                                    false,
                                                    32.0,
                                                    pal,
                                                )
                                                .clicked()
                                                {
                                                    app.copy_link(ui.ctx(), url);
                                                }
                                            }
                                            if ui_button(
                                                ui,
                                                tr(lang, "Cancel", "Отмена"),
                                                false,
                                                false,
                                                32.0,
                                                pal,
                                            )
                                            .clicked()
                                            {
                                                app.cancel_browser_oauth_login();
                                            }
                                        });
                                    } else {
                                        ui.horizontal_wrapped(|ui| {
                                            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                                            if ui_button(
                                                ui,
                                                tr(
                                                    lang,
                                                    "Sign in with SoundCloud",
                                                    "Войти через SoundCloud",
                                                ),
                                                true,
                                                false,
                                                32.0,
                                                pal,
                                            )
                                            .clicked()
                                            {
                                                app.start_browser_oauth_login();
                                            }
                                            if app.has_any_saved_auth()
                                                && ui_button(
                                                    ui,
                                                    tr(
                                                        lang,
                                                        "Retry saved session",
                                                        "Повторить сохранённый вход",
                                                    ),
                                                    false,
                                                    false,
                                                    32.0,
                                                    pal,
                                                )
                                                .clicked()
                                            {
                                                app.verify_session();
                                            }
                                        });
                                    }

                                    ui.add_space(16.0);
                                    ui.painter().hline(
                                        ui.available_rect_before_wrap().x_range(),
                                        ui.cursor().top(),
                                        Stroke::new(1.0_f32, pal.border_subtle),
                                    );
                                    ui.add_space(12.0);
                                    ui.label(
                                        RichText::new(tr(
                                            lang,
                                            "Or sign in directly with browser cookie (oauth_token)",
                                            "Или войдите напрямую через cookie браузера (oauth_token)",
                                        ))
                                        .font(semibold(12.0))
                                        .color(TEXT_SECONDARY),
                                    );
                                    ui.add_space(8.0);
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 8.0;
                                        let w = (ui.available_width() - 96.0).max(120.0);
                                        let resp = styled_text_input(
                                            ui,
                                            "manual_token_input",
                                            &mut app.token_input,
                                            tr(lang, "oauth_token or Cookie header", "oauth_token или Cookie"),
                                            w,
                                            32.0,
                                            false,
                                            None,
                                            true,
                                            pal,
                                        );
                                        let enter = resp.lost_focus()
                                            && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                        if ui_button(
                                            ui,
                                            tr(lang, "Sign in", "Войти"),
                                            false,
                                            false,
                                            32.0,
                                            pal,
                                        )
                                        .clicked()
                                            || enter
                                        {
                                            app.submit_manual_token();
                                        }
                                    });
                                    ui.add_space(10.0);
                                    if ui_button(
                                        ui,
                                        tr(
                                            lang,
                                            "How to get oauth_token (GitHub guide)",
                                            "Как получить oauth_token (гайд на GitHub)",
                                        ),
                                        false,
                                        false,
                                        30.0,
                                        pal,
                                    )
                                    .on_hover_text(tr(
                                        lang,
                                        "Step-by-step illustrated guide for Chrome, Edge, Brave, Opera, Firefox, Zen, and Safari",
                                        "Пошаговый гайд с картинками для Chrome, Edge, Brave, Opera, Firefox, Zen и Safari",
                                    ))
                                    .clicked()
                                    {
                                        let _ = webbrowser::open(oauth_guide_url(lang));
                                    }
                                });
                        }
                    });

                    // ── Audio ──────────────────────────────────────────────────
                    settings_section_label(ui, tr(lang, "Audio", "Аудио"), false);
                    settings_card(ui, content_w, pal, |ui| {
                        let sys_default_lbl = tr(lang, "System default", "По умолчанию");
                        let current_dev = app
                            .cfg
                            .output_device
                            .clone()
                            .unwrap_or_else(|| sys_default_lbl.to_string());
                        let combo_w = (content_w - 300.0).clamp(140.0, 224.0);
                        setting_row(
                            ui,
                            tr(lang, "Output device", "Устройство вывода"),
                            None,
                            combo_w + 104.0,
                            |ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                if ui_button(
                                    ui,
                                    tr(lang, "Rescan", "Обновить"),
                                    false,
                                    false,
                                    32.0,
                                    pal,
                                )
                                .clicked()
                                {
                                    app.refresh_audio_devices();
                                }
                                ui.scope(|ui| {
                                    ui.spacing_mut().interact_size.y = 32.0;
                                    ui.spacing_mut().button_padding = vec2(10.0, 7.0);
                                    egui::ComboBox::from_id_salt("output_device_combo")
                                        .width(combo_w)
                                        .height(220.0)
                                        .selected_text(
                                            RichText::new(&current_dev).font(regular(12.0)),
                                        )
                                        .show_ui(ui, |ui| {
                                            if ui
                                                .selectable_label(
                                                    app.cfg.output_device.is_none(),
                                                    sys_default_lbl,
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
                            },
                        );

                        card_divider(ui, pal);

                        setting_row(
                            ui,
                            tr(lang, "Prefer HQ streams", "Предпочитать HQ-потоки"),
                            Some(tr(
                                lang,
                                "AAC 256k / 160k when available",
                                "AAC 256k / 160k при наличии",
                            )),
                            132.0,
                            |ui| {
                                let sel = usize::from(app.cfg.prefer_hq);
                                if let Some(next) = segmented_option(
                                    ui,
                                    "settings_prefer_hq",
                                    &on_off,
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
                        let mb_unit = tr(lang, "MB", "МБ");
                        let files_lbl = count_files(lang, files);
                        let cache_sub = if limit_mb > 0 {
                            let limit_lbl = format_limit_label(lang, limit_mb);
                            format!("{mb:.1} {mb_unit} / {limit_lbl} · {files_lbl}")
                        } else {
                            format!(
                                "{mb:.1} {mb_unit} · {files_lbl} · {}",
                                tr(lang, "Unlimited", "Без лимита")
                            )
                        };
                        setting_row(
                            ui,
                            tr(lang, "Audio disk cache", "Дисковый кэш аудио"),
                            Some(&cache_sub),
                            148.0,
                            |ui| {
                                if ui_button(
                                    ui,
                                    tr(lang, "Clear cache", "Очистить кэш"),
                                    false,
                                    false,
                                    32.0,
                                    pal,
                                )
                                .clicked()
                                {
                                    app.clear_audio_cache();
                                }
                            },
                        );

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
                                    RichText::new(tr(
                                        lang,
                                        "Max cache size",
                                        "Максимальный размер кэша",
                                    ))
                                    .font(regular(13.0))
                                    .color(TEXT_PRIMARY),
                                );
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new(tr(
                                        lang,
                                        "Automatically clears oldest cached tracks once exceeded",
                                        "Автоматически удаляет старые треки при превышении лимита",
                                    ))
                                    .font(regular(11.0))
                                    .color(TEXT_MUTED),
                                );
                                ui.add_space(12.0);
                                let preset_labels = match lang {
                                    Language::En => {
                                        ["50 MB", "100 MB", "250 MB", "500 MB", "1 GB", "Off"]
                                    }
                                    Language::Ru => {
                                        ["50 МБ", "100 МБ", "250 МБ", "500 МБ", "1 ГБ", "Выкл"]
                                    }
                                };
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

                        card_divider(ui, pal);

                        let dl_dir = crate::download::resolve_download_dir(&app.cfg);
                        let dl_dir_str = dl_dir.to_string_lossy().into_owned();
                        setting_row(
                            ui,
                            tr(lang, "Track downloads", "Скачивание треков"),
                            Some(&dl_dir_str),
                            148.0,
                            |ui| {
                                if ui_button(
                                    ui,
                                    tr(lang, "Open folder", "Открыть папку"),
                                    false,
                                    false,
                                    32.0,
                                    pal,
                                )
                                .clicked()
                                {
                                    app.open_download_folder();
                                }
                            },
                        );
                    });

                    // ── Equalizer ──────────────────────────────────────────────
                    settings_section_label(ui, tr(lang, "Equalizer", "Эквалайзер"), false);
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
                                    lang,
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
                    settings_section_label(ui, tr(lang, "Window", "Окно"), false);
                    settings_card(ui, content_w, pal, |ui| {
                        setting_row(
                            ui,
                            tr(
                                lang,
                                "Minimize to tray on close",
                                "Сворачивать в трей при закрытии",
                            ),
                            Some(tr(
                                lang,
                                "Releases GPU textures and trims RAM in background",
                                "Освобождает GPU-текстуры и снижает RAM в фоне",
                            )),
                            132.0,
                            |ui| {
                                let sel = usize::from(app.cfg.close_to_tray);
                                if let Some(next) = segmented_option(
                                    ui,
                                    "settings_close_to_tray",
                                    &on_off,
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
                                        RichText::new(tr(lang, "Play", "Пауза"))
                                            .font(regular(11.0))
                                            .color(TEXT_MUTED),
                                    );
                                    ui.add_space(8.0);
                                    keycap(ui, "Ctrl+F", pal);
                                    ui.label(
                                        RichText::new(tr(lang, "Search", "Поиск"))
                                            .font(regular(11.0))
                                            .color(TEXT_MUTED),
                                    );
                                    ui.add_space(8.0);
                                    keycap(ui, "Ctrl+L", pal);
                                    ui.label(
                                        RichText::new(tr(lang, "Lyrics", "Текст"))
                                            .font(regular(11.0))
                                            .color(TEXT_MUTED),
                                    );
                                    ui.add_space(8.0);
                                    keycap(ui, "Ctrl+E", pal);
                                    ui.label(
                                        RichText::new(tr(lang, "Equalizer", "Эквалайзер"))
                                            .font(regular(11.0))
                                            .color(TEXT_MUTED),
                                    );
                                    ui.add_space(8.0);
                                    keycap(ui, "Ctrl+Left/Right", pal);
                                    ui.label(
                                        RichText::new(tr(lang, "Track", "Трек"))
                                            .font(regular(11.0))
                                            .color(TEXT_MUTED),
                                    );
                                });
                            });
                    });

                    // ── Updates ────────────────────────────────────────────────
                    settings_section_label(ui, tr(lang, "Updates", "Обновления"), false);
                    settings_card(ui, content_w, pal, |ui| {
                        let checking = matches!(app.update_status, UpdateStatus::Checking);
                        let subtitle = match &app.update_status {
                            UpdateStatus::Idle => format!(
                                "{}: v{APP_VERSION}",
                                tr(lang, "Current version", "Текущая версия")
                            ),
                            UpdateStatus::Checking => format!(
                                "v{APP_VERSION} · {}",
                                tr(
                                    lang,
                                    "Checking GitHub releases...",
                                    "Проверка релизов на GitHub..."
                                )
                            ),
                            UpdateStatus::UpToDate { latest } => format!(
                                "v{APP_VERSION} · {} ({latest})",
                                tr(lang, "Up to date", "Актуальная версия")
                            ),
                            UpdateStatus::UpdateAvailable { latest, .. } => match lang {
                                Language::En => {
                                    format!("v{APP_VERSION} · New version {latest} available")
                                }
                                Language::Ru => {
                                    format!("v{APP_VERSION} · Доступна новая версия {latest}")
                                }
                            },
                            UpdateStatus::NoReleasesYet => format!(
                                "v{APP_VERSION} · {}",
                                tr(
                                    lang,
                                    "No public releases published yet",
                                    "Публичных релизов пока нет"
                                )
                            ),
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
                            tr(lang, "RustCloud updates", "Обновления RustCloud"),
                            Some(&subtitle),
                            176.0,
                            |ui| {
                                let lbl = if checking {
                                    tr(lang, "Checking...", "Проверка...")
                                } else {
                                    tr(lang, "Check for updates", "Проверить обновления")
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
                                            &format!(
                                                "{} {latest}",
                                                tr(lang, "Download", "Скачать")
                                            ),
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
                                                tr(lang, "Release notes", "Список изменений"),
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
