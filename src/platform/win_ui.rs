//! Lightweight native Windows UI helpers (window restore/focus and DWM frosted-glass
//! backdrop blur) with zero additional crates.

/// Native compositor state for the top-level window background.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowBackdropMode {
    /// 100% opaque window: no blur and no extended glass frame.
    Opaque,
    /// Translucent background without blur (per-pixel framebuffer alpha only).
    TransparentOnly,
    /// Translucent background with native frosted-glass blur (Win11 Acrylic / Win10 fallback).
    FrostedBlur,
}

/// Returns `true` when `window_opacity` enables translucent background surfaces.
pub fn is_translucent_opacity(window_opacity: f32) -> bool {
    window_opacity.is_finite()
        && window_opacity.clamp(crate::config::MIN_WINDOW_OPACITY, 1.0) < 0.995
}

/// Resolves the desired compositor backdrop mode from opacity and blur preference.
pub fn resolve_backdrop_mode(window_opacity: f32, backdrop_blur: bool) -> WindowBackdropMode {
    if !is_translucent_opacity(window_opacity) {
        WindowBackdropMode::Opaque
    } else if backdrop_blur {
        WindowBackdropMode::FrostedBlur
    } else {
        WindowBackdropMode::TransparentOnly
    }
}

#[cfg(target_os = "windows")]
mod win {
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::ptr::null_mut;

    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::Graphics::Dwm::{
        DwmEnableBlurBehindWindow, DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
        DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE,
        DWMWA_USE_IMMERSIVE_DARK_MODE, DWM_BB_BLURREGION, DWM_BB_ENABLE, DWM_BLURBEHIND,
    };
    use windows_sys::Win32::Graphics::Gdi::{CreateRectRgn, DeleteObject};
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    use windows_sys::Win32::UI::Controls::MARGINS;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SetForegroundWindow, SetWindowPos, ShowWindow, SWP_FRAMECHANGED, SWP_NOACTIVATE,
        SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_RESTORE, SW_SHOW,
    };

    use super::WindowBackdropMode;

    const WCA_ACCENT_POLICY: u32 = 19;
    const ACCENT_DISABLED: u32 = 0;
    const ACCENT_ENABLE_BLURBEHIND: u32 = 3;
    const ACCENT_ENABLE_ACRYLICBLURBEHIND: u32 = 4;

    /// Minimal 1/255 alpha tint (ABGR) so Windows 10 activates Acrylic blur while letting
    /// RustCloud's own layered `Palette` control the exact darkness and cover-art tint.
    const WIN10_ACRYLIC_MIN_TINT_ABGR: u32 = 0x0109_090B;

    #[repr(C)]
    struct AccentPolicy {
        accent_state: u32,
        accent_flags: u32,
        gradient_color: u32,
        animation_id: u32,
    }

    #[repr(C)]
    struct WindowCompositionAttribData {
        attrib: u32,
        pv_data: *mut c_void,
        cb_data: usize,
    }

    type SetWindowCompositionAttributeFn =
        unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> i32;

    unsafe fn set_composition_accent(
        hwnd: HWND,
        accent_state: u32,
        accent_flags: u32,
        gradient_color: u32,
    ) -> bool {
        let user32 = GetModuleHandleA(b"user32.dll\0".as_ptr());
        if user32.is_null() {
            return false;
        }
        let proc = GetProcAddress(user32, b"SetWindowCompositionAttribute\0".as_ptr());
        let Some(proc_fn) = proc else {
            return false;
        };
        let func: SetWindowCompositionAttributeFn = std::mem::transmute(proc_fn);
        let mut policy = AccentPolicy {
            accent_state,
            accent_flags,
            gradient_color,
            animation_id: 0,
        };
        let mut data = WindowCompositionAttribData {
            attrib: WCA_ACCENT_POLICY,
            pv_data: (&mut policy as *mut AccentPolicy).cast::<c_void>(),
            cb_data: size_of::<AccentPolicy>(),
        };
        func(hwnd, &mut data) != 0
    }

    unsafe fn set_legacy_transparent_region(hwnd: HWND, enabled: bool) {
        if enabled {
            let region = CreateRectRgn(0, 0, -1, -1);
            let bb = DWM_BLURBEHIND {
                dwFlags: DWM_BB_ENABLE | DWM_BB_BLURREGION,
                fEnable: 1,
                hRgnBlur: region,
                fTransitionOnMaximized: 0,
            };
            let _ = DwmEnableBlurBehindWindow(hwnd, &bb);
            if !region.is_null() {
                let _ = DeleteObject(region);
            }
        } else {
            let bb = DWM_BLURBEHIND {
                dwFlags: DWM_BB_ENABLE,
                fEnable: 0,
                hRgnBlur: null_mut(),
                fTransitionOnMaximized: 0,
            };
            let _ = DwmEnableBlurBehindWindow(hwnd, &bb);
        }
    }

    /// Ensures the window uses dark-mode DWM chrome (dark backdrop material, dark frame).
    pub fn apply_dark_mode_chrome(hwnd: isize) {
        if hwnd == 0 {
            return;
        }
        unsafe {
            let h = hwnd as HWND;
            let dark: i32 = 1;
            let _ = DwmSetWindowAttribute(
                h,
                DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                (&dark as *const i32).cast::<c_void>(),
                size_of::<i32>() as u32,
            );
        }
    }

    /// Applies one of the 3 clean DWM window backdrop states (`Opaque`, `TransparentOnly`,
    /// or `FrostedBlur`).
    ///
    /// - `FrostedBlur` on Windows 11 (22H2+, Build 22621+): uses official
    ///   `DWMWA_SYSTEMBACKDROP_TYPE` (`DWMSBT_TRANSIENTWINDOW` Desktop Acrylic) with
    ///   `DwmExtendFrameIntoClientArea(-1)` for smooth hardware-accelerated frosted glass.
    /// - `FrostedBlur` on Windows 10 / earlier Windows 11: falls back to
    ///   `SetWindowCompositionAttribute` (`ACCENT_ENABLE_ACRYLICBLURBEHIND`, then
    ///   `ACCENT_ENABLE_BLURBEHIND`).
    /// - `TransparentOnly`: disables blur/backdrop while preserving per-pixel framebuffer alpha.
    /// - `Opaque`: disables all backdrop blur and extended glass margins.
    pub fn set_window_backdrop_mode(hwnd: isize, mode: WindowBackdropMode) {
        if hwnd == 0 {
            return;
        }
        unsafe {
            let h = hwnd as HWND;
            apply_dark_mode_chrome(hwnd);

            let no_margins = MARGINS {
                cxLeftWidth: 0,
                cxRightWidth: 0,
                cyTopHeight: 0,
                cyBottomHeight: 0,
            };

            match mode {
                WindowBackdropMode::FrostedBlur => {
                    // Clear winit's legacy empty-region DwmEnableBlurBehindWindow before applying
                    // Windows 11 system backdrop so DWM does not receive conflicting instructions.
                    set_legacy_transparent_region(h, false);
                    let full_glass = MARGINS {
                        cxLeftWidth: -1,
                        cxRightWidth: -1,
                        cyTopHeight: -1,
                        cyBottomHeight: -1,
                    };
                    let _ = DwmExtendFrameIntoClientArea(h, &full_glass);

                    let backdrop = DWMSBT_TRANSIENTWINDOW;
                    let hr = DwmSetWindowAttribute(
                        h,
                        DWMWA_SYSTEMBACKDROP_TYPE as u32,
                        (&backdrop as *const i32).cast::<c_void>(),
                        size_of::<i32>() as u32,
                    );

                    if hr < 0 {
                        // Fallback for Windows 10 / Windows 11 < 22621.
                        let _ = DwmExtendFrameIntoClientArea(h, &no_margins);
                        set_legacy_transparent_region(h, true);
                        if !set_composition_accent(
                            h,
                            ACCENT_ENABLE_ACRYLICBLURBEHIND,
                            0,
                            WIN10_ACRYLIC_MIN_TINT_ABGR,
                        ) {
                            let _ = set_composition_accent(h, ACCENT_ENABLE_BLURBEHIND, 0, 0);
                        }
                    }
                }
                WindowBackdropMode::TransparentOnly => {
                    let backdrop = DWMSBT_NONE;
                    let hr = DwmSetWindowAttribute(
                        h,
                        DWMWA_SYSTEMBACKDROP_TYPE as u32,
                        (&backdrop as *const i32).cast::<c_void>(),
                        size_of::<i32>() as u32,
                    );
                    let _ = DwmExtendFrameIntoClientArea(h, &no_margins);
                    if hr < 0 {
                        let _ = set_composition_accent(h, ACCENT_DISABLED, 0, 0);
                    }
                    // Restore empty-region blur-behind so WGL framebuffer alpha composites cleanly.
                    set_legacy_transparent_region(h, true);
                }
                WindowBackdropMode::Opaque => {
                    let backdrop = DWMSBT_NONE;
                    let hr = DwmSetWindowAttribute(
                        h,
                        DWMWA_SYSTEMBACKDROP_TYPE as u32,
                        (&backdrop as *const i32).cast::<c_void>(),
                        size_of::<i32>() as u32,
                    );
                    let _ = DwmExtendFrameIntoClientArea(h, &no_margins);
                    set_legacy_transparent_region(h, false);
                    if hr < 0 {
                        let _ = set_composition_accent(h, ACCENT_DISABLED, 0, 0);
                    }
                }
            }

            let _ = SetWindowPos(
                h,
                null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }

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
    use super::WindowBackdropMode;

    pub fn apply_dark_mode_chrome(_hwnd: isize) {}
    pub fn set_window_backdrop_mode(_hwnd: isize, _mode: WindowBackdropMode) {}
    pub fn restore_and_focus_hwnd(_hwnd: isize) {}
}

#[cfg(not(target_os = "windows"))]
pub use stub::{apply_dark_mode_chrome, restore_and_focus_hwnd, set_window_backdrop_mode};
#[cfg(target_os = "windows")]
pub use win::{apply_dark_mode_chrome, restore_and_focus_hwnd, set_window_backdrop_mode};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backdrop_mode_resolves_opaque_transparent_and_frosted_blur() {
        assert_eq!(resolve_backdrop_mode(1.0, true), WindowBackdropMode::Opaque);
        assert_eq!(resolve_backdrop_mode(1.0, false), WindowBackdropMode::Opaque);
        assert_eq!(
            resolve_backdrop_mode(0.995, true),
            WindowBackdropMode::Opaque
        );
        assert_eq!(
            resolve_backdrop_mode(f32::NAN, true),
            WindowBackdropMode::Opaque
        );
        assert_eq!(
            resolve_backdrop_mode(0.75, true),
            WindowBackdropMode::FrostedBlur
        );
        assert_eq!(
            resolve_backdrop_mode(0.75, false),
            WindowBackdropMode::TransparentOnly
        );
        assert_eq!(
            resolve_backdrop_mode(crate::config::MIN_WINDOW_OPACITY, true),
            WindowBackdropMode::FrostedBlur
        );
    }

    #[test]
    fn null_hwnd_backdrop_calls_are_safe_noops() {
        apply_dark_mode_chrome(0);
        set_window_backdrop_mode(0, WindowBackdropMode::FrostedBlur);
        set_window_backdrop_mode(0, WindowBackdropMode::TransparentOnly);
        set_window_backdrop_mode(0, WindowBackdropMode::Opaque);
    }
}
