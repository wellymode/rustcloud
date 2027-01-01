# RustCloud

**Ultra-lightweight native Windows SoundCloud player written in pure Rust** — zero Electron, zero WebView2, `0.0%` idle CPU, background-only translucency, Russian & English localization, synced lyrics, 10-band equalizer, and native SoundCloud Home shelves.

[Download Latest Release (v1.2.1-beta)](https://github.com/wellymode/rustcloud/releases/latest) · [Stable (v1.2.0)](https://github.com/wellymode/rustcloud/releases/tag/v1.2.0) · [Signing in](docs/OAUTH_TOKEN_GUIDE.md) · [Русское описание](#русское-описание)

---

## Features

- **Minimal RAM & CPU footprint** — Native OpenGL (`egui` + `winit` + `glutin`) with event-driven `ControlFlow::Wait` / `WaitUntil`, `0.0%` idle CPU, bounded LRU caches, GPU texture release and `K32EmptyWorkingSet` RAM trimming when minimized to the system tray.
- **Background-only window translucency** — Per-pixel framebuffer alpha lets you dial window opacity down while keeping text, icons, controls, and cover artwork 100% crisp and opaque.
- **Native SoundCloud Home & Cloud History** — Loads your SoundCloud shelves (*Get back to it*, *Mixed for you*, albums, mixes, tracks, and artists) and *Recently played* through the OAuth gateway you signed in with.
- **English & Russian UI** — Instant live language switching in **Settings → Appearance** (English by default), including the system tray menu and relative timestamps.
- **Synced Lyrics** — On-demand [LRCLIB](https://lrclib.net) synced `.lrc` lyrics with SoundCloud title normalization, click-to-seek, and manual query editing.
- **Audio & 10-Band Equalizer** — Disk-cached streaming (`rodio` + `cpal`) supporting MP3, Ogg Opus, AAC HQ, and AES-128-CBC HLS streams, instant seek, 10-band parametric EQ with auto-headroom anti-clipping, output device switching, playback speed, and Windows SMTC media keys.
- **Browser Sign-In (OAuth 2.1)** — Click **Sign in** and allow access on soundcloud.com; there are no cookies or tokens to copy. Sign-in goes through a third-party gateway (`motlysuana.org` by default) that holds the SoundCloud token; RustCloud keeps only a session ID, sealed with Windows DPAPI. See [Signing in](docs/OAUTH_TOKEN_GUIDE.md).
- **Direct Sign-In (v1.2.1-beta)** — Sign in without a gateway: a separate browser window opens for soundcloud.com and closes by itself. The session stays on your computer, sealed with Windows DPAPI, and is renewed right before a request that needs it. This is unofficial and still being tested. See [Direct sign-in](docs/OAUTH_TOKEN_GUIDE.md#direct-sign-in-beta).
- **Cloud Library & Playlists** — No local history or playlist files: likes, follows, playlists, and the following feed come from your SoundCloud account. What is available depends on the gateway: `motlysuana.org` has the feed, mixes, and history but read-only playlists; `api.scdinternal.site` can create, edit, and save playlists but has no mixes or history, and its feed leaves out reposts.
- **On-Demand Update Checker** — Check GitHub Releases from **Settings → Updates** with zero background polling.

## Installation (Windows)

Download from [**GitHub Releases**](https://github.com/wellymode/rustcloud/releases/latest):

1. **Installer (recommended):** Run `RustCloud-Setup-1.2.1-beta.exe`.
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

# Build standalone native Windows installer (outputs dist/RustCloud-Setup-1.2.1-beta.exe)
powershell -ExecutionPolicy Bypass -File installer\build-installer.ps1
```

---

## Русское описание

**RustCloud** — сверхлёгкий нативный SoundCloud-плеер для Windows, написанный полностью на Rust. Без Electron, без WebView2, с `0.0%` нагрузки на процессор в простое, прозрачным фоном без затуманивания текста, синхронизированными текстами песен и 10-полосным эквалайзером.

### Основные возможности

- **Минимальное потребление ОЗУ и ЦП** — нативный OpenGL-рендер (`egui` + `winit` + `glutin`) без холостой перерисовки; при сворачивании в трей выгружает GPU-текстуры и освобождает рабочую память (`K32EmptyWorkingSet`).
- **Прозрачность только фона** — ползунок *Window opacity* делает полупрозрачным только фон окна, а текст, иконки, обложки и элементы управления остаются на 100% чёткими и непрозрачными.
- **Главная SoundCloud и облачная история** — загружает ваши полки SoundCloud (*Get back to it*, *Mixed for you*, альбомы, миксы, треки и артистов) и историю прослушиваний через OAuth-шлюз, с которым вы вошли.
- **Русская и английская локализация** — мгновенное переключение языка в **Настройки → Внешний вид** без перезапуска (включая системный трей и относительные даты).
- **Синхронизированные тексты песен (Lyrics)** — подтягивает таймкоды с [LRCLIB](https://lrclib.net), умеет перематывать трек по клику на строчку и позволяет вручную поправить запрос поиска текста.
- **Звук и 10-полосный эквалайзер** — потоковое воспроизведение с дисковым кешем (MP3, Ogg Opus, AAC HQ, HLS), быстрая перемотка, 10-полосный EQ с защитой от клиппинга, выбор аудиовыхода, скорость воспроизведения и поддержка медиа-клавиш Windows (SMTC).
- **Вход через браузер (OAuth 2.1)** — нажмите **«Войти»** и разрешите доступ на soundcloud.com; копировать куки и токены не нужно. Вход идёт через сторонний шлюз (по умолчанию `motlysuana.org`), который хранит токен SoundCloud; RustCloud хранит только идентификатор сессии, зашифрованный через Windows DPAPI. Подробнее — [Вход в аккаунт](docs/OAUTH_TOKEN_GUIDE.md#вход-в-аккаунт).
- **Вход напрямую (v1.2.1-beta)** — вход без шлюза: для soundcloud.com открывается отдельное окно браузера и само закрывается. Сессия хранится на вашем компьютере, зашифрована через Windows DPAPI и продлевается прямо перед запросом, которому она нужна. Способ неофициальный и пока проверяется. Подробнее — [Вход напрямую](docs/OAUTH_TOKEN_GUIDE.md#вход-напрямую-бета).
- **Облачная библиотека и плейлисты** — без локальных файлов истории и плейлистов: лайки, подписки, плейлисты и лента берутся из вашего аккаунта SoundCloud. Набор функций зависит от шлюза: у `motlysuana.org` есть лента, миксы и история, но плейлисты только для чтения; `api.scdinternal.site` умеет создавать, менять и сохранять плейлисты, но без миксов и истории, а лента там без репостов.
- **Проверка обновлений** — кнопка **Check for updates** в *Settings → Updates* проверяет свежие релизы на GitHub строго по нажатию.

### Установка (Windows)

Скачайте нужный вариант со страницы [**Releases**](https://github.com/wellymode/rustcloud/releases/latest):

1. **Установщик (рекомендуется):** запустите `RustCloud-Setup-1.2.1-beta.exe`.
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

# Сборка установщика (dist\RustCloud-Setup-1.2.1-beta.exe)
powershell -ExecutionPolicy Bypass -File installer\build-installer.ps1
```

---

## License & Attribution

Released under **GPL-3.0** (see [LICENSE](LICENSE)). Core SoundCloud API v2 and audio streaming architecture adapted from [MotlySCL](https://github.com/motly-suana/MotlySCL) (`GPL-3.0`). Lyrics powered by [LRCLIB](https://lrclib.net).
