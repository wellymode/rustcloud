//! Collapsible Lyrics panel with calm reading typography, synced LRC highlight,
//! signature 2px active bar, and click-to-seek.

use egui::{pos2, vec2, Align, Color32, Layout, Rect, RichText, ScrollArea, Sense, Stroke, Ui};

use crate::config::Language;
use crate::i18n::tr;
use crate::models::{LyricsState, Track};
use crate::ui::icons;
use crate::ui::theme::{
    mono, regular, semibold, Palette, ERROR_RED, HQ_GREEN, RADIUS_CTRL, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY, ZERO_RADIUS,
};
use crate::ui::widgets::{ghost_icon_btn, mono_tag, styled_text_input, ui_button};

pub struct LyricsPanelOutput {
    pub close_panel: bool,
    pub seek_to_secs: Option<f64>,
    pub manual_search: Option<(String, String)>,
}

#[allow(clippy::too_many_arguments)]
pub fn show_lyrics_panel(
    ui: &mut Ui,
    current_track: Option<&Track>,
    position_secs: f64,
    state: &LyricsState,
    edit_open: &mut bool,
    manual_artist: &mut String,
    manual_title: &mut String,
    last_scrolled_line: &mut Option<usize>,
    lang: Language,
    pal: &Palette,
) -> LyricsPanelOutput {
    let mut out = LyricsPanelOutput {
        close_panel: false,
        seek_to_secs: None,
        manual_search: None,
    };

    // Panel header (48px on 4px grid, subtle bottom hairline).
    let header_h = 48.0;
    let (h_rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), header_h), Sense::hover());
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
            ui.label(
                RichText::new(tr(lang, "Lyrics", "Текст"))
                    .font(semibold(14.0))
                    .color(TEXT_PRIMARY),
            );

            match state {
                LyricsState::Loaded(data) if data.is_synced() => {
                    mono_tag(ui, tr(lang, "Synced", "Синхр."), HQ_GREEN, pal);
                }
                LyricsState::Loaded(data) if data.instrumental => {
                    mono_tag(ui, tr(lang, "Instrumental", "Инструментал"), TEXT_SECONDARY, pal);
                }
                LyricsState::Loaded(_) => {
                    mono_tag(ui, tr(lang, "Plain", "Текст"), TEXT_SECONDARY, pal);
                }
                LyricsState::Loading => {
                    mono_tag(ui, tr(lang, "Loading", "Загрузка"), TEXT_MUTED, pal);
                }
                _ => {}
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ghost_icon_btn(
                    ui,
                    vec2(28.0, 28.0),
                    false,
                    false,
                    tr(lang, "Close lyrics (Ctrl+L)", "Закрыть текст (Ctrl+L)"),
                    pal,
                    |p, c, col| {
                        icons::draw_close(p, c, col);
                    },
                )
                .clicked()
                {
                    out.close_panel = true;
                }

                if current_track.is_some()
                    && ui_button(
                        ui,
                        tr(lang, "Edit", "Изм."),
                        false,
                        *edit_open,
                        28.0,
                        pal,
                    )
                    .clicked()
                {
                    *edit_open = !*edit_open;
                }
            });
        },
    );

    // Optional manual lyrics search form.
    if *edit_open && current_track.is_some() {
        egui::Frame::NONE
            .fill(pal.bg_surface)
            .inner_margin(egui::Margin::symmetric(20, 16))
            .show(ui, |ui| {
                let avail = ui.available_width();
                ui.label(
                    RichText::new(tr(lang, "Artist", "Исполнитель"))
                        .font(regular(11.0))
                        .color(TEXT_MUTED),
                );
                ui.add_space(4.0);
                let r1 = styled_text_input(
                    ui,
                    "lyrics_artist_input",
                    manual_artist,
                    tr(lang, "Artist name", "Имя исполнителя"),
                    avail,
                    32.0,
                    false,
                    None,
                    false,
                    pal,
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new(tr(lang, "Title", "Название"))
                        .font(regular(11.0))
                        .color(TEXT_MUTED),
                );
                ui.add_space(4.0);
                let r2 = styled_text_input(
                    ui,
                    "lyrics_title_input",
                    manual_title,
                    tr(lang, "Track title", "Название трека"),
                    avail,
                    32.0,
                    false,
                    None,
                    false,
                    pal,
                );
                ui.add_space(12.0);
                let submit = (r1.lost_focus() || r2.lost_focus())
                    && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui_button(
                    ui,
                    tr(lang, "Find lyrics", "Найти текст"),
                    true,
                    false,
                    32.0,
                    pal,
                )
                .clicked()
                    || submit
                {
                    out.manual_search = Some((manual_artist.clone(), manual_title.clone()));
                }
            });
        let y = ui.cursor().top();
        ui.painter().line_segment(
            [pos2(ui.min_rect().left(), y), pos2(ui.max_rect().right(), y)],
            Stroke::new(1.0_f32, pal.border_subtle),
        );
    }

    let Some(track) = current_track else {
        ui.add_space(48.0);
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new(tr(lang, "No track playing", "Ничего не играет"))
                    .font(semibold(13.0))
                    .color(TEXT_SECONDARY),
            );
            ui.add_space(8.0);
            ui.label(
                RichText::new(tr(
                    lang,
                    "Synced lyrics appear here during playback",
                    "Синхронизированный текст появится во время воспроизведения",
                ))
                .font(regular(12.0))
                .color(TEXT_MUTED),
            );
        });
        return out;
    };

    // Active track context strip.
    egui::Frame::NONE
        .fill(pal.bg_inner_header)
        .inner_margin(egui::Margin::symmetric(20, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(&track.title)
                    .font(semibold(13.0))
                    .color(TEXT_PRIMARY),
            );
            ui.add_space(2.0);
            ui.label(
                RichText::new(&track.artist)
                    .font(regular(12.0))
                    .color(TEXT_SECONDARY),
            );
        });

    let div_y = ui.cursor().top();
    ui.painter().line_segment(
        [
            pos2(ui.min_rect().left(), div_y),
            pos2(ui.max_rect().right(), div_y),
        ],
        Stroke::new(1.0_f32, pal.border_subtle),
    );

    match state {
        LyricsState::Idle => {}
        LyricsState::Loading => {
            ui.add_space(32.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(tr(lang, "Loading lyrics...", "Загрузка текста..."))
                        .font(regular(12.0))
                        .color(TEXT_MUTED),
                );
            });
        }
        LyricsState::NotFound => {
            ui.add_space(32.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(tr(lang, "No lyrics found", "Текст не найден"))
                        .font(semibold(13.0))
                        .color(TEXT_SECONDARY),
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new(tr(
                        lang,
                        "Try searching by clean artist and title",
                        "Попробуйте указать чистого исполнителя и название",
                    ))
                    .font(regular(12.0))
                    .color(TEXT_MUTED),
                );
                ui.add_space(16.0);
                if ui_button(
                    ui,
                    tr(lang, "Edit query", "Изменить запрос"),
                    false,
                    false,
                    32.0,
                    pal,
                )
                .clicked()
                {
                    *edit_open = true;
                }
            });
        }
        LyricsState::Error(err) => {
            ui.add_space(20.0);
            egui::Frame::NONE
                .inner_margin(egui::Margin::symmetric(20, 8))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(tr(
                            lang,
                            "Could not load lyrics",
                            "Не удалось загрузить текст",
                        ))
                        .font(semibold(13.0))
                        .color(ERROR_RED),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(err)
                            .font(regular(12.0))
                            .color(TEXT_SECONDARY),
                    );
                });
        }
        LyricsState::Loaded(data) => {
            if data.instrumental && !data.is_synced() && data.plain.is_none() {
                ui.add_space(36.0);
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(tr(lang, "Instrumental", "Инструментал"))
                            .font(semibold(13.0))
                            .color(TEXT_SECONDARY),
                    );
                });
                return out;
            }

            let active_idx = data.active_line_index(position_secs);
            let should_auto_scroll = active_idx.is_some() && active_idx != *last_scrolled_line;
            if should_auto_scroll {
                *last_scrolled_line = active_idx;
            }

            ScrollArea::vertical()
                .id_salt(("lyrics_scroll", track.id))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    egui::Frame::NONE
                        .inner_margin(egui::Margin::symmetric(12, 16))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());

                            if data.is_synced() {
                                for (idx, line) in data.synced.iter().enumerate() {
                                    let is_active = active_idx == Some(idx);
                                    let is_past = active_idx.is_some_and(|a| idx < a);
                                    let display_text = if line.text.is_empty() {
                                        "· · ·"
                                    } else {
                                        line.text.as_str()
                                    };

                                    let font = if is_active {
                                        semibold(14.0)
                                    } else {
                                        regular(13.0)
                                    };
                                    let color = if is_active {
                                        Color32::WHITE
                                    } else if is_past {
                                        TEXT_MUTED
                                    } else {
                                        TEXT_SECONDARY
                                    };

                                    let avail_w = (ui.available_width() - 24.0).max(60.0);
                                    let galley = ui.painter().layout(
                                        display_text.to_string(),
                                        font,
                                        color,
                                        avail_w,
                                    );
                                    let row_h = galley.size().y + 16.0;
                                    let (rect, resp) = ui.allocate_exact_size(
                                        vec2(ui.available_width(), row_h),
                                        Sense::click(),
                                    );

                                    if ui.is_rect_visible(rect) {
                                        let p = ui.painter();
                                        if is_active {
                                            p.rect_filled(rect, RADIUS_CTRL, pal.bg_elevated);
                                            p.rect_filled(
                                                Rect::from_min_max(
                                                    pos2(rect.left(), rect.top() + 6.0),
                                                    pos2(rect.left() + 2.0, rect.bottom() - 6.0),
                                                ),
                                                ZERO_RADIUS,
                                                pal.accent,
                                            );
                                        } else if resp.hovered() {
                                            p.rect_filled(rect, RADIUS_CTRL, pal.bg_hover);
                                        }
                                        p.galley(
                                            pos2(rect.left() + 12.0, rect.top() + 8.0),
                                            galley,
                                            color,
                                        );
                                    }

                                    if resp.clicked() {
                                        out.seek_to_secs = Some(line.time_secs);
                                    }
                                    if is_active && should_auto_scroll {
                                        resp.scroll_to_me(Some(Align::Center));
                                    }
                                }
                            } else if let Some(plain) = &data.plain {
                                egui::Frame::NONE
                                    .inner_margin(egui::Margin::symmetric(8, 0))
                                    .show(ui, |ui| {
                                        for line in plain.lines() {
                                            if line.trim().is_empty() {
                                                ui.add_space(12.0);
                                            } else {
                                                ui.label(
                                                    RichText::new(line)
                                                        .font(regular(13.0))
                                                        .color(TEXT_PRIMARY),
                                                );
                                                ui.add_space(4.0);
                                            }
                                        }
                                    });
                            }

                            ui.add_space(20.0);
                            egui::Frame::NONE
                                .inner_margin(egui::Margin::symmetric(12, 0))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "LRCLIB · {} — {}",
                                            data.artist_name, data.track_name
                                        ))
                                        .font(mono(11.0))
                                        .color(TEXT_MUTED),
                                    );
                                });
                        });
                });
        }
    }

    out
}
