//! Lightweight native Windows UI helpers (window restore/focus, DWM frosted-glass
//! backdrop blur, and native Save As dialog via `comdlg32.dll`) with zero additional crates.

use std::path::PathBuf;

use crate::config::DownloadFormatPreference;

/// Result chosen by the user in the native Save As track dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveDialogSelection {
    pub path: PathBuf,
    pub format: DownloadFormatPreference,
}

/// Resolves the final `(path, format)` chosen from a Save As dialog's 1-based filter index
/// (`1 = Auto`, `2 = MP3`, `3 = M4A`, `4 = WAV`) and any extension explicitly typed by the user.
pub fn resolve_save_dialog_choice(
    raw_path: PathBuf,
    filter_index: u32,
) -> SaveDialogSelection {
    let ext_lower = raw_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());

    let filter_fmt = match filter_index {
        2 => DownloadFormatPreference::Mp3,
        3 => DownloadFormatPreference::M4a,
        4 => DownloadFormatPreference::Wav,
        _ => DownloadFormatPreference::Auto,
    };

    // An explicitly typed recognized audio extension always wins over a stale dropdown index.
    let typed_fmt = match ext_lower.as_deref() {
        Some("mp3") => Some(DownloadFormatPreference::Mp3),
        Some("m4a" | "mp4" | "aac") => Some(DownloadFormatPreference::M4a),
        Some("wav") => Some(DownloadFormatPreference::Wav),
        Some("opus" | "ogg") => Some(DownloadFormatPreference::Opus),
        _ => None,
    };

    let format = typed_fmt.unwrap_or(filter_fmt);

    SaveDialogSelection {
        path: raw_path,
        format,
    }
}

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
    use windows_sys::Win32::System::LibraryLoader::{
        GetModuleHandleA, GetProcAddress, LoadLibraryA,
    };
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    use windows_sys::Win32::UI::Controls::MARGINS;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SetForegroundWindow, SetWindowPos, ShowWindow, SWP_FRAMECHANGED, SWP_NOACTIVATE,
        SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SW_RESTORE, SW_SHOW,
    };

    use super::{resolve_save_dialog_choice, SaveDialogSelection, WindowBackdropMode};
    use crate::config::{DownloadFormatPreference, Language};
    use std::path::{Path, PathBuf};
    use std::ptr::null;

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

    const OFN_OVERWRITEPROMPT: u32 = 0x0000_0002;
    const OFN_HIDEREADONLY: u32 = 0x0000_0004;
    const OFN_NOCHANGEDIR: u32 = 0x0000_0008;
    const OFN_PATHMUSTEXIST: u32 = 0x0000_0800;
    const OFN_EXPLORER: u32 = 0x0008_0000;

    #[repr(C)]
    pub(super) struct OpenFileNameW {
        l_struct_size: u32,
        hwnd_owner: isize,
        h_instance: isize,
        lpstr_filter: *const u16,
        lpstr_custom_filter: *mut u16,
        n_max_cust_filter: u32,
        n_filter_index: u32,
        lpstr_file: *mut u16,
        n_max_file: u32,
        lpstr_file_title: *mut u16,
        n_max_file_title: u32,
        lpstr_initial_dir: *const u16,
        lpstr_title: *const u16,
        flags: u32,
        n_file_offset: u16,
        n_file_extension: u16,
        lpstr_def_ext: *const u16,
        l_cust_data: isize,
        lpfn_hook: isize,
        lp_template_name: *const u16,
        pv_reserved: *mut c_void,
        dw_reserved: u32,
        flags_ex: u32,
    }

    type GetSaveFileNameWFn = unsafe extern "system" fn(*mut OpenFileNameW) -> i32;

    fn to_wide_nul(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Opens the native Windows Save As dialog (`comdlg32.dll!GetSaveFileNameW`) with format
    /// filters (`Auto`, `MP3`, `M4A / AAC HQ`, `WAV`). Returns `None` if cancelled.
    pub fn pick_save_track_path(
        initial_dir: &Path,
        suggested_stem: &str,
        default_format: DownloadFormatPreference,
        lang: Language,
    ) -> Option<SaveDialogSelection> {
        let _ = std::fs::create_dir_all(initial_dir);

        let title_str = match lang {
            Language::En => "Save track as",
            Language::Ru => "Сохранить трек как",
        };
        let auto_label = match lang {
            Language::En => "Original quality (Auto)",
            Language::Ru => "Оригинал (Авто)",
        };
        let filter_raw = format!(
            "{auto_label}\0*.*\0MP3 Audio (*.mp3)\0*.mp3\0M4A / AAC HQ (*.m4a)\0*.m4a\0WAV Audio (*.wav)\0*.wav\0\0"
        );
        let filter_w: Vec<u16> = filter_raw.encode_utf16().collect();
        let title_w = to_wide_nul(title_str);
        let init_dir_str = initial_dir.to_string_lossy();
        let init_dir_w = to_wide_nul(&init_dir_str);

        let initial_filter_index = match default_format {
            DownloadFormatPreference::Auto | DownloadFormatPreference::Opus => 1,
            DownloadFormatPreference::Mp3 => 2,
            DownloadFormatPreference::M4a => 3,
            DownloadFormatPreference::Wav => 4,
        };
        // Non-null `lpstr_def_ext` (empty string for Auto) instructs Windows Save As to
        // dynamically append the selected filter's extension when switching dropdown items.
        let def_ext_w = match default_format {
            DownloadFormatPreference::Mp3 => to_wide_nul("mp3"),
            DownloadFormatPreference::M4a => to_wide_nul("m4a"),
            DownloadFormatPreference::Wav => to_wide_nul("wav"),
            DownloadFormatPreference::Auto | DownloadFormatPreference::Opus => to_wide_nul(""),
        };

        let mut file_buf = vec![0u16; 4096];
        // Pre-fill stem without baking in a stale extension so changing the dropdown cleanly
        // picks the target format instead of leaving the previous format's extension behind.
        let max_name = file_buf.len() - 1;
        for (dst, src) in file_buf
            .iter_mut()
            .zip(suggested_stem.encode_utf16().take(max_name))
        {
            *dst = src;
        }

        let mut ofn = OpenFileNameW {
            l_struct_size: size_of::<OpenFileNameW>() as u32,
            hwnd_owner: 0,
            h_instance: 0,
            lpstr_filter: filter_w.as_ptr(),
            lpstr_custom_filter: null_mut(),
            n_max_cust_filter: 0,
            n_filter_index: initial_filter_index,
            lpstr_file: file_buf.as_mut_ptr(),
            n_max_file: file_buf.len() as u32,
            lpstr_file_title: null_mut(),
            n_max_file_title: 0,
            lpstr_initial_dir: init_dir_w.as_ptr(),
            lpstr_title: title_w.as_ptr(),
            flags: OFN_EXPLORER
                | OFN_OVERWRITEPROMPT
                | OFN_PATHMUSTEXIST
                | OFN_NOCHANGEDIR
                | OFN_HIDEREADONLY,
            n_file_offset: 0,
            n_file_extension: 0,
            lpstr_def_ext: def_ext_w.as_ptr(),
            l_cust_data: 0,
            lpfn_hook: 0,
            lp_template_name: null(),
            pv_reserved: null_mut(),
            dw_reserved: 0,
            flags_ex: 0,
        };

        let ok = unsafe {
            let dll = LoadLibraryA(b"comdlg32.dll\0".as_ptr());
            if dll.is_null() {
                return None;
            }
            let proc = GetProcAddress(dll, b"GetSaveFileNameW\0".as_ptr())?;
            let func: GetSaveFileNameWFn = std::mem::transmute(proc);
            func(&mut ofn) != 0
        };
        if !ok {
            return None;
        }

        let nul_pos = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
        let chosen = String::from_utf16_lossy(&file_buf[..nul_pos]);
        let trimmed = chosen.trim();
        if trimmed.is_empty() {
            return None;
        }
        Some(resolve_save_dialog_choice(
            PathBuf::from(trimmed),
            ofn.n_filter_index,
        ))
    }
}

