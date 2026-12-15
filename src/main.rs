#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod api;
mod artwork;
mod audio;
mod config;
mod history;
mod lyrics;
mod models;
mod platform;
mod playlists;
mod ui;

use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

const APP_ICON_PNG: &[u8] = include_bytes!("../assets/icon.png");

fn load_window_icon() -> Option<(Vec<u8>, u32, u32)> {
    let decoded = image::load_from_memory(APP_ICON_PNG).ok()?;
    let small = image::imageops::resize(
        &decoded.to_rgba8(),
        64,
        64,
        image::imageops::FilterType::Triangle,
    );
    Some((small.into_raw(), 64, 64))
}

fn install_panic_logger(log_path: PathBuf) {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let tname = thread.name().unwrap_or("unnamed");
        let loc = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".to_string());
        let msg = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "non-string panic payload".to_string()
        };
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        if let Some(parent) = log_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
        {
            let _ = writeln!(file, "[{ts}] PANIC on thread '{tname}' at {loc}: {msg}");
        }
        prev(info);
    }));
}

fn main() -> Result<(), String> {
    // Prevent duplicate RustCloud processes / tray icons; wakes existing instance if already running.
    let Some(single_instance) = platform::SingleInstanceGuard::acquire() else {
        return Ok(());
    };
    let single_instance = Arc::new(single_instance);

    let (cfg_path, cache_dir) = config::resolve_app_paths();
    let log_path = cfg_path
        .parent()
        .map(|p| p.join("crash.log"))
        .unwrap_or_else(|| PathBuf::from("crash.log"));
    install_panic_logger(log_path);

    let cfg = config::AppConfig::load_from(&cfg_path);

    // Compact Tokio pools (512 KB stack per worker cuts virtual/RSS footprint).
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(2)
        .thread_stack_size(512 * 1024)
        .enable_all()
        .build()
        .expect("failed to build Tokio runtime");

    let win_cfg = platform::NativeWindowConfig {
        title: "RustCloud".to_string(),
        inner_size: [1160.0, 740.0],
        min_inner_size: [740.0, 480.0],
        decorations: !cfg!(target_os = "windows"),
        icon_rgba: load_window_icon(),
    };

    let rt_handle = rt.handle().clone();
    let window_hidden = Arc::new(AtomicBool::new(false));
    let hidden_flag = window_hidden.clone();
    let guard_for_wake = single_instance.clone();

    let res = platform::run_native_app(
        win_cfg,
        window_hidden,
        Box::new(move |egui_ctx, window, wake_tray| {
            let hwnd_opt = extract_hwnd_main(window);
            let wake_cb = wake_tray.clone();
            guard_for_wake.start_wake_listener(Arc::new(move || {
                if let Some(hwnd) = hwnd_opt {
                    platform::restore_and_focus_hwnd(hwnd);
                }
                wake_cb();
            }));
            Box::new(ui::RustCloudApp::new(
                egui_ctx,
                window,
                hidden_flag,
                wake_tray,
                rt_handle,
                cfg_path,
                cache_dir,
                cfg,
            ))
        }),
    );
    drop(single_instance);
    res
}

#[cfg(target_os = "windows")]
fn extract_hwnd_main(window: &winit::window::Window) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

#[cfg(not(target_os = "windows"))]
fn extract_hwnd_main(_window: &winit::window::Window) -> Option<isize> {
    None
}
