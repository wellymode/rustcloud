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

/// Resolves the actual compositor backdrop mode, gracefully falling back to
/// `TransparentOnly` when the OS has transparency effects disabled (preventing Windows DWM
/// from replacing the translucent background with a flat opaque gray slab).
pub fn resolve_effective_backdrop_mode(
    window_opacity: f32,
    backdrop_blur: bool,
    system_transparency_enabled: bool,
) -> WindowBackdropMode {
    if !is_translucent_opacity(window_opacity) {
        WindowBackdropMode::Opaque
    } else if backdrop_blur && system_transparency_enabled {
        WindowBackdropMode::FrostedBlur
    } else {
        WindowBackdropMode::TransparentOnly
    }
}

/// Opens the OS settings page where system transparency effects can be toggled.
pub fn open_system_transparency_settings() {
    #[cfg(target_os = "windows")]
    {
        let _ = webbrowser::open("ms-settings:personalization-colors");
    }
}

#[cfg(target_os = "windows")]
mod win {
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::ptr::null_mut;

    use windows_sys::Win32::Foundation::{ERROR_SUCCESS, HWND};
    use windows_sys::Win32::Graphics::Dwm::{
        DwmEnableBlurBehindWindow, DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
        DWMSBT_NONE, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWM_BB_BLURREGION,
        DWM_BB_ENABLE, DWM_BLURBEHIND,
    };
    use windows_sys::Win32::Graphics::Gdi::{CreateRectRgn, DeleteObject};
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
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
    const ACCENT_FLAG_ALLOW_TINT: u32 = 2;

    /// Minimal 1/255 alpha tint (ABGR: A=0x01, B=0x0B, G=0x09, R=0x09) so Windows activates
    /// hardware-accelerated Acrylic frosted glass with zero milky gray luminosity wash, letting
    /// RustCloud's own layered `Palette` control the exact darkness and cover-art tint.
    const ACRYLIC_MIN_DARK_TINT_ABGR: u32 = 0x010B_0909;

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

    /// Reads `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\EnableTransparency`.
    ///
    /// When `0`, Windows DWM disables all compositor blur and replaces `DWMSBT_TRANSIENTWINDOW`
    /// and `ACCENT_ENABLE_ACRYLICBLURBEHIND` with solid opaque fallback rectangles.
    pub fn is_system_transparency_enabled() -> bool {
        let subkey: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\0"
            .encode_utf16()
            .collect();
        let value_name: Vec<u16> = "EnableTransparency\0".encode_utf16().collect();
        let mut dword: u32 = 1;
        let mut size: u32 = size_of::<u32>() as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                value_name.as_ptr(),
                RRF_RT_REG_DWORD,
                null_mut(),
                (&mut dword as *mut u32).cast::<c_void>(),
                &mut size,
            )
        };
        if status == ERROR_SUCCESS {
            dword != 0
        } else {
            // If key/value is absent, Windows defaults to transparency enabled.
            true
        }
    }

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
    /// - `FrostedBlur`: uses `SetWindowCompositionAttribute` (`ACCENT_ENABLE_ACRYLICBLURBEHIND`
    ///   with a 1/255 dark obsidian tint, falling back to `ACCENT_ENABLE_BLURBEHIND`) paired with
    ///   `DwmEnableBlurBehindWindow` empty-region alpha compositing. Unlike Win11's
    ///   `DWMSBT_TRANSIENTWINDOW`, this renders genuine dark frosted glass behind WGL OpenGL
    ///   windows without milky gray luminosity wash and stays blurred even when unfocused.
    ///   Callers should resolve via `resolve_effective_backdrop_mode` so `EnableTransparency = 0`
    ///   cleanly uses `TransparentOnly` instead of a flat opaque fallback.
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

            // Never use Win11 DWMSBT_TRANSIENTWINDOW: it overlays a milky gray luminosity layer
            // and collapses to solid opaque gray whenever unfocused or when EnableTransparency=0.
            let no_system_backdrop = DWMSBT_NONE;
            let _ = DwmSetWindowAttribute(
                h,
                DWMWA_SYSTEMBACKDROP_TYPE as u32,
                (&no_system_backdrop as *const i32).cast::<c_void>(),
                size_of::<i32>() as u32,
            );
            let _ = DwmExtendFrameIntoClientArea(h, &no_margins);

            match mode {
                WindowBackdropMode::FrostedBlur => {
                    // Keep winit's empty-region DwmEnableBlurBehindWindow active so WGL 8-bit
                    // framebuffer alpha composites cleanly over the Acrylic blur surface.
                    set_legacy_transparent_region(h, true);
                    if !set_composition_accent(
                        h,
                        ACCENT_ENABLE_ACRYLICBLURBEHIND,
                        ACCENT_FLAG_ALLOW_TINT,
                        ACRYLIC_MIN_DARK_TINT_ABGR,
                    ) {
                        let _ = set_composition_accent(h, ACCENT_ENABLE_BLURBEHIND, 0, 0);
                    }
                }
                WindowBackdropMode::TransparentOnly => {
                    let _ = set_composition_accent(h, ACCENT_DISABLED, 0, 0);
                    set_legacy_transparent_region(h, true);
                }
                WindowBackdropMode::Opaque => {
                    let _ = set_composition_accent(h, ACCENT_DISABLED, 0, 0);
                    set_legacy_transparent_region(h, false);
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

    pub fn is_system_transparency_enabled() -> bool {
        true
    }
    pub fn apply_dark_mode_chrome(_hwnd: isize) {}
    pub fn set_window_backdrop_mode(_hwnd: isize, _mode: WindowBackdropMode) {}
    pub fn restore_and_focus_hwnd(_hwnd: isize) {}
}

#[cfg(not(target_os = "windows"))]
pub use stub::{
    apply_dark_mode_chrome, is_system_transparency_enabled, restore_and_focus_hwnd,
    set_window_backdrop_mode,
};
#[cfg(target_os = "windows")]
pub use win::{
    apply_dark_mode_chrome, is_system_transparency_enabled, restore_and_focus_hwnd,
    set_window_backdrop_mode,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backdrop_mode_resolves_opaque_transparent_and_frosted_blur() {
        assert_eq!(
            resolve_effective_backdrop_mode(1.0, true, true),
            WindowBackdropMode::Opaque
        );
        assert_eq!(
            resolve_effective_backdrop_mode(1.0, false, true),
            WindowBackdropMode::Opaque
        );
        assert_eq!(
            resolve_effective_backdrop_mode(0.995, true, true),
            WindowBackdropMode::Opaque
        );
        assert_eq!(
            resolve_effective_backdrop_mode(f32::NAN, true, true),
            WindowBackdropMode::Opaque
        );
        assert_eq!(
            resolve_effective_backdrop_mode(0.75, true, true),
            WindowBackdropMode::FrostedBlur
        );
        assert_eq!(
            resolve_effective_backdrop_mode(0.75, false, true),
            WindowBackdropMode::TransparentOnly
        );
        assert_eq!(
            resolve_effective_backdrop_mode(crate::config::MIN_WINDOW_OPACITY, true, true),
            WindowBackdropMode::FrostedBlur
        );
    }

    #[test]
    fn disabled_os_transparency_falls_back_to_transparent_only() {
        assert_eq!(
            resolve_effective_backdrop_mode(0.65, true, false),
            WindowBackdropMode::TransparentOnly
        );
        assert_eq!(
            resolve_effective_backdrop_mode(0.65, true, true),
            WindowBackdropMode::FrostedBlur
        );
        assert_eq!(
            resolve_effective_backdrop_mode(1.0, true, false),
            WindowBackdropMode::Opaque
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
