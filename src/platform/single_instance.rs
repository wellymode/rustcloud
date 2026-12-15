//! Single-instance process guard.
//!
//! Prevents launching duplicate RustCloud processes (and duplicate tray icons).
//! When a second instance starts, it signals the running instance's named Win32
//! auto-reset event so the existing window immediately restores from tray and
//! focuses, then the second process exits cleanly.

use std::sync::Arc;

#[cfg(target_os = "windows")]
mod win {
    use super::*;
    use std::ptr;
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE,
    };
    use windows_sys::Win32::System::Threading::{
        CreateEventW, CreateMutexW, OpenEventW, SetEvent, WaitForSingleObject,
        EVENT_MODIFY_STATE, INFINITE,
    };

    const MUTEX_NAME: &str = "Local\\RustCloud_SingleInstance_Mutex_v1";
    const WAKE_EVENT_NAME: &str = "Local\\RustCloud_WakeExisting_Event_v1";

    fn to_wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub struct SingleInstanceGuard {
        mutex: isize,
        wake_event: isize,
        stop: Arc<AtomicBool>,
    }

    impl SingleInstanceGuard {
        pub fn acquire() -> Option<Self> {
            Self::acquire_named(MUTEX_NAME, WAKE_EVENT_NAME)
        }

        pub(crate) fn acquire_named(mutex_name: &str, wake_event_name: &str) -> Option<Self> {
            let mutex_w = to_wide_null(mutex_name);
            let event_w = to_wide_null(wake_event_name);

            unsafe {
                let mutex: HANDLE = CreateMutexW(ptr::null(), 0, mutex_w.as_ptr());
                if mutex.is_null() {
                    // Fail open if OS refuses handle creation so the app stays usable.
                    return Some(Self {
                        mutex: 0,
                        wake_event: 0,
                        stop: Arc::new(AtomicBool::new(false)),
                    });
                }

                if GetLastError() == ERROR_ALREADY_EXISTS {
                    // Another RustCloud instance is already running — wake it up and exit.
                    let existing_ev = OpenEventW(EVENT_MODIFY_STATE, 0, event_w.as_ptr());
                    if !existing_ev.is_null() {
                        let _ = SetEvent(existing_ev);
                        let _ = CloseHandle(existing_ev);
                    }
                    let _ = CloseHandle(mutex);
                    return None;
                }

                let wake_event = CreateEventW(ptr::null(), 0, 0, event_w.as_ptr());
                Some(Self {
                    mutex: mutex as isize,
                    wake_event: wake_event as isize,
                    stop: Arc::new(AtomicBool::new(false)),
                })
            }
        }

        /// Spawns a 0.0% CPU kernel-wait thread that wakes the UI whenever a
        /// secondary `rustcloud.exe` launch signals the named event.
        pub fn start_wake_listener(&self, on_wake: Arc<dyn Fn() + Send + Sync>) {
            if self.wake_event == 0 {
                return;
            }
            let ev_raw = self.wake_event;
            let stop = self.stop.clone();
            let _ = std::thread::Builder::new()
                .name("single-instance-wake".into())
                .stack_size(128 * 1024)
                .spawn(move || {
                    while !stop.load(Ordering::Acquire) {
                        let wait = unsafe { WaitForSingleObject(ev_raw as HANDLE, INFINITE) };
                        if stop.load(Ordering::Acquire) {
                            break;
                        }
                        if wait == 0 {
                            on_wake();
                        } else {
                            break;
                        }
                    }
                });
        }
    }

    impl Drop for SingleInstanceGuard {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            unsafe {
                if self.wake_event != 0 {
                    let _ = SetEvent(self.wake_event as HANDLE);
                    let _ = CloseHandle(self.wake_event as HANDLE);
                    self.wake_event = 0;
                }
                if self.mutex != 0 {
                    let _ = CloseHandle(self.mutex as HANDLE);
                    self.mutex = 0;
                }
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod stub {
    use super::*;

    pub struct SingleInstanceGuard;

    impl SingleInstanceGuard {
        pub fn acquire() -> Option<Self> {
            Some(Self)
        }

        pub fn start_wake_listener(&self, _on_wake: Arc<dyn Fn() + Send + Sync>) {}
    }
}

#[cfg(not(target_os = "windows"))]
pub use stub::SingleInstanceGuard;
#[cfg(target_os = "windows")]
pub use win::SingleInstanceGuard;

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;

    #[test]
    fn second_acquire_fails_until_first_is_dropped() {
        let pid = std::process::id();
        let m = format!("Local\\RustCloud_TestMutex_{pid}");
        let e = format!("Local\\RustCloud_TestEvent_{pid}");

        let first = SingleInstanceGuard::acquire_named(&m, &e);
        assert!(first.is_some(), "first acquire must succeed");

        let second = SingleInstanceGuard::acquire_named(&m, &e);
        assert!(second.is_none(), "second acquire while first is alive must fail");

        drop(first);

        let third = SingleInstanceGuard::acquire_named(&m, &e);
        assert!(third.is_some(), "acquire after first is dropped must succeed");
    }
}