#[cfg(not(target_os = "windows"))]
mod stub {
    use std::path::{Path, PathBuf};

    use super::{resolve_save_dialog_choice, SaveDialogSelection, WindowBackdropMode};
    use crate::config::{DownloadFormatPreference, Language};

    pub fn is_system_transparency_enabled() -> bool {
        true
    }
    pub fn apply_dark_mode_chrome(_hwnd: isize) {}
    pub fn set_window_backdrop_mode(_hwnd: isize, _mode: WindowBackdropMode) {}
    pub fn restore_and_focus_hwnd(_hwnd: isize) {}

    pub fn pick_save_track_path(
        initial_dir: &Path,
        suggested_stem: &str,
        default_format: DownloadFormatPreference,
        _lang: Language,
    ) -> Option<SaveDialogSelection> {
        let _ = std::fs::create_dir_all(initial_dir);
        let default_name = match default_format {
            DownloadFormatPreference::Mp3 => format!("{suggested_stem}.mp3"),
            DownloadFormatPreference::M4a => format!("{suggested_stem}.m4a"),
            DownloadFormatPreference::Wav => format!("{suggested_stem}.wav"),
            DownloadFormatPreference::Opus => format!("{suggested_stem}.opus"),
            DownloadFormatPreference::Auto => suggested_stem.to_string(),
        };
        let fallback_path = initial_dir.join(&default_name);
        if let Ok(out) = std::process::Command::new("zenity")
            .args([
                "--file-selection",
                "--save",
                "--confirm-overwrite",
                "--filename",
                &fallback_path.to_string_lossy(),
                "--file-filter=Original quality (Auto) | *",
                "--file-filter=MP3 (*.mp3) | *.mp3",
                "--file-filter=M4A / AAC (*.m4a) | *.m4a",
                "--file-filter=WAV (*.wav) | *.wav",
            ])
            .output()
        {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !s.is_empty() {
                    return Some(resolve_save_dialog_choice(PathBuf::from(s), 1));
                }
            }
            return None;
        }
        Some(SaveDialogSelection {
            path: fallback_path,
            format: default_format,
        })
    }
}

