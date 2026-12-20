pub mod runner;
pub mod secrets;
pub mod single_instance;
pub mod tray;
pub mod win_ui;

pub use runner::{run_native_app, NativeApp, NativeWindowConfig};
pub use single_instance::SingleInstanceGuard;
pub use tray::{TrayAction, TrayController};
pub use win_ui::{
    apply_dark_mode_chrome, is_system_transparency_enabled, is_translucent_opacity,
    pick_save_track_path, resolve_effective_backdrop_mode, restore_and_focus_hwnd,
    set_window_backdrop_mode, SaveDialogSelection, WindowBackdropMode,
};
