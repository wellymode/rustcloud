#![cfg_attr(not(test), windows_subsystem = "windows")]

//! Lightweight native Windows installer & uninstaller for RustCloud.
//!
//! Installs per-user into `%LOCALAPPDATA%\Programs\RustCloud` (no UAC prompt needed),
//! creates Start Menu and optional Desktop `.lnk` shortcuts via native COM `IShellLinkW`,
//! registers an `Apps & Features` uninstaller entry in `HKCU`, and supports `/S` / `--silent`
//! and `--uninstall` CLI flags.

use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;

use windows_sys::core::{GUID, HRESULT, PCWSTR};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, MAX_PATH, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateFontW, DeleteObject, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, COLOR_BTNFACE,
    DEFAULT_CHARSET, DEFAULT_PITCH, FF_DONTCARE, FW_NORMAL, FW_SEMIBOLD, HFONT,
    OUT_DEFAULT_PRECIS,
};
use windows_sys::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyW, RegDeleteTreeW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
    REG_DWORD, REG_SZ,
};
use windows_sys::Win32::UI::Shell::{
    SHBrowseForFolderW, SHGetPathFromIDListW, BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS,
    BROWSEINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetDlgItem, GetMessageW,
    GetSystemMetrics, GetWindowTextLengthW, GetWindowTextW, LoadCursorW, LoadIconW, MessageBoxW,
    PostQuitMessage, RegisterClassW, SendMessageW, SetWindowTextW, ShowWindow, TranslateMessage,
    BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CS_HREDRAW,
    CS_VREDRAW, CW_USEDEFAULT, ES_AUTOHSCROLL, IDC_ARROW, IDYES, MB_ICONERROR, MB_ICONINFORMATION,
    MB_ICONQUESTION, MB_OK, MB_YESNO, MSG, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, WM_COMMAND,
    WM_CREATE, WM_DESTROY, WM_SETFONT, WNDCLASSW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_MINIMIZEBOX,
    WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};

const APP_NAME: &str = "RustCloud";
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const PUBLISHER: &str = "wellymode";
const UNINSTALL_REG_SUBKEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Uninstall\RustCloud";

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const BST_CHECKED: usize = 1;

const ID_PATH_EDIT: i32 = 101;
const ID_BROWSE_BTN: i32 = 102;
const ID_CHK_STARTMENU: i32 = 103;
const ID_CHK_DESKTOP: i32 = 104;
const ID_CHK_LAUNCH: i32 = 105;
const ID_STATUS_LABEL: i32 = 106;
const ID_INSTALL_BTN: i32 = 107;
const ID_CANCEL_BTN: i32 = 108;

#[cfg(not(test))]
const RUSTCLOUD_PAYLOAD: &[u8] = include_bytes!("../../target/release/rustcloud.exe");

#[cfg(test)]
const RUSTCLOUD_PAYLOAD: &[u8] = b"TEST_PAYLOAD";

static FONT_TITLE: OnceLock<isize> = OnceLock::new();
static FONT_UI: OnceLock<isize> = OnceLock::new();

#[derive(Debug, Clone)]
struct InstallOptions {
    install_dir: PathBuf,
    create_start_menu: bool,
    create_desktop: bool,
    launch_after: bool,
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

fn default_install_dir() -> PathBuf {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local).join("Programs").join(APP_NAME);
    }
    PathBuf::from(r"C:\Program Files").join(APP_NAME)
}

fn start_menu_shortcut_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(
        PathBuf::from(appdata)
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
            .join(format!("{APP_NAME}.lnk")),
    )
}

fn desktop_shortcut_path() -> Option<PathBuf> {
    let profile = std::env::var_os("USERPROFILE")?;
    Some(PathBuf::from(profile).join("Desktop").join(format!("{APP_NAME}.lnk")))
}

// ── Native COM IShellLinkW + IPersistFile shortcut creator ────────────────────

