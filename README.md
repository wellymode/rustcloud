# RustCloud

**Ultra-lightweight native Windows SoundCloud player written in pure Rust** — zero Electron, zero WebView2, `0.0%` idle CPU, background-only translucency, synced lyrics, 10-band equalizer, and taste-based recommendations.

[Download Latest Release (v1.1.0)](https://github.com/wellymode/rustcloud/releases/latest) · [Русское описание](#-русское-описание)

---

## Features

- **Minimal RAM & CPU footprint** — Native OpenGL (`egui` + `winit` + `glutin`) with event-driven `ControlFlow::Wait` / `WaitUntil`, `0.0%` idle CPU, bounded LRU caches, GPU texture release and `K32EmptyWorkingSet` RAM trimming when minimized to the system tray.
- **Background-only window translucency** — Per-pixel framebuffer alpha lets you dial window opacity down while keeping text, icons, controls, and cover artwork 100% crisp and opaque.
- **For You & Recently Played** — Built-in multi-seed taste engine (*More of what you like*) generating personalized Track Stations, Artist Mixes, and related track recommendations from your local listening history, likes, and playlists — works with standard browser OAuth or without cookies.
- **Synced Lyrics** — On-demand [LRCLIB](https://lrclib.net) synced `.lrc` lyrics with SoundCloud title normalization, click-to-seek, and manual query editing.
- **Audio & 10-Band Equalizer** — Disk-cached streaming (`rodio` + `cpal`) supporting MP3, Ogg Opus, AAC HQ, and AES-128-CBC HLS streams, instant seek, 10-band parametric EQ with auto-headroom anti-clipping, output device switching, playback speed, and Windows SMTC media keys.
- **Flexible Sign-In** — One-click browser OAuth (*Sign in with browser*), universal Chromium cookie import (Chrome, Edge, Helium, Brave, Vivaldi, Opera, Arc, and other Chromium forks), Firefox/Zen cookie import, or manual `oauth_token` / `Cookie` / `cookies.txt` paste. Credentials are sealed locally with Windows DPAPI.
- **Local & Cloud Playlists** — Browse SoundCloud playlists, create/reorder local playlists, copy tracks between them, and inspect full artist profiles.
- **On-Demand Update Checker** — Check GitHub Releases from **Settings → Updates** with zero background polling.

## Installation (Windows)

Download from [**GitHub Releases**](https://github.com/wellymode/rustcloud/releases/latest):

1. **Installer (recommended):** Run `RustCloud-Setup-1.1.0.exe`.
   - Installs per-user into `%LOCALAPPDATA%\Programs\RustCloud` (no admin rights / UAC prompt required).
   - Creates Start Menu / Desktop shortcuts and registers a clean uninstaller in Windows **Apps & Features**.
2. **Portable:** Download standalone `rustcloud.exe`.
   - Create an empty `config.json` next to `rustcloud.exe` to store config, history, playlists, and cache inside the same folder.

## Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| `Space` | Play / Pause |
| `Ctrl + F` | Focus Search |
| `Ctrl + L` | Toggle Synced Lyrics |
| `Ctrl + E` | Toggle Equalizer |
| `Ctrl + Left` / `Ctrl + Right` | Previous / Next track |
| `Esc` | Back / Close popover |

## Build from Source

Requirements: Rust toolchain (`rustup`, MSVC target on Windows 10/11).

```powershell
# Run tests and verify build
cargo test
cargo check --all-targets

# Build optimized release binary (~7.5 MB)
cargo build --release

# Build standalone native Windows installer (outputs dist/RustCloud-Setup-1.1.0.exe)
powershell -ExecutionPolicy Bypass -File installer\build-installer.ps1
```

---

## Русское описание

**RustCloud** — сверхлёгкий нативный SoundCloud-плеер для Windows, написанный полностью на Rust. Без Electron, без WebView2, с `0.0%` нагрузки на процессор в простое, прозрачным фоном без затуманивания текста, синхронизированными текстами песен и 10-полосным эквалайзером.

### Основные возможности

- **Минимальное потребление ОЗУ и ЦП** — нативный OpenGL-рендер (`egui` + `winit` + `glutin`) без холостой перерисовки; при сворачивании в трей выгружает GPU-текстуры и освобождает рабочую память (`K32EmptyWorkingSet`).
- **Прозрачность только фона** — ползунок *Window opacity* делает полупрозрачным только фон окна, а текст, иконки, обложки и элементы управления остаются на 100% чёткими и непрозрачными.
- **Вкладка For you (Рекомендации и Недавние)** — собственный движок рекомендаций (*More of what you like*): строит персональные станции по трекам, миксы по артистам и подборку похожих треков на основе ваших лайков, плейлистов и локальной истории (*Recently played*). Работает сразу после обычного входа через браузер, без обязательного импорта куки.
- **Синхронизированные тексты песен (Lyrics)** — подтягивает таймкоды с [LRCLIB](https://lrclib.net), умеет перематывать трек по клику на строчку и позволяет вручную поправить запрос поиска текста.
- **Звук и 10-полосный эквалайзер** — потоковое воспроизведение с дисковым кешем (MP3, Ogg Opus, AAC HQ, HLS), быстрая перемотка, 10-полосный EQ с защитой от клиппинга, выбор аудиовыхода, скорость воспроизведения и поддержка медиа-клавиш Windows (SMTC).
- **Удобный вход в аккаунт** — вход в один клик через браузер (*Sign in with browser*), универсальный импорт куки из Chromium-браузеров (Chrome, Edge, Helium, Brave, Vivaldi, Opera, Arc и др.) и Firefox/Zen, либо ручная вставка `oauth_token` / `Cookie` / `cookies.txt`. Токены шифруются локально через Windows DPAPI.
- **Локальные и облачные плейлисты** — просмотр плейлистов SoundCloud, создание своих локальных плейлистов и полноценные профили артистов.
- **Проверка обновлений** — кнопка **Check for updates** в *Settings → Updates* проверяет свежие релизы на GitHub строго по нажатию.

### Установка (Windows)

Скачайте нужный вариант со страницы [**Releases**](https://github.com/wellymode/rustcloud/releases/latest):

1. **Установщик (рекомендуется):** запустите `RustCloud-Setup-1.1.0.exe`.
   - Устанавливается в `%LOCALAPPDATA%\Programs\RustCloud` **без прав администратора (UAC)**.
   - Создаёт ярлыки в меню «Пуск» / на Рабочем столе и регистрирует чистое удаление в *Параметры Windows → Установленные приложения*.
2. **Портативная версия:** скачайте `rustcloud.exe` и запустите напрямую.
   - Чтобы хранить настройки, историю и кеш рядом с программой, создайте пустой файл `config.json` в одной папке с `rustcloud.exe`.

### Горячие клавиши

- `Space` — Пауза / Воспроизведение
- `Ctrl + F` — Поиск
- `Ctrl + L` — Показать / скрыть тексты песен (Lyrics)
- `Ctrl + E` — Открыть / скрыть эквалайзер
- `Ctrl + ←` / `Ctrl + →` — Предыдущий / следующий трек
- `Esc` — Назад / закрыть всплывающую панель

### Сборка из исходников

```powershell
# Тесты и проверка
cargo test
cargo check --all-targets

# Релизный бинарник (target\release\rustcloud.exe)
cargo build --release

# Сборка установщика (dist\RustCloud-Setup-1.1.0.exe)
powershell -ExecutionPolicy Bypass -File installer\build-installer.ps1
```

---

## License & Attribution

Released under **GPL-3.0** (see [LICENSE](LICENSE)). Core SoundCloud API v2 and audio streaming architecture adapted from [MotlySCL](https://github.com/motly-suana/MotlySCL) (`GPL-3.0`). Lyrics powered by [LRCLIB](https://lrclib.net).
