//! Quiet graphite studio design system with micro-chamfered 2-4px corners,
//! hairline 1px dividers, Cascadia Mono default typography, monochrome white
//! default accent, and optional cover-art adaptive tinting.

use std::sync::Arc;

use egui::{
    Color32, CornerRadius, CursorIcon, FontData, FontDefinitions, FontFamily, FontId, Stroke,
    Visuals,
};

// ── Quiet Obsidian-Graphite Neutral Ramp ───────────────────────────────────────
pub const BG_SIDEBAR: Color32 = Color32::from_rgb(9, 9, 11);
pub const BG_BASE: Color32 = Color32::from_rgb(14, 14, 16);
pub const BG_SURFACE: Color32 = Color32::from_rgb(19, 19, 22);
pub const BG_ELEVATED: Color32 = Color32::from_rgb(26, 26, 30);
pub const BG_HOVER: Color32 = Color32::from_rgb(33, 33, 38);
pub const BG_ACTIVE: Color32 = Color32::from_rgb(42, 42, 48);

pub const BORDER_SUBTLE: Color32 = Color32::from_rgb(29, 29, 34);
pub const BORDER_STRONG: Color32 = Color32::from_rgb(46, 46, 54);
pub const BORDER_FOCUS: Color32 = Color32::from_rgb(138, 138, 150);

pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(237, 237, 239);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(166, 166, 175);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(126, 126, 136);

/// Default monochrome accent (crisp off-white).
pub const ACCENT_MONO: Color32 = Color32::from_rgb(236, 236, 240);

pub fn with_alpha(c: Color32, alpha: u8) -> Color32 {
    let [r, g, b, _] = c.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(r, g, b, alpha)
}

/// Scales a color's existing alpha by `factor` (0.0..=1.0) without double-premultiplying RGB.
pub fn scale_alpha(c: Color32, factor: f32) -> Color32 {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    let next_a = (a as f32 * factor.clamp(0.0, 1.0)).round().clamp(0.0, 255.0) as u8;
    Color32::from_rgba_unmultiplied(r, g, b, next_a)
}

/// Muted, low-saturation semantic indicators.
pub const HQ_GREEN: Color32 = Color32::from_rgb(126, 168, 142);
pub const PREVIEW_AMBER: Color32 = Color32::from_rgb(184, 162, 118);
pub const ERROR_RED: Color32 = Color32::from_rgb(186, 110, 110);
pub const CLOSE_HOVER_RED: Color32 = Color32::from_rgb(153, 72, 72);

// ── Nested Micro-Radius Scale (Spicetify Ziro / Sleek precision) ───────────────
pub const ZERO_RADIUS: CornerRadius = CornerRadius::ZERO;
pub const RADIUS_SM: CornerRadius = CornerRadius::same(2);
pub const RADIUS_CTRL: CornerRadius = CornerRadius::same(4);
pub const RADIUS_CARD: CornerRadius = CornerRadius::same(4);

/// Live frame palette (quiet monochrome graphite or cover-art tinted),
/// with true per-pixel background translucency that keeps text, icons, and cover art 100% opaque.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub bg_sidebar: Color32,
    pub bg_base: Color32,
    pub bg_surface: Color32,
    pub bg_elevated: Color32,
    pub bg_hover: Color32,
    pub bg_active: Color32,
    pub border_subtle: Color32,
    pub border_strong: Color32,
    pub accent: Color32,
    /// True when `window_opacity < 1.0` and background surfaces composite over the desktop.
    pub is_translucent: bool,
    /// Alpha-layered fills for top-level panels, cards, headers, and popovers.
    pub bg_panel_base: Color32,
    pub bg_panel_sidebar: Color32,
    pub bg_panel_player: Color32,
    pub bg_card: Color32,
    pub bg_popover: Color32,
    pub bg_inner_header: Color32,
}

