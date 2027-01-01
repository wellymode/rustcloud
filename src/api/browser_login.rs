//! Sign-in without a gateway: the listener signs in on soundcloud.com in a separate window of a
//! browser they already have, and RustCloud takes over the session created there.
//!
//! The window uses its own empty profile. That keeps the listener's everyday browser untouched,
//! and it gives RustCloud a session of its own: SoundCloud's refresh tokens are single-use, so a
//! session shared with a browser would sign one of the two out. The cookies are read over the
//! browser's DevTools connection on loopback, and the profile is deleted afterwards.

use std::fs;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::api::web_session::WebTokens;
use crate::config::Language;
use crate::i18n::tr;

const SIGN_IN_URL: &str = "https://soundcloud.com/signin";
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const BROWSER_START_TIMEOUT: Duration = Duration::from_secs(20);
const BROWSER_EXIT_TIMEOUT: Duration = Duration::from_secs(4);
const POLL_INTERVAL: Duration = Duration::from_millis(900);
const IO_TIMEOUT: Duration = Duration::from_secs(8);
/// Polls to wait for the refresh token once the access token is there.
const REFRESH_TOKEN_GRACE_POLLS: u32 = 8;
const MAX_MESSAGE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, PartialEq)]
pub enum LoginError {
    Cancelled,
    NoBrowser,
    WindowClosed,
    TimedOut,
    Browser(String),
}

impl LoginError {
    pub fn message(&self, lang: Language) -> String {
        match self {
            Self::Cancelled => tr(lang, "cancelled", "отменён").to_string(),
            Self::NoBrowser => tr(
                lang,
                "no Chromium browser found (Chrome, Edge, Brave, Vivaldi). Install one or sign in through a gateway",
                "не найден браузер на Chromium (Chrome, Edge, Brave, Vivaldi). Установите его или войдите через шлюз",
            )
            .to_string(),
            Self::WindowClosed => tr(
                lang,
                "the sign-in window was closed",
                "окно входа закрыто",
            )
            .to_string(),
            Self::TimedOut => tr(
                lang,
                "sign-in took longer than 10 minutes",
                "вход занял больше 10 минут",
            )
            .to_string(),
            Self::Browser(detail) => match lang {
                Language::En => format!("could not work with the browser window: {detail}"),
                Language::Ru => format!("не удалось подключиться к окну браузера: {detail}"),
            },
        }
    }
}

/// Opens the sign-in window and blocks until the listener has signed in, closed it, or `cancel`
/// is set. Runs on its own thread. `profile_dir` is deleted before and after.
pub fn sign_in(profile_dir: &Path, cancel: &AtomicBool) -> Result<WebTokens, LoginError> {
    let browser = find_browser().ok_or(LoginError::NoBrowser)?;
    remove_profile(profile_dir);
    fs::create_dir_all(profile_dir).map_err(|e| LoginError::Browser(e.to_string()))?;
    let result = run_window(&browser, profile_dir, cancel);
    remove_profile(profile_dir);
    result
}

fn run_window(
    browser: &Path,
    profile_dir: &Path,
    cancel: &AtomicBool,
) -> Result<WebTokens, LoginError> {
    let port = free_loopback_port().map_err(|e| LoginError::Browser(e.to_string()))?;
    let mut profile_arg = std::ffi::OsString::from("--user-data-dir=");
    profile_arg.push(profile_dir);
    let mut child = Command::new(browser)
        .arg(profile_arg)
        .arg(format!("--remote-debugging-port={port}"))
        .args(["--no-first-run", "--no-default-browser-check", "--new-window"])
        .arg(SIGN_IN_URL)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| LoginError::Browser(e.to_string()))?;

    let mut devtools = None;
    let result = wait_for_session(&mut child, port, cancel, &mut devtools);
    close_browser(&mut child, devtools);
    result
}