const CLSID_SHELL_LINK: GUID = GUID::from_u128(0x00021401_0000_0000_c000_000000000046);
const IID_ISHELL_LINK_W: GUID = GUID::from_u128(0x000214f9_0000_0000_c000_000000000046);
const IID_IPERSIST_FILE: GUID = GUID::from_u128(0x0000010b_0000_0000_c000_000000000046);

#[repr(C)]
struct ComObject {
    vtbl: *const *const core::ffi::c_void,
}

fn create_shortcut(
    lnk_path: &Path,
    target_exe: &Path,
    work_dir: &Path,
    description: &str,
) -> Result<(), String> {
    if let Some(parent) = lnk_path.parent() {
        let _ = fs::create_dir_all(parent);
    }

    unsafe {
        let hr_init = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        let need_uninit = hr_init >= 0;

        let res = (|| -> Result<(), String> {
            let mut sl_ptr: *mut core::ffi::c_void = null_mut();
            let hr = CoCreateInstance(
                &CLSID_SHELL_LINK,
                null_mut(),
                CLSCTX_INPROC_SERVER,
                &IID_ISHELL_LINK_W,
                &mut sl_ptr,
            );
            if hr < 0 || sl_ptr.is_null() {
                return Err(format!("CoCreateInstance(ShellLink) failed: 0x{:08x}", hr as u32));
            }
            let sl = sl_ptr as *mut ComObject;
            let sl_vtbl = (*sl).vtbl;

            // Ensure Release() always runs on IShellLinkW.
            struct ComGuard(*mut ComObject);
            impl Drop for ComGuard {
                fn drop(&mut self) {
                    if !self.0.is_null() {
                        unsafe {
                            let release: extern "system" fn(*mut ComObject) -> u32 =
                                std::mem::transmute(*((*self.0).vtbl.add(2)));
                            release(self.0);
                        }
                    }
                }
            }
            let _sl_guard = ComGuard(sl);

            let set_path: extern "system" fn(*mut ComObject, PCWSTR) -> HRESULT =
                std::mem::transmute(*sl_vtbl.add(20));
            let set_work_dir: extern "system" fn(*mut ComObject, PCWSTR) -> HRESULT =
                std::mem::transmute(*sl_vtbl.add(9));
            let set_desc: extern "system" fn(*mut ComObject, PCWSTR) -> HRESULT =
                std::mem::transmute(*sl_vtbl.add(7));
            let set_icon: extern "system" fn(*mut ComObject, PCWSTR, i32) -> HRESULT =
                std::mem::transmute(*sl_vtbl.add(17));
            let query_iface: extern "system" fn(
                *mut ComObject,
                *const GUID,
                *mut *mut core::ffi::c_void,
            ) -> HRESULT = std::mem::transmute(*sl_vtbl.add(0));

            let target_w = to_wide(&target_exe.to_string_lossy());
            let work_w = to_wide(&work_dir.to_string_lossy());
            let desc_w = to_wide(description);
            let lnk_w = to_wide(&lnk_path.to_string_lossy());

            let hr = set_path(sl, target_w.as_ptr());
            if hr < 0 {
                return Err(format!("IShellLinkW::SetPath failed: 0x{:08x}", hr as u32));
            }
            let _ = set_work_dir(sl, work_w.as_ptr());
            let _ = set_desc(sl, desc_w.as_ptr());
            let _ = set_icon(sl, target_w.as_ptr(), 0);

            let mut pf_ptr: *mut core::ffi::c_void = null_mut();
            let hr = query_iface(sl, &IID_IPERSIST_FILE, &mut pf_ptr);
            if hr < 0 || pf_ptr.is_null() {
                return Err(format!("QueryInterface(IPersistFile) failed: 0x{:08x}", hr as u32));
            }
            let pf = pf_ptr as *mut ComObject;
            let _pf_guard = ComGuard(pf);

            let save: extern "system" fn(*mut ComObject, PCWSTR, i32) -> HRESULT =
                std::mem::transmute(*((*pf).vtbl.add(6)));
            let hr = save(pf, lnk_w.as_ptr(), 1);
            if hr < 0 {
                return Err(format!("IPersistFile::Save failed: 0x{:08x}", hr as u32));
            }
            Ok(())
        })();

        if need_uninit {
            CoUninitialize();
        }
        res
    }
}