impl Palette {
    pub const fn mono() -> Self {
        Self {
            bg_sidebar: BG_SIDEBAR,
            bg_base: BG_BASE,
            bg_surface: BG_SURFACE,
            bg_elevated: BG_ELEVATED,
            bg_hover: BG_HOVER,
            bg_active: BG_ACTIVE,
            border_subtle: BORDER_SUBTLE,
            border_strong: BORDER_STRONG,
            accent: ACCENT_MONO,
            is_translucent: false,
            bg_panel_base: BG_BASE,
            bg_panel_sidebar: BG_SIDEBAR,
            bg_panel_player: BG_SURFACE,
            bg_card: BG_SURFACE,
            bg_popover: BG_SURFACE,
            bg_inner_header: BG_BASE,
        }
    }

    /// Builds a tinted palette with layered translucent chrome (`window_opacity < 0.995`).
    ///
    /// Inspired by native translucent desktop apps (Windows Terminal, Fluent Dark, Apple Music
    /// vibrancy): background panes modulate alpha by spatial depth (canvas < sidebar < player bar
    /// < floating popovers), borders pick up a quiet specular edge, and foreground ink/icons/art
    /// remain 100% opaque for effortless legibility.
    pub fn tinted_with_opacity(accent: Color32, tint: Color32, window_opacity: f32) -> Self {
        let base = if tint == Color32::BLACK {
            Self {
                accent,
                ..Self::mono()
            }
        } else {
            let bg_sidebar = mix_color(BG_SIDEBAR, tint, 0.045);
            let bg_base = mix_color(BG_BASE, tint, 0.055);
            let bg_surface = mix_color(BG_SURFACE, tint, 0.085);
            Self {
                bg_sidebar,
                bg_base,
                bg_surface,
                bg_elevated: mix_color(BG_ELEVATED, tint, 0.115),
                bg_hover: mix_color(BG_HOVER, tint, 0.145),
                bg_active: mix_color(BG_ACTIVE, tint, 0.18),
                border_subtle: mix_color(BORDER_SUBTLE, tint, 0.14),
                border_strong: mix_color(BORDER_STRONG, tint, 0.22),
                accent,
                is_translucent: false,
                bg_panel_base: bg_base,
                bg_panel_sidebar: bg_sidebar,
                bg_panel_player: bg_surface,
                bg_card: bg_surface,
                bg_popover: bg_surface,
                bg_inner_header: bg_base,
            }
        };

        let op = window_opacity.clamp(crate::config::MIN_WINDOW_OPACITY, 1.0);
        if !crate::platform::is_translucent_opacity(op) {
            return base;
        }

        let to_u8 = |f: f32| (f.clamp(0.0, 1.0) * 255.0).round() as u8;
        let a_base = to_u8(op);
        let a_sidebar = to_u8((op + 0.08).min(0.96));
        let a_player = to_u8((op + 0.12).min(0.98));
        let a_card = to_u8((op * 0.58 + 0.18).clamp(0.30, 0.94));
        let a_elev = to_u8((op * 0.56 + 0.24).clamp(0.36, 0.96));
        let a_hover = to_u8((op * 0.50 + 0.28).clamp(0.40, 0.96));
        let a_active = to_u8((op * 0.48 + 0.32).clamp(0.44, 0.98));
        let a_popover = to_u8((op * 0.20 + 0.78).clamp(0.86, 0.98));

        // Subtle luminous hairline keeps glass edges crisp over both dark and light desktop windows.
        let border_subtle = with_alpha(mix_color(base.border_subtle, Color32::WHITE, 0.10), 152);
        let border_strong = with_alpha(mix_color(base.border_strong, Color32::WHITE, 0.16), 204);

        Self {
            bg_sidebar: with_alpha(base.bg_sidebar, a_sidebar),
            bg_base: with_alpha(base.bg_base, a_base),
            bg_surface: with_alpha(base.bg_surface, a_card),
            bg_elevated: with_alpha(base.bg_elevated, a_elev),
            bg_hover: with_alpha(base.bg_hover, a_hover),
            bg_active: with_alpha(base.bg_active, a_active),
            border_subtle,
            border_strong,
            accent: base.accent,
            is_translucent: true,
            bg_panel_base: with_alpha(base.bg_base, a_base),
            bg_panel_sidebar: with_alpha(base.bg_sidebar, a_sidebar),
            bg_panel_player: with_alpha(base.bg_surface, a_player),
            bg_card: with_alpha(base.bg_surface, a_card),
            bg_popover: with_alpha(base.bg_surface, a_popover),
            bg_inner_header: Color32::TRANSPARENT,
        }
    }
}

