use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
#[cfg(target_os = "windows")]
use std::sync::Mutex;

use crossbeam_channel::Sender;

use crate::audio::headless::BgAction;
use crate::config::Language;
use crate::i18n::tr;

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    HideRequested,
    ShowRequested,
    PlayPause,
    Next,
    Previous,
    Quit,
}

#[cfg(target_os = "windows")]
mod win {
    use super::*;
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        PostMessageW, SetForegroundWindow, ShowWindow, SW_HIDE, SW_RESTORE, SW_SHOW, WM_CLOSE,
    };

    const ICON_PNG: &[u8] = include_bytes!("../../assets/icon.png");

    pub struct TrayController {
        tray: TrayIcon,
        item_toggle: MenuItem,
        item_play: MenuItem,
        item_next: MenuItem,
        item_prev: MenuItem,
        item_quit: MenuItem,
        hwnd: isize,
        hidden: Arc<AtomicBool>,
        quit_flag: Arc<AtomicBool>,
        bg_tx: Arc<Mutex<Option<Sender<BgAction>>>>,
        last_tooltip: Mutex<String>,
        last_playing: AtomicBool,
        lang: Mutex<Language>,
    }

    impl TrayController {
        pub fn init(
            hwnd: Option<isize>,
            action_tx: Sender<TrayAction>,
            hidden: Arc<AtomicBool>,
            wake_tray: Arc<dyn Fn() + Send + Sync>,
            lang: Language,
        ) -> Option<Self> {
            let hwnd = hwnd?;
            let decoded = image::load_from_memory(ICON_PNG).ok()?;
            let resized = image::imageops::resize(
                &decoded.to_rgba8(),
                32,
                32,
                image::imageops::FilterType::Triangle,
            );
            let icon = Icon::from_rgba(resized.into_raw(), 32, 32).ok()?;

            let menu = Menu::new();
            let item_toggle = MenuItem::new(tr(lang, "Hide Window", "Скрыть окно"), true, None);
            let item_play = MenuItem::new(
                tr(lang, "Play / Pause", "Воспроизвести / Пауза"),
                true,
                None,
            );
            let item_next = MenuItem::new(tr(lang, "Next Track", "Следующий трек"), true, None);
            let item_prev =
                MenuItem::new(tr(lang, "Previous Track", "Предыдущий трек"), true, None);
            let item_quit = MenuItem::new(tr(lang, "Quit", "Выход"), true, None);

            let id_toggle = item_toggle.id().clone();
            let id_play = item_play.id().clone();
            let id_next = item_next.id().clone();
            let id_prev = item_prev.id().clone();
            let id_quit = item_quit.id().clone();

            let _ = menu.append(&item_toggle);
            let _ = menu.append(&PredefinedMenuItem::separator());
            let _ = menu.append(&item_play);
            let _ = menu.append(&item_next);
            let _ = menu.append(&item_prev);
            let _ = menu.append(&PredefinedMenuItem::separator());
            let _ = menu.append(&item_quit);

            let tray = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_tooltip("RustCloud")
                .with_icon(icon)
                .with_menu_on_left_click(false)
                .build()
                .ok()?;

            let quit_flag = Arc::new(AtomicBool::new(false));
            let bg_tx: Arc<Mutex<Option<Sender<BgAction>>>> = Arc::new(Mutex::new(None));

            let hid_click = hidden.clone();
            let tx_click = action_tx.clone();
            let wake_click = wake_tray.clone();
            TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = event
                {
                    if hid_click.load(Ordering::Acquire) {
                        show_hwnd(hwnd, &hid_click);
                        let _ = tx_click.send(TrayAction::ShowRequested);
                        wake_click();
                    } else {
                        let _ = tx_click.send(TrayAction::HideRequested);
                        wake_click();
                    }
                }
            }));

            let hid_menu = hidden.clone();
            let quit_menu = quit_flag.clone();
            let bg_menu = bg_tx.clone();
            let wake_menu = wake_tray;
            MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
                if event.id == id_toggle {
                    if hid_menu.load(Ordering::Acquire) {
                        show_hwnd(hwnd, &hid_menu);
                        let _ = action_tx.send(TrayAction::ShowRequested);
                        wake_menu();
                    } else {
                        let _ = action_tx.send(TrayAction::HideRequested);
                        wake_menu();
                    }
                } else if event.id == id_play {
                    if hid_menu.load(Ordering::Acquire) {
                        if let Some(ref tx) = *bg_menu.lock().unwrap_or_else(|e| e.into_inner()) {
                            let _ = tx.send(BgAction::Toggle);
                        }
                    } else {
                        let _ = action_tx.send(TrayAction::PlayPause);
                        wake_menu();
                    }
                } else if event.id == id_next {
                    if hid_menu.load(Ordering::Acquire) {
                        if let Some(ref tx) = *bg_menu.lock().unwrap_or_else(|e| e.into_inner()) {
                            let _ = tx.send(BgAction::Next);
                        }
                    } else {
                        let _ = action_tx.send(TrayAction::Next);
                        wake_menu();
                    }
                } else if event.id == id_prev {
                    if hid_menu.load(Ordering::Acquire) {
                        if let Some(ref tx) = *bg_menu.lock().unwrap_or_else(|e| e.into_inner()) {
                            let _ = tx.send(BgAction::Previous);
                        }
                    } else {
                        let _ = action_tx.send(TrayAction::Previous);
                        wake_menu();
                    }
                } else if event.id == id_quit {
                    quit_menu.store(true, Ordering::Release);
                    let _ = action_tx.send(TrayAction::Quit);
                    hid_menu.store(false, Ordering::Release);
                    unsafe {
                        ShowWindow(hwnd as HWND, SW_SHOW);
                        PostMessageW(hwnd as HWND, WM_CLOSE, 0, 0);
                    }
                    wake_menu();
                }
            }));

            Some(Self {
                tray,
                item_toggle,
                item_play,
                item_next,
                item_prev,
                item_quit,
                hwnd,
                hidden,
                quit_flag,
                bg_tx,
                last_tooltip: Mutex::new("RustCloud".to_string()),
                last_playing: AtomicBool::new(false),
                lang: Mutex::new(lang),
            })
        }

        pub fn set_language(&self, lang: Language) {
            *self.lang.lock().unwrap_or_else(|e| e.into_inner()) = lang;
            let is_hidden = self.hidden.load(Ordering::Acquire);
            self.item_toggle.set_text(if is_hidden {
                tr(lang, "Show Window", "Показать окно")
            } else {
                tr(lang, "Hide Window", "Скрыть окно")
            });
            let playing = self.last_playing.load(Ordering::Relaxed);
            self.item_play.set_text(if playing {
                tr(lang, "Pause", "Пауза")
            } else {
                tr(lang, "Play", "Воспроизвести")
            });
            self.item_next
                .set_text(tr(lang, "Next Track", "Следующий трек"));
            self.item_prev
                .set_text(tr(lang, "Previous Track", "Предыдущий трек"));
            self.item_quit.set_text(tr(lang, "Quit", "Выход"));
        }

        pub fn attach_headless_tx(&self, tx: Sender<BgAction>) {
            *self.bg_tx.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
        }

        pub fn hide_now(&self) {
            self.hidden.store(true, Ordering::Release);
            let lang = *self.lang.lock().unwrap_or_else(|e| e.into_inner());
            self.item_toggle
                .set_text(tr(lang, "Show Window", "Показать окно"));
            unsafe {
                ShowWindow(self.hwnd as HWND, SW_HIDE);
            }
        }

        pub fn mark_shown(&self) {
            let lang = *self.lang.lock().unwrap_or_else(|e| e.into_inner());
            self.item_toggle
                .set_text(tr(lang, "Hide Window", "Скрыть окно"));
        }

        pub fn quit_requested(&self) -> bool {
            self.quit_flag.load(Ordering::Acquire)
        }

        pub fn update_now_playing(&self, track: Option<(&str, &str)>, playing: bool) {
            let prev_playing = self.last_playing.swap(playing, Ordering::Relaxed);
            if prev_playing != playing {
                let lang = *self.lang.lock().unwrap_or_else(|e| e.into_inner());
                self.item_play.set_text(if playing {
                    tr(lang, "Pause", "Пауза")
                } else {
                    tr(lang, "Play", "Воспроизвести")
                });
            }
            let next_tip = match track {
                Some((title, artist)) if !artist.is_empty() => {
                    truncate_win_tooltip(&format!("RustCloud — {title} ({artist})"))
                }
                Some((title, _)) => truncate_win_tooltip(&format!("RustCloud — {title}")),
                None => "RustCloud".to_string(),
            };
            let mut guard = self.last_tooltip.lock().unwrap_or_else(|e| e.into_inner());
            if *guard != next_tip {
                *guard = next_tip.clone();
                let _ = self.tray.set_tooltip(Some(next_tip));
            }
        }
    }

    fn show_hwnd(hwnd: isize, hidden: &AtomicBool) {
        hidden.store(false, Ordering::Release);
        unsafe {
            ShowWindow(hwnd as HWND, SW_SHOW);
            ShowWindow(hwnd as HWND, SW_RESTORE);
            SetForegroundWindow(hwnd as HWND);
        }
    }

    fn truncate_win_tooltip(s: &str) -> String {
        let mut out = String::new();
        let mut units = 0usize;
        for ch in s.chars() {
            let u = ch.len_utf16();
            if units + u > 124 {
                out.push('…');
                break;
            }
            out.push(ch);
            units += u;
        }
        out
    }
}

#[cfg(not(target_os = "windows"))]
mod stub {
    use super::*;

    pub struct TrayController {
        hidden: Arc<AtomicBool>,
        quit_flag: Arc<AtomicBool>,
    }

    impl TrayController {
        pub fn init(
            _hwnd: Option<isize>,
            _action_tx: Sender<TrayAction>,
            hidden: Arc<AtomicBool>,
            _repaint: Arc<dyn Fn() + Send + Sync>,
            _lang: Language,
        ) -> Option<Self> {
            Some(Self {
                hidden,
                quit_flag: Arc::new(AtomicBool::new(false)),
            })
        }

        pub fn set_language(&self, _lang: Language) {}

        pub fn attach_headless_tx(&self, _tx: Sender<BgAction>) {}

        pub fn hide_now(&self) {
            self.hidden.store(true, Ordering::Release);
        }

        pub fn mark_shown(&self) {}

        pub fn quit_requested(&self) -> bool {
            self.quit_flag.load(Ordering::Acquire)
        }

        pub fn update_now_playing(&self, _track: Option<(&str, &str)>, _playing: bool) {}
    }
}

#[cfg(not(target_os = "windows"))]
pub use stub::TrayController;
#[cfg(target_os = "windows")]
pub use win::TrayController;