// ── Windows HKCU Uninstall registry registration ──────────────────────────────

fn reg_set_sz(hkey: HKEY, name: &str, value: &str) {
    let name_w = to_wide(name);
    let val_w = to_wide(value);
    unsafe {
        RegSetValueExW(
            hkey,
            name_w.as_ptr(),
            0,
            REG_SZ,
            val_w.as_ptr() as *const u8,
            (val_w.len() * 2) as u32,
        );
    }
}

fn reg_set_dword(hkey: HKEY, name: &str, value: u32) {
    let name_w = to_wide(name);
    let bytes = value.to_le_bytes();
    unsafe {
        RegSetValueExW(
            hkey,
            name_w.as_ptr(),
            0,
            REG_DWORD,
            bytes.as_ptr(),
            bytes.len() as u32,
        );
    }
}

fn register_uninstaller(install_dir: &Path, exe_path: &Path, uninstall_exe: &Path) {
    let subkey_w = to_wide(UNINSTALL_REG_SUBKEY);
    let mut hkey: HKEY = null_mut();
    let status = unsafe { RegCreateKeyW(HKEY_CURRENT_USER, subkey_w.as_ptr(), &mut hkey) };
    if status != 0 || hkey.is_null() {
        return;
    }

    let exe_str = exe_path.to_string_lossy();
    let dir_str = install_dir.to_string_lossy();
    let uninst_cmd = format!("\"{}\" --uninstall", uninstall_exe.to_string_lossy());
    let size_kb = ((RUSTCLOUD_PAYLOAD.len() as u64) / 1024).max(1) as u32;

    reg_set_sz(hkey, "DisplayName", APP_NAME);
    reg_set_sz(hkey, "DisplayVersion", APP_VERSION);
    reg_set_sz(hkey, "Publisher", PUBLISHER);
    reg_set_sz(hkey, "InstallLocation", &dir_str);
    reg_set_sz(hkey, "DisplayIcon", &format!("{exe_str},0"));
    reg_set_sz(hkey, "UninstallString", &uninst_cmd);
    reg_set_sz(
        hkey,
        "QuietUninstallString",
        &format!("\"{}\" --uninstall --silent", uninstall_exe.to_string_lossy()),
    );
    reg_set_dword(hkey, "EstimatedSize", size_kb);
    reg_set_dword(hkey, "NoModify", 1);
    reg_set_dword(hkey, "NoRepair", 1);

    unsafe {
        RegCloseKey(hkey);
    }
}

fn unregister_uninstaller() {
    let subkey_w = to_wide(UNINSTALL_REG_SUBKEY);
    unsafe {
        RegDeleteTreeW(HKEY_CURRENT_USER, subkey_w.as_ptr());
    }
}

// ── Core install & uninstall execution ────────────────────────────────────────