pub fn mix_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    let [ar, ag, ab, aa] = a.to_srgba_unmultiplied();
    let [br, bg, bb, ba] = b.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(
        (ar as f32 * inv + br as f32 * t).round() as u8,
        (ag as f32 * inv + bg as f32 * t).round() as u8,
        (ab as f32 * inv + bb as f32 * t).round() as u8,
        (aa as f32 * inv + ba as f32 * t).round() as u8,
    )
}

/// Smoothly interpolates colors with exact convergence so animations never stall.
pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let [ar, ag, ab, aa] = a.to_srgba_unmultiplied();
    let [br, bg, bb, ba] = b.to_srgba_unmultiplied();
    let step = |x: u8, y: u8| -> u8 {
        let diff = y as i16 - x as i16;
        if diff.abs() <= 1 {
            return y;
        }
        let next = (x as f32 + diff as f32 * t).round() as i16;
        if next == x as i16 {
            (x as i16 + diff.signum()).clamp(0, 255) as u8
        } else {
            next.clamp(0, 255) as u8
        }
    };
    Color32::from_rgba_unmultiplied(
        step(ar, br),
        step(ag, bg),
        step(ab, bb),
        step(aa, ba),
    )
}

/// Picks dark or light ink with >= 4.5:1 contrast on top of `bg`.
pub fn contrast_ink_on(bg: Color32) -> Color32 {
    let luma = 0.2126 * bg.r() as f32 + 0.7152 * bg.g() as f32 + 0.0722 * bg.b() as f32;
    if luma > 132.0 {
        BG_SIDEBAR
    } else {
        TEXT_PRIMARY
    }
}

pub fn regular(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(Arc::from("semibold")))
}

pub fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

pub fn apply_theme(ctx: &egui::Context, pal: &Palette) {
    load_system_fonts(ctx);
    apply_palette_visuals(ctx, pal);
}

pub fn apply_palette_visuals(ctx: &egui::Context, pal: &Palette) {
    let mut style = (*ctx.style()).clone();
    let mut visuals = Visuals::dark();

    visuals.dark_mode = true;
    visuals.override_text_color = Some(TEXT_PRIMARY);
    visuals.weak_text_color = Some(TEXT_MUTED);

    visuals.panel_fill = pal.bg_panel_base;
    visuals.window_fill = pal.bg_popover;
    visuals.faint_bg_color = pal.bg_card;
    visuals.extreme_bg_color = pal.bg_card;
    visuals.text_edit_bg_color = Some(Color32::TRANSPARENT);
    visuals.code_bg_color = pal.bg_elevated;

    visuals.window_corner_radius = RADIUS_CARD;
    visuals.menu_corner_radius = RADIUS_CTRL;
    visuals.window_stroke = Stroke::new(1.0_f32, pal.border_strong);
    visuals.window_shadow = egui::epaint::Shadow::NONE;
    visuals.popup_shadow = egui::epaint::Shadow::NONE;
    visuals.interact_cursor = Some(CursorIcon::PointingHand);

    visuals.selection.bg_fill = mix_color(pal.bg_active, pal.accent, 0.22);
    visuals.selection.stroke = Stroke::new(1.0_f32, pal.accent);
    visuals.hyperlink_color = TEXT_PRIMARY;
    visuals.warn_fg_color = PREVIEW_AMBER;
    visuals.error_fg_color = ERROR_RED;

    visuals.widgets.noninteractive.bg_fill = pal.bg_surface;
    visuals.widgets.noninteractive.weak_bg_fill = pal.bg_surface;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, pal.border_subtle);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.noninteractive.corner_radius = RADIUS_CTRL;

    visuals.widgets.inactive.bg_fill = pal.bg_surface;
    visuals.widgets.inactive.weak_bg_fill = pal.bg_surface;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, pal.border_subtle);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.inactive.corner_radius = RADIUS_CTRL;

    visuals.widgets.hovered.bg_fill = pal.bg_hover;
    visuals.widgets.hovered.weak_bg_fill = pal.bg_hover;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, pal.border_strong);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.hovered.corner_radius = RADIUS_CTRL;
    visuals.widgets.hovered.expansion = 0.0;

    visuals.widgets.active.bg_fill = pal.bg_active;
    visuals.widgets.active.weak_bg_fill = pal.bg_active;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, BORDER_FOCUS);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.active.corner_radius = RADIUS_CTRL;
    visuals.widgets.active.expansion = 0.0;

    visuals.widgets.open.bg_fill = pal.bg_elevated;
    visuals.widgets.open.weak_bg_fill = pal.bg_elevated;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, pal.border_strong);
    visuals.widgets.open.corner_radius = RADIUS_CTRL;

    style.visuals = visuals;
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(12.0, 6.0);
    style.spacing.window_margin = egui::Margin::same(12);
    style.spacing.scroll.bar_width = 4.0;
    style.spacing.scroll.bar_outer_margin = 2.0;
    style.spacing.scroll.floating = true;
    style.spacing.scroll.floating_allocated_width = 0.0;
    style.spacing.scroll.foreground_color = false;

    ctx.set_style(style);
}

