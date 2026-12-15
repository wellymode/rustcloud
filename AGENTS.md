# AGENTS.md — RustCloud Engineering & Operational Rules

These rules are mandatory for every AI agent and contributor working on **RustCloud**.

## 1. Git & GitHub Workflow (Mandatory Push)

- **Always commit and push to GitHub (`origin`)** at the end of every completed task after all checks and tests pass.
- Repository: public GitHub repository `wellymode/rustcloud` (`origin`, default branch `main`).
- Never leave completed, verified work uncommitted or unpushed unless the user explicitly instructs otherwise.
- Before committing, always inspect `git status` and `git diff --stat`:
  - **Never commit** `config.json`, `playlists.json`, `history.json`, `crash.log`, `cache/`, `target/`, OAuth tokens, cookies, or temporary files (`*.tmp.*`, `*.pdb`).
  - Keep commits atomic with clear, concise commit messages describing *what* changed and *why*.

## 2. Minimal System Resource Consumption (RAM & CPU)

RustCloud exists specifically to be an ultra-lightweight native SoundCloud player. Every change must protect its minimal RAM, VRAM, and CPU footprint:

- **Zero Idle CPU (`0.0%`):**
  - Never use `ControlFlow::Poll` or tight repaint loops. Always use `ControlFlow::Wait` / `ControlFlow::WaitUntil`.
  - Do not spawn periodic background timers for feeds, recommendations, profiles, or UI refreshes; fetch network data **strictly on demand** (user navigation or explicit Refresh).
  - When playing or buffering, keep repaint cadence modest (~180 ms tick); when paused and idle, emit **zero** repaints.
  - When hidden to the system tray, suppress all UI repaints so the UI thread parks in kernel `WaitMessage()`.
- **Minimal RAM & VRAM:**
  - Bound every in-memory cache and collection with explicit caps (`ArtworkCache` LRU, `lyrics_cache` LRU, `MAX_FEED_ITEMS`, `MAX_REC_PLAYLISTS`, `MAX_REC_TRACKS`, audio disk cache LRU).
  - Use compact artwork thumbnails (`-t200x200`) rather than full-resolution originals; never retain CPU-side RGBA buffers after GPU upload.
  - Release GPU textures and call `K32EmptyWorkingSet` (Windows) when hiding to tray.
  - Keep the Tokio runtime compact (`worker_threads(2)`, `max_blocking_threads(2)`, `512 KB` thread stack).
  - Do not introduce WebView2, Electron, bundled icon fonts, or heavy dependencies when native Win32/std/existing crates suffice.
  - Preserve release binary optimization settings (`opt-level = "z"`, `lto = true`, `codegen-units = 1`, `strip = true`).

## 3. UI Craft & Transparency Architecture

- **Design system:** Quiet obsidian-graphite studio aesthetic, strict 4px spacing grid, nested 2–4px radii, 1px hairline borders, unified 1.35px geometric vector icons in `src/ui/icons.rs`, sentence-case copy, zero emojis, zero neon glows or decorative gradients.
- **Background-only window translucency:**
  - Never use Win32 `WS_EX_LAYERED` / `LWA_ALPHA` whole-window opacity (it fades foreground text and artwork).
  - Always use per-pixel framebuffer alpha (`with_transparent(true)` + 8-bit alpha GL config + `[0.0, 0.0, 0.0, 0.0]` clear) with layered surface alphas in `Palette::tinted_with_opacity`, keeping foreground text, icons, controls, and cover artwork **100% opaque**.
  - Never double-premultiply `Color32`: always convert via `to_srgba_unmultiplied()` (e.g., `theme::with_alpha` / `theme::scale_alpha`).

## 4. Verification Gate Before Pushing

Before every commit & push, run and confirm:

```powershell
cargo test
cargo check --all-targets
```

- All unit tests must pass (`0 failed`).
- Zero new compiler warnings (`dead_code`, unused imports, etc.).
- Add or update unit tests whenever modifying config parsing, API parsing, palette math, or playback/playlist logic.
