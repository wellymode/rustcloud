# RustCloud

Minimalist pure-native Rust SoundCloud player — zero WebView2, zero Electron, sharp-edged `#000000` UI, synced LRCLIB lyrics, and ultra-low RAM footprint.

## Architecture

- **Core engine & SoundCloud API v2** adapted from [MotlySCL](https://github.com/motly-suana/MotlySCL) (`GPL-3.0`):
  - `src/api/` — SoundCloud API v2, `client_id` auto-scraping, Browser OAuth Allow, Firefox/Zen cookie import, manual `oauth_token`, MP3 / Ogg Opus / AAC HQ / AES-128-CBC HLS streaming.
  - `src/audio/` — Disk-cached streaming engine (`rodio` + `cpal`), lock-free pre-append async seek, headless tray playback controller, Windows SMTC media keys, 10-band EQ ready to wire up.
  - `src/platform/` — Zero-spin OpenGL + `winit` runner (`ControlFlow::Wait`/`WaitUntil` only), GPU texture release & `K32EmptyWorkingSet` on tray hide, Windows DPAPI token encryption, System Tray.
- **Lyrics (`src/lyrics/`)** — Async [LRCLIB](https://lrclib.net) client with SoundCloud title/repost cleaner (`Artist - Title`, stripping `(Official Audio)`, `[prod. ...]`, etc.), synced LRC timestamp parser, click-to-seek, bounded LRU cache, and manual query override.
- **Minimalist Black Sharp UI (`src/ui/`)** — Pure `#000000` canvas, `0px` corners, crisp `1px` borders, custom geometric vector icons, system fonts (`Segoe UI` + `Consolas`) with built-in egui TTF buffers dropped to minimize RAM.

## Build & Run

```powershell
cargo test
cargo build --release
```

Binary: `target/release/rustcloud.exe` (create an empty `config.json` beside the `.exe` for portable mode).

## Shortcuts

- `Space` — Play / Pause
- `Ctrl + F` — Focus Search
- `Ctrl + L` — Toggle Lyrics panel
- `Ctrl + Left` / `Ctrl + Right` — Previous / Next track
- `Esc` — Back from playlist detail

## License

Released under **GPL-3.0** (see [LICENSE](LICENSE)), preserving attribution to MotlySCL's backend engine.