fn try_insert_font(defs: &mut FontDefinitions, key: &str, paths: &[&str]) -> bool {
    for path in paths {
        if let Ok(bytes) = std::fs::read(path) {
            defs.font_data
                .insert(key.to_string(), FontData::from_owned(bytes).into());
            return true;
        }
    }
    false
}

/// Loads Cascadia Mono (lightweight 371 KB system font) across all text families.
pub fn load_system_fonts(ctx: &egui::Context) {
    let mut defs = FontDefinitions::empty();

    let has_reg = try_insert_font(
        &mut defs,
        "ui_regular",
        &[
            r"C:\Windows\Fonts\CascadiaMono.ttf",
            r"C:\Windows\Fonts\CascadiaCode.ttf",
            r"C:\Windows\Fonts\consola.ttf",
            "/usr/share/fonts/truetype/jetbrains-mono/JetBrainsMono-Regular.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
        ],
    );
    if has_reg {
        let chain = vec!["ui_regular".to_string()];
        defs.families.insert(FontFamily::Proportional, chain.clone());
        defs.families.insert(FontFamily::Monospace, chain.clone());
        defs.families
            .insert(FontFamily::Name(Arc::from("semibold")), chain);
    }

    ctx.set_fonts(defs);
}

pub fn format_duration_ms(ms: u64) -> String {
    format_duration_secs(ms as f64 / 1000.0)
}

pub fn format_duration_secs(secs: f64) -> String {
    if !secs.is_finite() || secs <= 0.0 {
        return "0:00".to_string();
    }
    let total = secs.round() as u64;
    let hours = total / 3600;
    let mins = (total % 3600) / 60;
    let rem_secs = total % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{rem_secs:02}")
    } else {
        format!("{mins}:{rem_secs:02}")
    }
}

fn parse_u32_digits(bytes: &[u8]) -> Option<u32> {
    let mut val = 0u32;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        val = val * 10 + (b - b'0') as u32;
    }
    Some(val)
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
            if leap { 29 } else { 28 }
        }
        _ => 0,
    }
}

/// Howard Hinnant's civil-to-days algorithm (days since 1970-01-01).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = u64::from(month);
    let d = u64::from(day);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