#[cfg(not(target_os = "windows"))]
pub use stub::{
    apply_dark_mode_chrome, is_system_transparency_enabled, pick_save_track_path,
    restore_and_focus_hwnd, set_window_backdrop_mode,
};
#[cfg(target_os = "windows")]
pub use win::{
    apply_dark_mode_chrome, is_system_transparency_enabled, pick_save_track_path,
    restore_and_focus_hwnd, set_window_backdrop_mode,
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

    #[test]
    fn save_dialog_choice_maps_filter_index_and_typed_extension() {
        let auto_mp3 = resolve_save_dialog_choice(PathBuf::from("C:/Music/song.mp3"), 1);
        assert_eq!(auto_mp3.format, DownloadFormatPreference::Mp3);

        // Explicit typed `.mp3` overrides a stale M4A filter dropdown index.
        let typed_mp3_over_m4a = resolve_save_dialog_choice(PathBuf::from("C:/Music/song.mp3"), 3);
        assert_eq!(typed_mp3_over_m4a.format, DownloadFormatPreference::Mp3);

        let explicit_wav = resolve_save_dialog_choice(PathBuf::from("C:/Music/song"), 4);
        assert_eq!(explicit_wav.format, DownloadFormatPreference::Wav);

        let explicit_m4a = resolve_save_dialog_choice(PathBuf::from("C:/Music/song.m4a"), 3);
        assert_eq!(explicit_m4a.format, DownloadFormatPreference::M4a);

        // Dots inside song title do not interfere with selected filter format.
        let dotted_title = resolve_save_dialog_choice(PathBuf::from("C:/Music/Mr. Brightside"), 2);
        assert_eq!(dotted_title.format, DownloadFormatPreference::Mp3);

        let pure_auto = resolve_save_dialog_choice(PathBuf::from("C:/Music/song"), 1);
        assert_eq!(pure_auto.format, DownloadFormatPreference::Auto);

        #[cfg(all(target_os = "windows", target_pointer_width = "64"))]
        assert_eq!(std::mem::size_of::<win::OpenFileNameW>(), 152);
    }
}