fn wait_for_session(
    child: &mut Child,
    port: u16,
    cancel: &AtomicBool,
    devtools: &mut Option<DevTools>,
) -> Result<WebTokens, LoginError> {
    let started = Instant::now();
    let mut polls_without_refresh = 0;
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err(LoginError::Cancelled);
        }
        if !matches!(child.try_wait(), Ok(None)) {
            return Err(LoginError::WindowClosed);
        }
        if started.elapsed() > SIGN_IN_TIMEOUT {
            return Err(LoginError::TimedOut);
        }

        let Some(connection) = devtools.as_mut() else {
            match DevTools::connect(port) {
                Ok(connection) => *devtools = Some(connection),
                Err(e) if started.elapsed() > BROWSER_START_TIMEOUT => {
                    return Err(LoginError::Browser(e));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(250)),
            }
            continue;
        };
        match connection.call("Storage.getCookies") {
            Ok(result) => {
                if let Some(tokens) = tokens_from_cookies(&result) {
                    polls_without_refresh += 1;
                    if tokens.can_renew() || polls_without_refresh > REFRESH_TOKEN_GRACE_POLLS {
                        return Ok(tokens);
                    }
                }
            }
            Err(e) => {
                // Closing the window drops the connection slightly before the process is gone.
                return Err(if wait_for_exit(child, Duration::from_secs(2)) {
                    LoginError::WindowClosed
                } else {
                    LoginError::Browser(e)
                });
            }
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

fn tokens_from_cookies(result: &Value) -> Option<WebTokens> {
    let cookies = result.get("cookies")?.as_array()?;
    let value = |name: &str| {
        cookies.iter().find_map(|cookie| {
            let domain = cookie.get("domain")?.as_str()?.trim_start_matches('.');
            let ours = domain == "soundcloud.com" || domain.ends_with(".soundcloud.com");
            (ours && cookie.get("name")?.as_str()? == name)
                .then(|| cookie.get("value")?.as_str())
                .flatten()
        })
    };
    WebTokens::new(value("oauth_token")?, value("oauth_refresh_token"))
}

fn close_browser(child: &mut Child, devtools: Option<DevTools>) {
    if let Some(mut connection) = devtools {
        let _ = connection.call("Browser.close");
    }
    if !wait_for_exit(child, BROWSER_EXIT_TIMEOUT) {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn wait_for_exit(child: &mut Child, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !matches!(child.try_wait(), Ok(None)) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

/// The browser's helper processes may hold files for a moment after the main one has exited.
fn remove_profile(dir: &Path) {
    for _ in 0..15 {
        if !dir.exists() || fs::remove_dir_all(dir).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn free_loopback_port() -> std::io::Result<u16> {
    Ok(TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
        .local_addr()?
        .port())
}

/// A DevTools protocol connection to the browser: just enough WebSocket for short JSON calls.
struct DevTools {
    stream: TcpStream,
    next_id: u64,
}

impl DevTools {
    fn connect(port: u16) -> Result<Self, String> {
        let version = http_get_json(port, "/json/version")?;
        let endpoint = version
            .get("webSocketDebuggerUrl")
            .and_then(Value::as_str)
            .and_then(|url| url.find("/devtools/").map(|at| url[at..].to_string()))
            .ok_or("no DevTools endpoint")?;

        let mut stream = open_loopback(port)?;
        // The key only proves that the peer speaks WebSocket, so a constant is fine.
        write!(
            stream,
            "GET {endpoint} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\n\
             Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
             Sec-WebSocket-Version: 13\r\n\r\n"
        )
        .map_err(|e| e.to_string())?;
        let head = read_http_head(&mut stream)?;
        if !head.starts_with("HTTP/1.1 101") {
            return Err("DevTools refused the connection".to_string());
        }
        Ok(Self { stream, next_id: 0 })
    }

    fn call(&mut self, method: &str) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        let request = serde_json::json!({ "id": id, "method": method }).to_string();
        write_frame(&mut self.stream, OP_TEXT, request.as_bytes()).map_err(|e| e.to_string())?;
        loop {
            let message = read_message(&mut self.stream)?;
            let mut answer: Value = serde_json::from_slice(&message).map_err(|e| e.to_string())?;
            if answer.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if let Some(error) = answer.get("error") {
                return Err(format!("{method}: {error}"));
            }
            return Ok(answer["result"].take());
        }
    }
}

const OP_TEXT: u8 = 0x1;
const OP_CLOSE: u8 = 0x8;
const OP_PING: u8 = 0x9;
const OP_PONG: u8 = 0xA;

/// Writes one final frame. Clients must set the mask bit; a zero mask leaves the payload as is.
fn write_frame(stream: &mut impl Write, opcode: u8, payload: &[u8]) -> std::io::Result<()> {
    let mut frame = Vec::with_capacity(payload.len() + 14);
    frame.push(0x80 | opcode);
    match payload.len() {
        len @ 0..=125 => frame.push(0x80 | len as u8),
        len @ 126..=0xFFFF => {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(len as u16).to_be_bytes());
        }
        len => {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }
    }
    frame.extend_from_slice(&[0; 4]);
    frame.extend_from_slice(payload);
    stream.write_all(&frame)
}

/// Reads one whole message, joining fragments and answering pings on the way.
fn read_message(stream: &mut (impl Read + Write)) -> Result<Vec<u8>, String> {
    let mut message = Vec::new();
    loop {
        let mut head = [0u8; 2];
        stream.read_exact(&mut head).map_err(|e| e.to_string())?;
        let is_final = head[0] & 0x80 != 0;
        let len = match head[1] & 0x7F {
            126 => {
                let mut ext = [0u8; 2];
                stream.read_exact(&mut ext).map_err(|e| e.to_string())?;
                u64::from(u16::from_be_bytes(ext))
            }
            127 => {
                let mut ext = [0u8; 8];
                stream.read_exact(&mut ext).map_err(|e| e.to_string())?;
                u64::from_be_bytes(ext)
            }
            short => u64::from(short),
        };
        if len > (MAX_MESSAGE_BYTES - message.len()) as u64 {
            return Err("DevTools message is too large".to_string());
        }
        let mut payload = vec![0u8; len as usize];
        stream.read_exact(&mut payload).map_err(|e| e.to_string())?;
        match head[0] & 0x0F {
            OP_CLOSE => return Err("DevTools connection closed".to_string()),
            OP_PING => write_frame(stream, OP_PONG, &payload).map_err(|e| e.to_string())?,
            OP_PONG => {}
            _ => {
                message.extend_from_slice(&payload);
                if is_final {
                    return Ok(message);
                }
            }
        }
    }
}

fn open_loopback(port: u16) -> Result<TcpStream, String> {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))
        .map_err(|e| e.to_string())?;
    stream
        .set_read_timeout(Some(IO_TIMEOUT))
        .and_then(|()| stream.set_write_timeout(Some(IO_TIMEOUT)))
        .map_err(|e| e.to_string())?;
    Ok(stream)
}

fn read_http_head(stream: &mut impl Read) -> Result<String, String> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 16 * 1024 {
            return Err("unexpected DevTools answer".to_string());
        }
        stream.read_exact(&mut byte).map_err(|e| e.to_string())?;
        head.push(byte[0]);
    }
    Ok(String::from_utf8_lossy(&head).into_owned())
}

