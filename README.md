# RustCloud

**Ultra-lightweight native Windows SoundCloud player written in pure Rust** — zero Electron, zero WebView2, `0.0%` idle CPU, background-only translucency, Russian & English localization, synced lyrics, 10-band equalizer, and native SoundCloud Home shelves.

[Download Latest Release (v1.1.3)](https://github.com/wellymode/rustcloud/releases/latest) · [How to Get `oauth_token` & `oauth_refresh_token`](docs/OAUTH_TOKEN_GUIDE.md) · [Русское описание](#-русское-описание)

---

## Features

- **Minimal RAM & CPU footprint** — Native OpenGL (`egui` + `winit` + `glutin`) with event-driven `ControlFlow::Wait` / `WaitUntil`, `0.0%` idle CPU, bounded LRU caches, GPU texture release and `K32EmptyWorkingSet` RAM trimming when minimized to the system tray.
- **Background-only window translucency** — Per-pixel framebuffer alpha lets you dial window opacity down while keeping text, icons, controls, and cover artwork 100% crisp and opaque.
- **Native SoundCloud Home & Cloud History** — Loads your exact SoundCloud shelves (*Get back to it*, *Mixed for you*, albums, mixes, tracks, and artists) directly from `api-v2` via your SoundCloud cookies, plus cloud-synced *Recently played* tracks. See the [visual `oauth_token` & `oauth_refresh_token` guide](docs/OAUTH_TOKEN_GUIDE.md) for all browsers.
- **English & Russian UI** — Instant live language switching in **Settings → Appearance** (English by default), including the system tray menu and relative timestamps.
- **Synced Lyrics** — On-demand [LRCLIB](https://lrclib.net) synced `.lrc` lyrics with SoundCloud title normalization, click-to-seek, and manual query editing.
- **Audio & 10-Band Equalizer** — Disk-cached streaming (`rodio` + `cpal`) supporting MP3, Ogg Opus, AAC HQ, and AES-128-CBC HLS streams, instant seek, 10-band parametric EQ with auto-headroom anti-clipping, output device switching, playback speed, and Windows SMTC media keys.
- **Direct SoundCloud Cookie Sign-In & Auto-Refresh** — Zero third-party OAuth gateways: sign in directly against `api-v2.soundcloud.com` with your browser `oauth_token` + `oauth_refresh_token` cookies (DevTools, Cookie-Editor JSON, or `Copy as cURL` — see the [illustrated guide](docs/OAUTH_TOKEN_GUIDE.md)) so sessions renew automatically instead of expiring after ~1 hour. RustCloud never reads browser cookie files on disk; credentials are sealed locally with Windows DPAPI.
- **100% Cloud Library & Playlists** — Zero local history or local playlist files: SoundCloud playlists (create, rename, reorder, delete), likes, following feed, listening history, and full artist profiles stay in sync with your SoundCloud account.
- **On-Demand Update Checker** — Check GitHub Releases from **Settings → Updates** with zero background polling.

## Installation (Windows)

Download from [**GitHub Releases**](https://github.com/wellymode/rustcloud/releases/latest):

1. **Installer (recommended):** Run `RustCloud-Setup-1.1.3.exe`.
   - Installs per-user into `%LOCALAPPDATA%\Programs\RustCloud` (no admin rights / UAC prompt required).
   - Creates Start Menu / Desktop shortcuts and registers a clean uninstaller in Windows **Apps & Features**.
2. **Portable:** Download standalone `rustcloud.exe`.
   - Create an empty `config.json` next to `rustcloud.exe` to store settings and audio cache inside the same folder.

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

# Build standalone native Windows installer (outputs dist/RustCloud-Setup-1.1.3.exe)
powershell -ExecutionPolicy Bypass -File installer\build-installer.ps1
```

---

## Русское описание

**RustCloud** — сверхлёгкий нативный SoundCloud-плеер для Windows, написанный полностью на Rust. Без Electron, без WebView2, с `0.0%` нагрузки на процессор в простое, прозрачным фоном без затуманивания текста, синхронизированными текстами песен и 10-полосным эквалайзером.

### Основные возможности

- **Минимальное потребление ОЗУ и ЦП** — нативный OpenGL-рендер (`egui` + `winit` + `glutin`) без холостой перерисовки; при сворачивании в трей выгружает GPU-текстуры и освобождает рабочую память (`K32EmptyWorkingSet`).
- **Прозрачность только фона** — ползунок *Window opacity* делает полупрозрачным только фон окна, а текст, иконки, обложки и элементы управления остаются на 100% чёткими и непрозрачными.
- **Оригинальная главная SoundCloud и облачная история** — загружает ваши реальные полки SoundCloud (*Get back to it*, *Mixed for you*, альбомы, миксы, треки и артистов) напрямую из `api-v2` по `oauth_token`, а также облачную историю прослушиваний. Подробная инструкция с картинками для всех браузеров — в [гайде по получению `oauth_token` и `oauth_refresh_token`](docs/OAUTH_TOKEN_GUIDE.md#как-получить-oauth_token-из-браузера).
- **Русская и английская локализация** — мгновенное переключение языка в **Настройки → Внешний вид** без перезапуска (включая системный трей и относительные даты).
- **Синхронизированные тексты песен (Lyrics)** — подтягивает таймкоды с [LRCLIB](https://lrclib.net), умеет перематывать трек по клику на строчку и позволяет вручную поправить запрос поиска текста.
- **Звук и 10-полосный эквалайзер** — потоковое воспроизведение с дисковым кешем (MP3, Ogg Opus, AAC HQ, HLS), быстрая перемотка, 10-полосный EQ с защитой от клиппинга, выбор аудиовыхода, скорость воспроизведения и поддержка медиа-клавиш Windows (SMTC).
- **Прямой вход через cookie SoundCloud с автообновлением сессии** — без сторонних OAuth-шлюзов: подключение напрямую к `api-v2.soundcloud.com` по паре `oauth_token` + `oauth_refresh_token` (из DevTools, JSON из Cookie-Editor или `Copy as cURL` по [пошаговому гайду с картинками](docs/OAUTH_TOKEN_GUIDE.md#как-получить-oauth_token-из-браузера)), чтобы сессия продлевалась автоматически, а не слетала через ~1 час. RustCloud не читает базы куки браузеров с диска; оба токена шифруются локально через Windows DPAPI.
- **Полностью облачная библиотека и плейлисты** — никаких локальных файлов истории или локальных плейлистов: плейлисты SoundCloud (создание, переименование, порядок треков, удаление), лайки, подписки, история прослушиваний и профили артистов синхронизированы с вашим аккаунтом SoundCloud.
- **Проверка обновлений** — кнопка **Check for updates** в *Settings → Updates* проверяет свежие релизы на GitHub строго по нажатию.

### Установка (Windows)

Скачайте нужный вариант со страницы [**Releases**](https://github.com/wellymode/rustcloud/releases/latest):

1. **Установщик (рекомендуется):** запустите `RustCloud-Setup-1.1.3.exe`.
   - Устанавливается в `%LOCALAPPDATA%\Programs\RustCloud` **без прав администратора (UAC)**.
   - Создаёт ярлыки в меню «Пуск» / на Рабочем столе и регистрирует чистое удаление в *Параметры Windows → Установленные приложения*.
2. **Портативная версия:** скачайте `rustcloud.exe` и запустите напрямую.
   - Чтобы хранить настройки и аудиокеш рядом с программой, создайте пустой файл `config.json` в одной папке с `rustcloud.exe`.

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

# Сборка установщика (dist\RustCloud-Setup-1.1.3.exe)
powershell -ExecutionPolicy Bypass -File installer\build-installer.ps1
```

---

## License & Attribution

Released under **GPL-3.0** (see [LICENSE](LICENSE)). Core SoundCloud API v2 and audio streaming architecture adapted from [MotlySCL](https://github.com/motly-suana/MotlySCL) (`GPL-3.0`). Lyrics powered by [LRCLIB](https://lrclib.net).