fn perform_install(opts: &InstallOptions) -> Result<PathBuf, String> {
    if opts.install_dir.as_os_str().is_empty() {
        return Err("Install folder cannot be empty.".to_string());
    }
    fs::create_dir_all(&opts.install_dir)
        .map_err(|e| format!("Could not create folder {}: {e}", opts.install_dir.display()))?;

    let exe_path = opts.install_dir.join("rustcloud.exe");
    let tmp_path = opts.install_dir.join("rustcloud.exe.tmp");

    fs::write(&tmp_path, RUSTCLOUD_PAYLOAD)
        .map_err(|e| format!("Failed to write rustcloud.exe: {e}"))?;

    if let Err(err) = fs::rename(&tmp_path, &exe_path) {
        if fs::remove_file(&exe_path).is_err() && exe_path.exists() {
            let _ = fs::remove_file(&tmp_path);
            return Err(
                "RustCloud is currently running. Please quit RustCloud (check the system tray) and click Install again."
                    .to_string(),
            );
        }
        if let Err(retry_err) = fs::rename(&tmp_path, &exe_path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("Could not install rustcloud.exe: {err}; {retry_err}"));
        }
    }

    let uninstall_exe = opts.install_dir.join("uninstall.exe");
    if let Ok(self_exe) = std::env::current_exe() {
        let same_file = fs::canonicalize(&self_exe).ok() == fs::canonicalize(&uninstall_exe).ok();
        if !same_file {
            let _ = fs::copy(&self_exe, &uninstall_exe);
        }
    }

    if opts.create_start_menu {
        if let Some(lnk) = start_menu_shortcut_path() {
            let _ = create_shortcut(
                &lnk,
                &exe_path,
                &opts.install_dir,
                "Minimalist native SoundCloud player",
            );
        }
    }

    if opts.create_desktop {
        if let Some(lnk) = desktop_shortcut_path() {
            let _ = create_shortcut(
                &lnk,
                &exe_path,
                &opts.install_dir,
                "Minimalist native SoundCloud player",
            );
        }
    }

    register_uninstaller(&opts.install_dir, &exe_path, &uninstall_exe);

    if opts.launch_after {
        let _ = Command::new(&exe_path).current_dir(&opts.install_dir).spawn();
    }

    Ok(exe_path)
}

