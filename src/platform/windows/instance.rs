//! One ordinary GUI per Windows session and data directory. The auto-reset
//! event is both the ownership marker and a payload-free request to reopen.
use std::{
    ffi::c_void,
    fs, io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::OnceLock,
};
use tokio::sync::Notify;
use windows_core::HSTRING;
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM},
    System::Threading::{
        CreateEventW, INFINITE, RegisterWaitForSingleObject, SetEvent, UnregisterWaitEx,
        WT_EXECUTEDEFAULT,
    },
    UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, EnumWindows, GetPropW, GetWindowThreadProcessId, RemovePropW,
        SetPropW,
    },
};

struct Profile {
    root: Result<PathBuf, String>,
    name: HSTRING,
}

static PROFILE: OnceLock<Profile> = OnceLock::new();
static REOPEN: Notify = Notify::const_new();

fn event_name(root: &Path) -> io::Result<HSTRING> {
    // Resolve relative paths, junctions and short names, including first run.
    fs::create_dir_all(root)?;
    let path = root.canonicalize()?;
    let key = blake3::hash(path.as_os_str().as_encoded_bytes());
    Ok(HSTRING::from(format!(r"Local\dev.hly.com.mt.{key}")))
}

pub(crate) fn start() -> io::Result<Option<Primary>> {
    let selected = crate::data::root().and_then(|root| {
        let dir = std::path::absolute(root).map_err(|_| "无法确定数据目录")?;
        let name = event_name(&dir).map_err(|_| "无法创建或访问数据目录")?;
        Ok((dir, name))
    });
    let (root, name) = match selected {
        Ok((dir, name)) => (Ok(dir), name),
        // Preserve the existing read-only error UI. No data root is opened
        // when, for example, the portable settings file is corrupt.
        Err(error) => (Err(error), HSTRING::from(r"Local\dev.hly.com.mt.invalid")),
    };
    let primary = acquire(&name)?;
    if primary.is_some() {
        PROFILE
            .set(Profile { root, name })
            .map_err(|_| io::ErrorKind::AlreadyExists)?;
    }
    Ok(primary)
}

// The engine must use exactly the directory selected before taking ownership.
pub(crate) fn data_root() -> Result<PathBuf, String> {
    PROFILE.get().ok_or("未初始化主程序实例")?.root.clone()
}

pub(crate) async fn reopened() {
    REOPEN.notified().await;
}

pub(crate) struct Primary {
    _event: OwnedHandle,
    wait: HANDLE,
}

impl Drop for Primary {
    fn drop(&mut self) {
        // SAFETY: unregister the wait and drain callbacks before closing the event.
        unsafe { UnregisterWaitEx(self.wait, INVALID_HANDLE_VALUE) };
    }
}

fn acquire(name: &HSTRING) -> io::Result<Option<Primary>> {
    // SAFETY: name is NUL-terminated. The event is non-inheritable and the
    // result of this single create/open operation decides which process wins.
    let raw = unsafe { CreateEventW(null(), 0, 0, name.as_ptr()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    let existing = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let event = unsafe { OwnedHandle::from_raw_handle(raw) };
    if existing {
        // No waiting for the GUI, even if it is still loading or unresponsive.
        // SAFETY: enumeration is synchronous and the event remains open.
        unsafe {
            EnumWindows(Some(allow_foreground), name.as_ptr() as LPARAM);
            if SetEvent(event.as_raw_handle()) == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        return Ok(None);
    }
    let mut wait = null_mut();
    // SAFETY: the wait has no borrowed context. Primary owns its event for
    // the entire registration. Windows waits without polling the NSH thread.
    if unsafe {
        RegisterWaitForSingleObject(
            &mut wait,
            raw,
            Some(reopen),
            null(),
            INFINITE,
            WT_EXECUTEDEFAULT,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(Some(Primary {
        _event: event,
        wait,
    }))
}

unsafe extern "system" fn reopen(_: *mut c_void, _: bool) {
    // A single permit survives cold start and coalesces a burst of launches.
    let _ = std::panic::catch_unwind(|| REOPEN.notify_one());
}

// Give only the existing launcher's process a chance to take focus. The
// marker is optional: a hidden, not-yet-created HWND must never affect locking.
pub(super) fn mark_launcher(hwnd: HWND, present: bool) {
    if let Some(profile) = PROFILE.get() {
        // SAFETY: called on the owning thread at subclass setup and teardown.
        unsafe {
            if present {
                SetPropW(hwnd, profile.name.as_ptr(), hwnd);
            } else {
                RemovePropW(hwnd, profile.name.as_ptr());
            }
        }
    }
}

unsafe extern "system" fn allow_foreground(hwnd: HWND, name: LPARAM) -> i32 {
    // SAFETY: EnumWindows supplies the HWND and the event name is live for
    // the duration of the synchronous enumeration. No window message is sent.
    unsafe {
        if GetPropW(hwnd, name as *const u16) != hwnd {
            return 1;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid != 0 {
            AllowSetForegroundWindow(pid);
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        task::{Context, Waker},
        time::{Duration, Instant},
    };

    #[test]
    fn one_owner_per_directory_even_before_the_first_window_and_until_exit() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("配置 Test");
        let name = event_name(&root).unwrap();
        let alias = event_name(&temp.path().join("配置 test").join(".")).unwrap();
        assert_eq!(name, alias);
        let first = acquire(&name).unwrap().unwrap();
        let other = event_name(&temp.path().join("另一个目录")).unwrap();
        let _other = acquire(&other).unwrap().unwrap();
        assert!(acquire(&alias).unwrap().is_none());

        // Even a notification sent before NSH starts waiting is delivered.
        let mut request = std::pin::pin!(reopened());
        let mut cx = Context::from_waker(Waker::noop());
        let start = Instant::now();
        while request.as_mut().poll(&mut cx).is_pending() {
            assert!(start.elapsed() < Duration::from_secs(3));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(acquire(&name).unwrap().is_none());
        drop(first);
        let _restarted = acquire(&name).unwrap().unwrap();
    }
}
