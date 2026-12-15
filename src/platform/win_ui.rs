//! Lightweight native Windows UI helper for restoring/focusing an existing window
//! (e.g. from single-instance wake) with zero additional crates.

#[cfg(target_os = "windows")]
mod win {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW,
    };

    /// Restores and brings an existing window to the foreground (e.g. from single-instance wake).
    pub fn restore_and_focus_hwnd(hwnd: isize) {
        unsafe {
            let h = hwnd as HWND;
            ShowWindow(h, SW_SHOW);
            ShowWindow(h, SW_RESTORE);
            SetForegroundWindow(h);
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod stub {
    pub fn restore_and_focus_hwnd(_hwnd: isize) {}
}

#[cfg(not(target_os = "windows"))]
pub use stub::restore_and_focus_hwnd;
#[cfg(target_os = "windows")]
pub use win::restore_and_focus_hwnd;