fn perform_uninstall(silent: bool) {
    if !silent {
        let title_w = to_wide("Uninstall RustCloud");
        let msg_w = to_wide(
            "Remove RustCloud and its shortcuts?\n\nYour saved settings and local playlists in AppData will be preserved.",
        );
        let choice = unsafe {
            MessageBoxW(
                null_mut(),
                msg_w.as_ptr(),
                title_w.as_ptr(),
                MB_YESNO | MB_ICONQUESTION,
            )
        };
        if choice != IDYES {
            return;
        }
    }

    if let Some(lnk) = start_menu_shortcut_path() {
        let _ = fs::remove_file(lnk);
    }
    if let Some(lnk) = desktop_shortcut_path() {
        let _ = fs::remove_file(lnk);
    }
    unregister_uninstaller();

    let self_exe = std::env::current_exe().ok();
    let install_dir = self_exe
        .as_ref()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(default_install_dir);

    let app_exe = install_dir.join("rustcloud.exe");
    if app_exe.exists() && fs::remove_file(&app_exe).is_err() {
        if !silent {
            show_message_box(
                "RustCloud Uninstall",
                "RustCloud is currently running. Please quit RustCloud from the system tray and try again.",
                MB_OK | MB_ICONERROR,
            );
        }
        return;
    }

    // Schedule removal of uninstall.exe and the install directory once this process exits.
    if let Some(self_path) = self_exe {
        let cmd = format!(
            "ping 127.0.0.1 -n 2 >nul & del /f /q \"{}\" & rmdir \"{}\"",
            self_path.display(),
            install_dir.display()
        );
        let _ = Command::new("cmd.exe")
            .args(["/C", &cmd])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }

    if !silent {
        show_message_box(
            "RustCloud Uninstall",
            "RustCloud has been uninstalled.",
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

fn show_message_box(title: &str, body: &str, flags: u32) {
    let title_w = to_wide(title);
    let body_w = to_wide(body);
    unsafe {
        MessageBoxW(null_mut(), body_w.as_ptr(), title_w.as_ptr(), flags);
    }
}

// ── Native Win32 Setup Window ─────────────────────────────────────────────────

fn create_ui_font(height: i32, bold: bool) -> HFONT {
    let face = to_wide("Segoe UI");
    unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            if bold { FW_SEMIBOLD as i32 } else { FW_NORMAL as i32 },
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            (DEFAULT_PITCH | FF_DONTCARE) as u32,
            face.as_ptr(),
        )
    }
}

fn set_ctrl_font(hwnd: HWND, font: HFONT) {
    unsafe {
        SendMessageW(hwnd, WM_SETFONT, font as WPARAM, 1);
    }
}

fn get_edit_text(hwnd: HWND, id: i32) -> String {
    unsafe {
        let ctrl = GetDlgItem(hwnd, id);
        if ctrl.is_null() {
            return String::new();
        }
        let len = GetWindowTextLengthW(ctrl);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let written = GetWindowTextW(ctrl, buf.as_mut_ptr(), buf.len() as i32);
        String::from_utf16_lossy(&buf[..written.max(0) as usize])
    }
}

fn is_checked(hwnd: HWND, id: i32) -> bool {
    unsafe {
        let ctrl = GetDlgItem(hwnd, id);
        if ctrl.is_null() {
            return false;
        }
        SendMessageW(ctrl, BM_GETCHECK, 0, 0) as usize == BST_CHECKED
    }
}

fn set_status_text(hwnd: HWND, msg: &str) {
    unsafe {
        let ctrl = GetDlgItem(hwnd, ID_STATUS_LABEL);
        if !ctrl.is_null() {
            let w = to_wide(msg);
            SetWindowTextW(ctrl, w.as_ptr());
        }
    }
}

fn browse_for_folder(owner: HWND) -> Option<PathBuf> {
    let title_w = to_wide("Choose install folder for RustCloud");
    let mut bi = BROWSEINFOW {
        hwndOwner: owner,
        pidlRoot: null_mut(),
        pszDisplayName: null_mut(),
        lpszTitle: title_w.as_ptr(),
        ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
        lpfn: None,
        lParam: 0,
        iImage: 0,
    };
    unsafe {
        let pidl = SHBrowseForFolderW(&mut bi);
        if pidl.is_null() {
            return None;
        }
        let mut path_buf = [0u16; MAX_PATH as usize];
        let ok = SHGetPathFromIDListW(pidl, path_buf.as_mut_ptr());
        CoTaskMemFree(pidl as *const core::ffi::c_void);
        if ok == 0 {
            return None;
        }
        let len = path_buf.iter().position(|&c| c == 0).unwrap_or(path_buf.len());
        let mut chosen = PathBuf::from(String::from_utf16_lossy(&path_buf[..len]));
        if chosen
            .file_name()
            .is_none_or(|f| !f.to_string_lossy().eq_ignore_ascii_case(APP_NAME))
        {
            chosen.push(APP_NAME);
        }
        Some(chosen)
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CREATE => {
            let hinst = GetModuleHandleW(null());
            let title_font = create_ui_font(-20, true);
            let ui_font = create_ui_font(-14, false);
            let _ = FONT_TITLE.set(title_font as isize);
            let _ = FONT_UI.set(ui_font as isize);

            let static_cls = to_wide("STATIC");
            let edit_cls = to_wide("EDIT");
            let btn_cls = to_wide("BUTTON");

            let title = CreateWindowExW(
                0,
                static_cls.as_ptr(),
                to_wide(&format!("Install {APP_NAME}")).as_ptr(),
                WS_CHILD | WS_VISIBLE,
                24,
                20,
                400,
                28,
                hwnd,
                null_mut(),
                hinst,
                null(),
            );
            set_ctrl_font(title, title_font);

            let sub = CreateWindowExW(
                0,
                static_cls.as_ptr(),
                to_wide(&format!(
                    "Version {APP_VERSION} · Ultra-lightweight native SoundCloud player"
                ))
                .as_ptr(),
                WS_CHILD | WS_VISIBLE,
                24,
                50,
                410,
                20,
                hwnd,
                null_mut(),
                hinst,
                null(),
            );
            set_ctrl_font(sub, ui_font);

            let lbl_dir = CreateWindowExW(
                0,
                static_cls.as_ptr(),
                to_wide("Install location:").as_ptr(),
                WS_CHILD | WS_VISIBLE,
                24,
                88,
                200,
                20,
                hwnd,
                null_mut(),
                hinst,
                null(),
            );
            set_ctrl_font(lbl_dir, ui_font);

            let def_dir = default_install_dir().to_string_lossy().into_owned();
            let edit = CreateWindowExW(
                0,
                edit_cls.as_ptr(),
                to_wide(&def_dir).as_ptr(),
                WS_CHILD | WS_VISIBLE | WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL as u32,
                24,
                110,
                326,
                26,
                hwnd,
                ID_PATH_EDIT as isize as _,
                hinst,
                null(),
            );
            set_ctrl_font(edit, ui_font);

            let browse = CreateWindowExW(
                0,
                btn_cls.as_ptr(),
                to_wide("Browse...").as_ptr(),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
                358,
                109,
                78,
                28,
                hwnd,
                ID_BROWSE_BTN as isize as _,
                hinst,
                null(),
            );
            set_ctrl_font(browse, ui_font);

            let chk_start = CreateWindowExW(
                0,
                btn_cls.as_ptr(),
                to_wide("Create Start Menu shortcut").as_ptr(),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_AUTOCHECKBOX as u32,
                24,
                154,
                280,
                22,
                hwnd,
                ID_CHK_STARTMENU as isize as _,
                hinst,
                null(),
            );
            set_ctrl_font(chk_start, ui_font);
            SendMessageW(chk_start, BM_SETCHECK, BST_CHECKED, 0);

            let chk_desk = CreateWindowExW(
                0,
                btn_cls.as_ptr(),
                to_wide("Create Desktop shortcut").as_ptr(),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_AUTOCHECKBOX as u32,
                24,
                182,
                280,
                22,
                hwnd,
                ID_CHK_DESKTOP as isize as _,
                hinst,
                null(),
            );
            set_ctrl_font(chk_desk, ui_font);
            SendMessageW(chk_desk, BM_SETCHECK, BST_CHECKED, 0);

            let chk_launch = CreateWindowExW(
                0,
                btn_cls.as_ptr(),
                to_wide("Launch RustCloud after installation").as_ptr(),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_AUTOCHECKBOX as u32,
                24,
                210,
                300,
                22,
                hwnd,
                ID_CHK_LAUNCH as isize as _,
                hinst,
                null(),
            );
            set_ctrl_font(chk_launch, ui_font);
            SendMessageW(chk_launch, BM_SETCHECK, BST_CHECKED, 0);

            let status = CreateWindowExW(
                0,
                static_cls.as_ptr(),
                to_wide("No administrator privileges required.").as_ptr(),
                WS_CHILD | WS_VISIBLE,
                24,
                248,
                410,
                20,
                hwnd,
                ID_STATUS_LABEL as isize as _,
                hinst,
                null(),
            );
            set_ctrl_font(status, ui_font);

            let btn_install = CreateWindowExW(
                0,
                btn_cls.as_ptr(),
                to_wide("Install").as_ptr(),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
                252,
                278,
                92,
                30,
                hwnd,
                ID_INSTALL_BTN as isize as _,
                hinst,
                null(),
            );
            set_ctrl_font(btn_install, ui_font);

            let btn_cancel = CreateWindowExW(
                0,
                btn_cls.as_ptr(),
                to_wide("Cancel").as_ptr(),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
                352,
                278,
                84,
                30,
                hwnd,
                ID_CANCEL_BTN as isize as _,
                hinst,
                null(),
            );
            set_ctrl_font(btn_cancel, ui_font);
            0
        }
        WM_COMMAND => {
            let cmd_id = (wparam & 0xffff) as i32;
            match cmd_id {
                ID_BROWSE_BTN => {
                    if let Some(dir) = browse_for_folder(hwnd) {
                        let edit = GetDlgItem(hwnd, ID_PATH_EDIT);
                        if !edit.is_null() {
                            let w = to_wide(&dir.to_string_lossy());
                            SetWindowTextW(edit, w.as_ptr());
                        }
                    }
                }
                ID_INSTALL_BTN => {
                    set_status_text(hwnd, "Installing RustCloud...");
                    let opts = InstallOptions {
                        install_dir: PathBuf::from(get_edit_text(hwnd, ID_PATH_EDIT).trim()),
                        create_start_menu: is_checked(hwnd, ID_CHK_STARTMENU),
                        create_desktop: is_checked(hwnd, ID_CHK_DESKTOP),
                        launch_after: is_checked(hwnd, ID_CHK_LAUNCH),
                    };
                    match perform_install(&opts) {
                        Ok(exe) => {
                            set_status_text(hwnd, "Installation complete.");
                            if !opts.launch_after {
                                show_message_box(
                                    "RustCloud Setup",
                                    &format!("RustCloud was installed to:\n{}", exe.display()),
                                    MB_OK | MB_ICONINFORMATION,
                                );
                            }
                            DestroyWindow(hwnd);
                        }
                        Err(err) => {
                            set_status_text(hwnd, "Installation failed.");
                            show_message_box("RustCloud Setup", &err, MB_OK | MB_ICONERROR);
                        }
                    }
                }
                ID_CANCEL_BTN => {
                    DestroyWindow(hwnd);
                }
                _ => {}
            }
            0
        }
        WM_DESTROY => {
            if let Some(&f) = FONT_TITLE.get() {
                DeleteObject(f as HFONT);
            }
            if let Some(&f) = FONT_UI.get() {
                DeleteObject(f as HFONT);
            }
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn run_gui() {
    unsafe {
        let _ = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        let hinst = GetModuleHandleW(null());
        let class_name = to_wide("RustCloudSetupWindow");

        let icon = LoadIconW(hinst, 1usize as PCWSTR);
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: icon,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: (COLOR_BTNFACE + 1) as _,
            lpszMenuName: null(),
            lpszClassName: class_name.as_ptr(),
        };
        RegisterClassW(&wc);

        let win_w = 472;
        let win_h = 356;
        let screen_w = GetSystemMetrics(SM_CXSCREEN);
        let screen_h = GetSystemMetrics(SM_CYSCREEN);
        let x = if screen_w > win_w {
            (screen_w - win_w) / 2
        } else {
            CW_USEDEFAULT
        };
        let y = if screen_h > win_h {
            (screen_h - win_h) / 2
        } else {
            CW_USEDEFAULT
        };

        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            to_wide(&format!("{APP_NAME} {APP_VERSION} Setup")).as_ptr(),
            WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            x,
            y,
            win_w,
            win_h,
            null_mut(),
            null_mut(),
            hinst,
            null(),
        );
        if hwnd.is_null() {
            CoUninitialize();
            return;
        }

        ShowWindow(hwnd, SW_SHOW);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        CoUninitialize();
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let silent = args
        .iter()
        .any(|a| a.eq_ignore_ascii_case("/S") || a.eq_ignore_ascii_case("--silent"));
    let uninstall = args
        .iter()
        .any(|a| a.eq_ignore_ascii_case("--uninstall") || a.eq_ignore_ascii_case("/uninstall"));

    if uninstall {
        perform_uninstall(silent);
        return;
    }

    if silent {
        let opts = InstallOptions {
            install_dir: default_install_dir(),
            create_start_menu: true,
            create_desktop: false,
            launch_after: false,
        };
        if let Err(err) = perform_install(&opts) {
            eprintln!("RustCloud silent install failed: {err}");
            std::process::exit(1);
        }
        return;
    }

    run_gui();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_valid_windows_shell_link_shortcut() {
        let dir = std::env::temp_dir().join(format!("rustcloud_lnk_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let lnk = dir.join("RustCloudTest.lnk");
        let target = dir.join("rustcloud.exe");
        fs::write(&target, b"dummy").unwrap();

        create_shortcut(&lnk, &target, &dir, "RustCloud test shortcut")
            .expect("COM IShellLinkW shortcut creation should succeed");

        let bytes = fs::read(&lnk).expect("shortcut file must exist");
        // Windows Shell Link (.lnk) binary header starts with HeaderSize = 0x0000004C.
        assert!(bytes.len() > 76);
        assert_eq!(&bytes[..4], &[0x4c, 0x00, 0x00, 0x00]);

        let _ = fs::remove_dir_all(&dir);
    }
}