/// Parses a SoundCloud `created_at` / `display_date` string (RFC 3339 or legacy `YYYY/MM/DD HH:MM:SS +0000`)
/// into UTC Unix epoch seconds without external date crates.
pub fn parse_soundcloud_timestamp_secs(raw: &str) -> Option<i64> {
    let s = raw.trim();
    if s.len() < 10 {
        return None;
    }
    let bytes = s.as_bytes();
    let sep = bytes[4];
    if (sep != b'-' && sep != b'/') || bytes[7] != sep {
        return None;
    }
    let year = i64::from(parse_u32_digits(&bytes[0..4])?);
    let month = parse_u32_digits(&bytes[5..7])?;
    let day = parse_u32_digits(&bytes[8..10])?;
    if !(1970..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    if day > days_in_month(year, month) {
        return None;
    }

    let mut hour = 0u32;
    let mut minute = 0u32;
    let mut second = 0u32;
    let mut tz_offset_secs = 0i64;

    if s.len() >= 19
        && matches!(bytes[10], b'T' | b't' | b' ')
        && bytes[13] == b':'
        && bytes[16] == b':'
    {
        hour = parse_u32_digits(&bytes[11..13])?;
        minute = parse_u32_digits(&bytes[14..16])?;
        second = parse_u32_digits(&bytes[17..19])?;
        if hour > 23 || minute > 59 || second > 60 {
            return None;
        }
        let mut tail = s[19..].trim_start();
        if let Some(after_dot) = tail.strip_prefix('.') {
            let frac_len = after_dot
                .bytes()
                .take_while(|b| b.is_ascii_digit())
                .count();
            tail = after_dot[frac_len..].trim_start();
        }
        if let Some(sign) = tail.bytes().next().filter(|&b| b == b'+' || b == b'-') {
            let tz = &tail[1..];
            let (tz_h, tz_m) = if tz.len() >= 5 && tz.as_bytes()[2] == b':' {
                (
                    parse_u32_digits(&tz.as_bytes()[0..2])?,
                    parse_u32_digits(&tz.as_bytes()[3..5])?,
                )
            } else if tz.len() >= 4 {
                (
                    parse_u32_digits(&tz.as_bytes()[0..2])?,
                    parse_u32_digits(&tz.as_bytes()[2..4])?,
                )
            } else {
                return None;
            };
            if tz_h > 23 || tz_m > 59 {
                return None;
            }
            let mag = i64::from(tz_h) * 3600 + i64::from(tz_m) * 60;
            tz_offset_secs = if sign == b'+' { mag } else { -mag };
        }
    }

    let days = days_from_civil(year, month, day);
    Some(
        days * 86_400 + i64::from(hour) * 3600 + i64::from(minute) * 60 + i64::from(second)
            - tz_offset_secs,
    )
}

/// Formats a SoundCloud timestamp as a compact relative age (`Just now`, `15m ago`, `4h ago`, `3d ago`, `2w ago`, `5mo ago`, `1y ago` / RU equivalents).
pub fn format_relative_age(raw: &str, lang: crate::config::Language) -> Option<String> {
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs() as i64;
    format_relative_age_at(raw, now_secs, lang)
}

pub fn format_relative_age_at(
    raw: &str,
    now_secs: i64,
    lang: crate::config::Language,
) -> Option<String> {
    let ts = parse_soundcloud_timestamp_secs(raw)?;
    let diff = now_secs.saturating_sub(ts);
    const MINUTE: i64 = 60;
    const HOUR: i64 = 3_600;
    const DAY: i64 = 86_400;
    const WEEK: i64 = 7 * DAY;
    const MONTH: i64 = 30 * DAY;
    const YEAR: i64 = 365 * DAY;

    let label = match lang {
        crate::config::Language::En => {
            if diff < MINUTE {
                "Just now".to_string()
            } else if diff < HOUR {
                format!("{}m ago", diff / MINUTE)
            } else if diff < DAY {
                format!("{}h ago", diff / HOUR)
            } else if diff < WEEK {
                format!("{}d ago", diff / DAY)
            } else if diff < MONTH {
                format!("{}w ago", diff / WEEK)
            } else if diff < YEAR {
                format!("{}mo ago", diff / MONTH)
            } else {
                format!("{}y ago", diff / YEAR)
            }
        }
        crate::config::Language::Ru => {
            if diff < MINUTE {
                "Только что".to_string()
            } else if diff < HOUR {
                format!("{}м назад", diff / MINUTE)
            } else if diff < DAY {
                format!("{}ч назад", diff / HOUR)
            } else if diff < WEEK {
                format!("{}д назад", diff / DAY)
            } else if diff < MONTH {
                format!("{}н назад", diff / WEEK)
            } else if diff < YEAR {
                format!("{}мес назад", diff / MONTH)
            } else {
                format!("{}г назад", diff / YEAR)
            }
        }
    };
    Some(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translucent_palette_layers_backgrounds_while_keeping_foreground_opaque() {
        let opaque = Palette::tinted_with_opacity(ACCENT_MONO, Color32::BLACK, 1.0);
        assert!(!opaque.is_translucent);
        assert_eq!(opaque.bg_panel_base.a(), 255);
        assert_eq!(opaque.bg_inner_header.a(), 255);

        let glass = Palette::tinted_with_opacity(ACCENT_MONO, Color32::from_rgb(100, 140, 220), 0.65);
        assert!(glass.is_translucent);
        assert!(glass.bg_panel_base.a() < 200);
        assert!(glass.bg_panel_sidebar.a() > glass.bg_panel_base.a());
        assert!(glass.bg_panel_player.a() >= glass.bg_panel_sidebar.a());
        assert!(glass.bg_popover.a() >= 220);
        assert_eq!(glass.bg_inner_header, Color32::TRANSPARENT);
        assert_eq!(glass.accent.a(), 255);
        assert_eq!(TEXT_PRIMARY.a(), 255);

        let frosted_min =
            Palette::tinted_with_opacity(ACCENT_MONO, Color32::BLACK, crate::config::MIN_WINDOW_OPACITY);
        assert!(frosted_min.is_translucent);
        assert!(frosted_min.bg_panel_base.a() < glass.bg_panel_base.a());
        assert!(frosted_min.bg_card.a() >= 70);
        assert!(frosted_min.bg_popover.a() >= 210);
        assert_eq!(frosted_min.accent.a(), 255);

        // Ensure scaling alpha never double-premultiplies RGB channels.
        let half = scale_alpha(glass.bg_hover, 0.5);
        let [r0, g0, b0, _] = glass.bg_hover.to_srgba_unmultiplied();
        let [r1, g1, b1, _] = half.to_srgba_unmultiplied();
        assert!((r0 as i16 - r1 as i16).abs() <= 2);
        assert!((g0 as i16 - g1 as i16).abs() <= 2);
        assert!((b0 as i16 - b1 as i16).abs() <= 2);
    }

    #[test]
    fn lerp_color_reaches_exact_target() {
        let mut cur = ACCENT_MONO;
        let target = Color32::from_rgb(90, 175, 220);
        for _ in 0..300 {
            cur = lerp_color(cur, target, 0.14);
            if cur == target {
                break;
            }
        }
        assert_eq!(cur, target);
    }

    #[test]
    fn parses_soundcloud_timestamps_and_formats_relative_age() {
        let base = parse_soundcloud_timestamp_secs("2026-12-15T12:00:00Z").unwrap();
        assert_eq!(
            parse_soundcloud_timestamp_secs("2026/12/15 12:00:00 +0000"),
            Some(base)
        );
        assert_eq!(
            parse_soundcloud_timestamp_secs("2026-12-15T14:00:00+02:00"),
            Some(base)
        );
        assert_eq!(
            format_relative_age_at("2026-12-15T12:00:00Z", base + 45, crate::config::Language::En).as_deref(),
            Some("Just now")
        );
        assert_eq!(
            format_relative_age_at("2026-12-15T12:00:00Z", base + 45, crate::config::Language::Ru).as_deref(),
            Some("Только что")
        );
        assert_eq!(
            format_relative_age_at("2026-12-15T12:00:00Z", base + 3 * 3600, crate::config::Language::En).as_deref(),
            Some("3h ago")
        );
        assert_eq!(
            format_relative_age_at("2026-12-15T12:00:00Z", base + 3 * 3600, crate::config::Language::Ru).as_deref(),
            Some("3ч назад")
        );
        assert_eq!(
            format_relative_age_at("2026-12-15T12:00:00Z", base + 5 * 86_400, crate::config::Language::En).as_deref(),
            Some("5d ago")
        );
        assert_eq!(
            format_relative_age_at("2026-12-15T12:00:00Z", base + 5 * 86_400, crate::config::Language::Ru).as_deref(),
            Some("5д назад")
        );
    }
}
