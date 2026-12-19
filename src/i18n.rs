//! Lightweight, zero-dependency localization (`English` default + `Русский`).
//! Keeps technical abbreviations (`Go+`, `HQ`, `AAC`, `OAuth`, `DPAPI`, `LRCLIB`)
//! and SoundCloud server-provided shelf titles intact.

use crate::config::Language;

/// Returns `en` when `Language::En` and `ru` when `Language::Ru`.
#[inline]
pub const fn tr(lang: Language, en: &'static str, ru: &'static str) -> &'static str {
    match lang {
        Language::En => en,
        Language::Ru => ru,
    }
}

/// Standard Russian pluralization:
/// - `one` for 1, 21, 31... (excluding 11)
/// - `few` for 2-4, 22-24... (excluding 12-14)
/// - `many` for 0, 5-20, 25-30...
pub const fn plural_ru(
    n: u64,
    one: &'static str,
    few: &'static str,
    many: &'static str,
) -> &'static str {
    let mod100 = n % 100;
    if mod100 >= 11 && mod100 <= 14 {
        return many;
    }
    match n % 10 {
        1 => one,
        2..=4 => few,
        _ => many,
    }
}

pub fn count_tracks(lang: Language, n: usize) -> String {
    match lang {
        Language::En => {
            if n == 1 {
                "1 track".to_string()
            } else {
                format!("{n} tracks")
            }
        }
        Language::Ru => format!("{n} {}", plural_ru(n as u64, "трек", "трека", "треков")),
    }
}

pub fn count_tracks_u64(lang: Language, n: u64) -> &'static str {
    match lang {
        Language::En => {
            if n == 1 {
                "track"
            } else {
                "tracks"
            }
        }
        Language::Ru => plural_ru(n, "трек", "трека", "треков"),
    }
}

pub fn count_artists(lang: Language, n: usize) -> String {
    match lang {
        Language::En => {
            if n == 1 {
                "1 artist".to_string()
            } else {
                format!("{n} artists")
            }
        }
        Language::Ru => format!("{n} {}", plural_ru(n as u64, "артист", "артиста", "артистов")),
    }
}

pub fn count_playlists(lang: Language, n: usize) -> String {
    match lang {
        Language::En => {
            if n == 1 {
                "1 playlist".to_string()
            } else {
                format!("{n} playlists")
            }
        }
        Language::Ru => format!(
            "{n} {}",
            plural_ru(n as u64, "плейлист", "плейлиста", "плейлистов")
        ),
    }
}

pub fn count_playlists_word(lang: Language, n: u64) -> &'static str {
    match lang {
        Language::En => {
            if n == 1 {
                "playlist"
            } else {
                "playlists"
            }
        }
        Language::Ru => plural_ru(n, "плейлист", "плейлиста", "плейлистов"),
    }
}

pub fn count_followers_word(lang: Language, n: u64) -> &'static str {
    match lang {
        Language::En => {
            if n == 1 {
                "follower"
            } else {
                "followers"
            }
        }
        Language::Ru => plural_ru(n, "подписчик", "подписчика", "подписчиков"),
    }
}

pub fn count_shelves(lang: Language, n: usize) -> String {
    match lang {
        Language::En => {
            if n == 1 {
                "1 shelf".to_string()
            } else {
                format!("{n} shelves")
            }
        }
        Language::Ru => format!("{n} {}", plural_ru(n as u64, "полка", "полки", "полок")),
    }
}

pub fn count_items(lang: Language, n: usize) -> String {
    match lang {
        Language::En => {
            if n == 1 {
                "1 item".to_string()
            } else {
                format!("{n} items")
            }
        }
        Language::Ru => format!(
            "{n} {}",
            plural_ru(n as u64, "элемент", "элемента", "элементов")
        ),
    }
}

pub fn count_files(lang: Language, n: usize) -> String {
    match lang {
        Language::En => {
            if n == 1 {
                "1 file".to_string()
            } else {
                format!("{n} files")
            }
        }
        Language::Ru => format!("{n} {}", plural_ru(n as u64, "файл", "файла", "файлов")),
    }
}

pub fn eq_preset_label(lang: Language, id: &'static str) -> &'static str {
    if lang == Language::En {
        return id;
    }
    match id {
        "Flat" => "Ровный",
        "Bass Boost" => "Бас",
        "Vocal" => "Вокал",
        "Electronic" => "Электроника",
        "Rock" => "Рок",
        "Pop" => "Поп",
        "Acoustic" => "Акустика",
        "Late Night" => "Ночной",
        other => other,
    }
}

pub fn format_limit_label(lang: Language, limit_mb: u64) -> String {
    if limit_mb >= 1024 && limit_mb % 1024 == 0 {
        let gb = limit_mb / 1024;
        match lang {
            Language::En => format!("{gb} GB"),
            Language::Ru => format!("{gb} ГБ"),
        }
    } else {
        match lang {
            Language::En => format!("{limit_mb} MB"),
            Language::Ru => format!("{limit_mb} МБ"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn russian_pluralization_handles_teens_and_units() {
        assert_eq!(count_tracks(Language::Ru, 0), "0 треков");
        assert_eq!(count_tracks(Language::Ru, 1), "1 трек");
        assert_eq!(count_tracks(Language::Ru, 2), "2 трека");
        assert_eq!(count_tracks(Language::Ru, 4), "4 трека");
        assert_eq!(count_tracks(Language::Ru, 5), "5 треков");
        assert_eq!(count_tracks(Language::Ru, 11), "11 треков");
        assert_eq!(count_tracks(Language::Ru, 12), "12 треков");
        assert_eq!(count_tracks(Language::Ru, 14), "14 треков");
        assert_eq!(count_tracks(Language::Ru, 21), "21 трек");
        assert_eq!(count_tracks(Language::Ru, 22), "22 трека");
        assert_eq!(count_tracks(Language::Ru, 25), "25 треков");
        assert_eq!(count_tracks(Language::En, 1), "1 track");
        assert_eq!(count_tracks(Language::En, 2), "2 tracks");
    }

    #[test]
    fn tr_returns_expected_language_variant() {
        assert_eq!(tr(Language::En, "Settings", "Настройки"), "Settings");
        assert_eq!(tr(Language::Ru, "Settings", "Настройки"), "Настройки");
    }
}