fn http_get_json(port: u16, path: &str) -> Result<Value, String> {
    let mut stream = open_loopback(port)?;
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    )
    .map_err(|e| e.to_string())?;
    let head = read_http_head(&mut stream)?;
    let length = head
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.trim().eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse::<usize>().ok())
        .filter(|&len| len <= MAX_MESSAGE_BYTES)
        .ok_or("unexpected DevTools answer")?;
    let mut body = vec![0u8; length];
    stream.read_exact(&mut body).map_err(|e| e.to_string())?;
    serde_json::from_slice(&body).map_err(|e| e.to_string())
}

/// `browser.exe` is Yandex Browser. Other Chromium builds usually register as `chrome.exe`.
#[cfg(target_os = "windows")]
fn find_browser() -> Option<PathBuf> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    const NAMES: [&str; 5] = [
        "chrome.exe",
        "msedge.exe",
        "brave.exe",
        "vivaldi.exe",
        "browser.exe",
    ];
    NAMES.iter().find_map(|name| {
        [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
            .into_iter()
            .filter_map(|root| registered_app_path(root, name))
            .find(|path| path.is_file())
    })
}

#[cfg(target_os = "windows")]
fn registered_app_path(
    root: windows_sys::Win32::System::Registry::HKEY,
    exe: &str,
) -> Option<PathBuf> {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{RegGetValueW, RRF_RT_REG_SZ};

    let key: Vec<u16> =
        format!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\App Paths\\{exe}\0")
            .encode_utf16()
            .collect();
    let mut buf = [0u16; 1024];
    let mut size = std::mem::size_of_val(&buf) as u32;
    let status = unsafe {
        RegGetValueW(
            root,
            key.as_ptr(),
            std::ptr::null(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let path = String::from_utf16(&buf[..len]).ok()?;
    Some(PathBuf::from(path.trim().trim_matches('"')))
}

#[cfg(not(target_os = "windows"))]
fn find_browser() -> Option<PathBuf> {
    const NAMES: [&str; 7] = [
        "google-chrome-stable",
        "google-chrome",
        "chromium",
        "chromium-browser",
        "microsoft-edge-stable",
        "brave-browser",
        "vivaldi-stable",
    ];
    let path = std::env::var_os("PATH")?;
    NAMES.iter().find_map(|name| {
        std::env::split_paths(&path)
            .map(|dir| dir.join(name))
            .find(|candidate| candidate.is_file())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// Separate in and out buffers, like a socket.
    struct Pipe {
        input: Cursor<Vec<u8>>,
        output: Vec<u8>,
    }

    impl Read for Pipe {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.input.read(buf)
        }
    }

    impl Write for Pipe {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.output.write(buf)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn server_frame(first_byte: u8, payload: &[u8]) -> Vec<u8> {
        let mut frame = vec![first_byte];
        if payload.len() < 126 {
            frame.push(payload.len() as u8);
        } else {
            frame.push(126);
            frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        }
        frame.extend_from_slice(payload);
        frame
    }

    #[test]
    fn takes_tokens_only_from_soundcloud_cookies() {
        let cookies = serde_json::json!({ "cookies": [
            { "domain": ".notsoundcloud.com", "name": "oauth_token", "value": "wrong_token_1" },
            { "domain": ".soundcloud.com", "name": "sc_session", "value": "anonymous" },
            { "domain": ".soundcloud.com", "name": "oauth_token", "value": "access_token_1" },
            { "domain": "soundcloud.com", "name": "oauth_refresh_token", "value": "refresh_token_1" },
        ]});
        assert!(
            tokens_from_cookies(&cookies)
                == WebTokens::new("access_token_1", Some("refresh_token_1"))
        );

        let anonymous = serde_json::json!({ "cookies": [
            { "domain": ".soundcloud.com", "name": "sc_session", "value": "anonymous" },
        ]});
        assert!(tokens_from_cookies(&anonymous).is_none());
    }

    #[test]
    fn joins_fragments_and_answers_pings() {
        let long = vec![b'x'; 300];
        let mut input = server_frame(OP_TEXT, b"{\"a\":");
        input.extend(server_frame(0x80 | OP_PING, b"hi"));
        input.extend(server_frame(0x80, &long));
        let mut pipe = Pipe {
            input: Cursor::new(input),
            output: Vec::new(),
        };
        let message = read_message(&mut pipe).unwrap();
        assert_eq!(message.len(), 5 + 300);
        assert_eq!(
            pipe.output,
            [0x80 | OP_PONG, 0x80 | 2, 0, 0, 0, 0, b'h', b'i']
        );
    }

    #[test]
    fn refuses_oversized_messages_and_reports_close() {
        let mut huge = vec![0x80 | OP_TEXT, 127];
        huge.extend_from_slice(&u64::MAX.to_be_bytes());
        for input in [huge, server_frame(0x80 | OP_CLOSE, b"")] {
            let mut pipe = Pipe {
                input: Cursor::new(input),
                output: Vec::new(),
            };
            assert!(read_message(&mut pipe).is_err());
        }
    }

    /// Opens a real browser window: `cargo test real_browser -- --ignored`.
    #[test]
    #[ignore]
    fn real_browser_window_opens_closes_and_leaves_nothing_behind() {
        let dir = std::env::temp_dir().join(format!("rustcloud_login_{}", std::process::id()));
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(8));
            stop.store(true, Ordering::Release);
        });
        let started = Instant::now();
        let result = sign_in(&dir, &cancel);
        assert!(matches!(result, Err(LoginError::Cancelled)));
        assert!(started.elapsed() > Duration::from_secs(7));
        assert!(!dir.exists());
    }
}
