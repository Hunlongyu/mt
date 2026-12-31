//! A stroke belongs to the window under the press, even when another app
//! has focus. Only the action worker may activate it or send input.
use super::{GESTURE_TAG, gesture_input::LAUNCHER_REVISION};
use crate::gestures::{Action, Point, Rule};
use nsh_platform_windows::windows::{
    Win32::{
        Foundation::{HANDLE, HWND, LPARAM, POINT, RECT, WAIT_TIMEOUT, WPARAM},
        Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromRect},
        Security::{
            GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation,
            SECURITY_MAX_SID_SIZE, TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenIntegrityLevel,
        },
        System::{
            Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize},
            SystemServices::SECURITY_MANDATORY_HIGH_RID,
            Threading::{
                GetCurrentProcess, GetCurrentProcessId, OpenProcess, OpenProcessToken,
                PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
                QueryFullProcessImageNameW, WaitForSingleObject,
            },
        },
        UI::{
            Input::KeyboardAndMouse::{self as key, INPUT, INPUT_0, VIRTUAL_KEY},
            Shell::{Common::ITEMIDLIST, ILCreateFromPathW, SHOpenFolderAndSelectItems},
            WindowsAndMessaging::{self as wm, GetForegroundWindow},
        },
    },
    core::{Owned, PCWSTR, PWSTR},
};
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

const CHANGED: &str = "目标窗口已改变，手势已取消";
const REFUSED: &str = "系统拒绝了手势操作";
const BUSY: &str = "请松开按键后再执行手势";
const DIRECTORY_ERROR: &str = "无法打开程序所在文件夹";

#[derive(Clone, Copy, PartialEq, Eq)]
struct Window {
    handle: isize,
    pid: u32,
    thread: u32,
}

impl Window {
    fn identify(window: HWND) -> Option<Self> {
        let mut pid = 0;
        // SAFETY: non-owning window query with a local output.
        let thread = unsafe { wm::GetWindowThreadProcessId(window, Some(&mut pid)) };
        (thread != 0 && pid != 0).then_some(Self {
            handle: window.0 as isize,
            pid,
            thread,
        })
    }

    fn foreground() -> Option<Self> {
        // SAFETY: no activation, only query the current foreground.
        Self::identify(unsafe { GetForegroundWindow() })
    }

    fn at(Point { x, y }: Point) -> Option<Self> {
        // SAFETY: GA_ROOT stops at the top-level window. Owned popups and
        // menus must never inherit permission from their launcher owner.
        unsafe {
            Self::identify(wm::GetAncestor(
                wm::WindowFromPoint(POINT { x, y }),
                wm::GA_ROOT,
            ))
        }
    }

    fn hwnd(self) -> HWND {
        HWND(self.handle as _)
    }
}

fn integrity(process: HANDLE) -> Option<u32> {
    #[repr(C)]
    struct Label {
        info: TOKEN_MANDATORY_LABEL,
        sid: [u8; SECURITY_MAX_SID_SIZE as usize],
    }
    let mut token = Owned::<HANDLE>::default();
    let mut buffer = std::mem::MaybeUninit::<Label>::uninit();
    let mut len = 0;
    // SAFETY: query-only token, owned until return. The kernel writes an
    // aligned label and variable-sized SID to the same scratch buffer.
    unsafe {
        OpenProcessToken(process, TOKEN_QUERY, &mut *token).ok()?;
        GetTokenInformation(
            *token,
            TokenIntegrityLevel,
            Some(buffer.as_mut_ptr().cast()),
            size_of::<Label>() as u32,
            &mut len,
        )
        .ok()?;
        let sid = (*buffer.as_ptr()).info.Label.Sid;
        let last = (*GetSidSubAuthorityCount(sid)).checked_sub(1)?;
        Some(*GetSidSubAuthority(sid, u32::from(last)))
    }
}

fn image_name(process: HANDLE) -> Option<Vec<u16>> {
    for capacity in [512, 32768] {
        let mut path = vec![0; capacity];
        let mut len = capacity as u32;
        // SAFETY: len counts UTF-16 code units in our writable buffer.
        let result = unsafe {
            QueryFullProcessImageNameW(
                process,
                PROCESS_NAME_WIN32,
                PWSTR(path.as_mut_ptr()),
                &mut len,
            )
        };
        if result.is_ok() && (len as usize) < capacity {
            path.truncate(len as usize + 1);
            return Some(path);
        }
    }
    None
}

#[derive(Clone)]
pub(super) struct Target {
    window: Window,
    foreground: Window,
    // A live process handle distinguishes an exited process from a recycled
    // PID. Only numeric window identities cross the thread boundary.
    owner: Arc<OwnedHandle>,
    process: String,
    elevated: bool,
    desktop: bool,
    epoch: Option<(Arc<AtomicUsize>, usize)>,
    launcher_revision: Option<usize>,
}

impl Target {
    pub(super) fn at(point: Point, launcher: Option<isize>, allow_admin: bool) -> Option<Self> {
        Self::from_window(Window::at(point)?, launcher, allow_admin)
    }

    fn from_window(window: Window, launcher: Option<isize>, allow_admin: bool) -> Option<Self> {
        let revision = LAUNCHER_REVISION.load(Ordering::SeqCst);
        let foreground = Window::foreground()?;
        let hwnd = window.hwnd();
        // SAFETY: no cross-thread messages or Shell calls during admission.
        // The process handle is owned immediately and all outputs are local.
        unsafe {
            let own = window.pid == GetCurrentProcessId();
            if own && launcher != Some(window.handle) {
                return None;
            }
            let handle = OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                false,
                window.pid,
            )
            .ok()?;
            let owner = Arc::new(OwnedHandle::from_raw_handle(handle.0));
            let level = integrity(handle)?;
            let elevated = level == SECURITY_MANDATORY_HIGH_RID as u32;
            if level > SECURITY_MANDATORY_HIGH_RID as u32
                || (elevated && (!allow_admin || foreground != window || own))
                || (!elevated && level > integrity(GetCurrentProcess())?)
            {
                return None;
            }
            let path = image_name(handle)?;
            let name = path
                .strip_suffix(&[0])?
                .rsplit(|&c| c == b'\\' as u16)
                .next()?;
            if name.is_empty() {
                return None;
            }
            let mut class = [0u16; 64];
            let count = wm::GetClassNameW(hwnd, &mut class) as usize;
            let named = |s: &str| class[..count].iter().copied().eq(s.encode_utf16());
            if count == 0 || named("#32768") {
                return None;
            }
            let target = Self {
                window,
                foreground,
                owner,
                elevated,
                process: String::from_utf16(name).ok()?.to_lowercase(),
                desktop: hwnd == wm::GetShellWindow() || named("Progman") || named("WorkerW"),
                epoch: None,
                launcher_revision: own.then_some(revision),
            };
            target.valid().then_some(target)
        }
    }

    pub(super) fn process(&self) -> &str {
        &self.process
    }

    pub(super) fn with_epoch(mut self, current: Arc<AtomicUsize>, expected: usize) -> Self {
        self.epoch = Some((current, expected));
        self
    }

    pub(super) fn current(&self) -> bool {
        self.launcher_revision
            .is_none_or(|expected| LAUNCHER_REVISION.load(Ordering::SeqCst) == expected)
            && self
                .epoch
                .as_ref()
                .is_none_or(|(now, expected)| now.load(Ordering::Acquire) == *expected)
    }

    pub(super) fn is_launcher(&self) -> bool {
        self.launcher_revision.is_some()
    }

    pub(super) fn admin_target(&self) -> Option<(isize, u32)> {
        self.elevated
            .then_some((self.window.handle, self.window.pid))
    }

    pub(super) fn scale(point: Point) -> f32 {
        use windows_sys::Win32::{
            Foundation::POINT,
            Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromPoint},
            UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
        };
        let (mut x, mut y) = (96u32, 96u32);
        // SAFETY: only query the monitor under the original press, never the
        // target app's DPI awareness or the screen where the stroke ended.
        unsafe {
            let monitor = MonitorFromPoint(
                POINT {
                    x: point.x,
                    y: point.y,
                },
                MONITOR_DEFAULTTONEAREST,
            );
            if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) < 0 {
                return 1.0;
            }
        }
        x as f32 / 96.0
    }

    pub(super) fn allows(&self, action: Action) -> bool {
        (!self.elevated || super::gesture_admin::permitted(action))
            && !(self.desktop && matches!(action, Action::Minimize | Action::CloseWindow))
    }

    pub(super) fn same_window(&self, point: Point) -> bool {
        Window::at(point) == Some(self.window)
    }

    pub(super) fn fullscreen(&self) -> bool {
        if self.desktop || self.is_launcher() {
            return false;
        }
        let window = self.window.hwnd();
        let mut rect = RECT::default();
        let mut monitor = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: read only the window style and physical monitor bounds.
        // A maximized application can overhang a monitor with its resize frame.
        unsafe {
            if wm::GetWindowRect(window, &mut rect).is_err()
                || !GetMonitorInfoW(MonitorFromRect(&rect, MONITOR_DEFAULTTONULL), &mut monitor)
                    .as_bool()
            {
                return false;
            }
            let bounds = monitor.rcMonitor;
            rect.left <= bounds.left
                && rect.top <= bounds.top
                && rect.right >= bounds.right
                && rect.bottom >= bounds.bottom
                && wm::GetWindowLongW(window, wm::GWL_STYLE) as u32
                    & (wm::WS_DLGFRAME | wm::WS_THICKFRAME).0
                    == 0
                && wm::GetWindowLongW(window, wm::GWL_EXSTYLE) as u32
                    & (wm::WS_EX_WINDOWEDGE | wm::WS_EX_TOOLWINDOW).0
                    == 0
        }
    }

    fn live(&self, minimized: bool) -> bool {
        let hwnd = self.window.hwnd();
        // SAFETY: zero timeout polls our owned process without blocking.
        unsafe {
            WaitForSingleObject(HANDLE(self.owner.as_raw_handle()), 0) == WAIT_TIMEOUT
                && Window::identify(hwnd) == Some(self.window)
                && wm::IsWindowVisible(hwnd).as_bool()
                && key::IsWindowEnabled(hwnd).as_bool()
                && wm::IsIconic(hwnd).as_bool() == minimized
        }
    }

    pub(super) fn valid(&self) -> bool {
        self.live(false) && Window::foreground() == Some(self.foreground) && self.current()
    }

    fn active(&self) -> bool {
        self.live(false) && Window::foreground() == Some(self.window) && self.current()
    }

    fn activate(&self) -> Result<(), &'static str> {
        const FAILED: &str = "无法激活目标窗口，手势已取消";
        if !self.valid() {
            return Err(CHANGED);
        }
        if self.window == self.foreground {
            return Ok(());
        }
        let hwnd = self.window.hwnd();
        // SAFETY: the worker requests activation of the original window only.
        // A swallowed press may not grant foreground permission. A tagged
        // relative move of (0, 0) can request an input turn without clicking.
        unsafe {
            if !wm::SetForegroundWindow(hwnd).as_bool() && !self.active() {
                let request = INPUT {
                    r#type: key::INPUT_MOUSE,
                    Anonymous: INPUT_0 {
                        mi: key::MOUSEINPUT {
                            dwFlags: key::MOUSEEVENTF_MOVE,
                            dwExtraInfo: GESTURE_TAG,
                            ..Default::default()
                        },
                    },
                };
                if !self.valid()
                    || !keys_released(&[])
                    || key::SendInput(&[request], size_of::<INPUT>() as i32) != 1
                    || !self.valid()
                    || !wm::SetForegroundWindow(hwnd).as_bool()
                {
                    return Err(FAILED);
                }
            }
            // Foreground requests can be asynchronous. Bound the wait and
            // confirm actual activation rather than trusting a positive return.
            if !self.active()
                && (wm::SendMessageTimeoutW(
                    hwnd,
                    wm::WM_NULL,
                    WPARAM(0),
                    LPARAM(0),
                    wm::SMTO_ABORTIFHUNG | wm::SMTO_BLOCK | wm::SMTO_ERRORONEXIT,
                    100,
                    None,
                )
                .0 == 0
                    || !self.active())
            {
                return Err(FAILED);
            }
        }
        Ok(())
    }

    fn send(&self, keys: &[VIRTUAL_KEY]) -> Result<(), &'static str> {
        if !keys_released(keys) {
            return Err(BUSY);
        }
        self.activate()?;
        let events = keystrokes(keys);
        if !keys_released(keys) || !self.active() {
            return Err(CHANGED);
        }
        // SAFETY: one contiguous down/up batch. On partial insertion release
        // only keys whose down event went through and whose up did not.
        let sent = unsafe { key::SendInput(&events, size_of::<INPUT>() as i32) } as usize;
        if sent == events.len() {
            return Ok(());
        }
        let held = sent.min(events.len().saturating_sub(sent));
        if held > 0 {
            unsafe { key::SendInput(&events[events.len() - held..], size_of::<INPUT>() as i32) };
        }
        Err(REFUSED)
    }

    fn open_directory(&self) -> Result<(), &'static str> {
        struct Apartment;
        impl Drop for Apartment {
            fn drop(&mut self) {
                // SAFETY: paired with successful initialization on this worker.
                unsafe { CoUninitialize() }
            }
        }
        struct Item(*mut ITEMIDLIST);
        impl Drop for Item {
            fn drop(&mut self) {
                // SAFETY: uniquely owned PIDL from ILCreateFromPathW.
                unsafe { CoTaskMemFree(Some(self.0.cast())) }
            }
        }
        let path = image_name(HANDLE(self.owner.as_raw_handle())).ok_or(DIRECTORY_ERROR)?;
        // SAFETY: the path comes exclusively from the process image query.
        // Zero children means show the containing folder and select the image.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED)
                .ok()
                .map_err(|_| DIRECTORY_ERROR)?;
            let _com = Apartment;
            let item = Item(ILCreateFromPathW(PCWSTR(path.as_ptr())));
            if item.0.is_null() {
                return Err(DIRECTORY_ERROR);
            }
            if !self.valid() {
                return Err(CHANGED);
            }
            SHOpenFolderAndSelectItems(item.0, None, 0).map_err(|_| DIRECTORY_ERROR)
        }
    }
}

fn keys_released(keys: &[VIRTUAL_KEY]) -> bool {
    [
        key::VK_CONTROL,
        key::VK_MENU,
        key::VK_SHIFT,
        key::VK_LWIN,
        key::VK_RWIN,
    ]
    .iter()
    .chain(keys)
    // SAFETY: only the held state of modifiers and outgoing keys is read.
    .all(|k| unsafe { key::GetAsyncKeyState(i32::from(k.0)) >= 0 })
}

fn keystrokes(keys: &[VIRTUAL_KEY]) -> Vec<INPUT> {
    keys.iter()
        .chain(keys.iter().rev())
        .enumerate()
        .map(|(i, &vk)| {
            let mut flags = key::KEYBD_EVENT_FLAGS::default();
            if matches!(
                vk,
                key::VK_HOME
                    | key::VK_END
                    | key::VK_UP
                    | key::VK_DOWN
                    | key::VK_INSERT
                    | key::VK_PRIOR
                    | key::VK_NEXT
                    | key::VK_LWIN
                    | key::VK_LEFT
                    | key::VK_RIGHT
                    | key::VK_DELETE
                    | key::VK_VOLUME_UP
                    | key::VK_VOLUME_DOWN
                    | key::VK_VOLUME_MUTE
                    | key::VK_MEDIA_PLAY_PAUSE
            ) {
                flags |= key::KEYEVENTF_EXTENDEDKEY;
            }
            if i >= keys.len() {
                flags |= key::KEYEVENTF_KEYUP;
            }
            INPUT {
                r#type: key::INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: key::KEYBDINPUT {
                        wVk: vk,
                        dwFlags: flags,
                        dwExtraInfo: GESTURE_TAG,
                        ..Default::default()
                    },
                },
            }
        })
        .collect()
}

/// A property is tied to the lifetime of the window itself, unlike a numeric
/// HWND that can be recycled even inside the same process.
struct Minimized {
    target: Target,
    property: Vec<u16>,
}

impl Minimized {
    fn mark(target: &Target) -> Option<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(1);
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let property = format!("mt.gesture.minimized.{}.{serial}\0", std::process::id())
            .encode_utf16()
            .collect::<Vec<_>>();
        let hwnd = target.window.hwnd();
        // SAFETY: unique process-local name with no pointer to application data.
        unsafe { wm::SetPropW(hwnd, PCWSTR(property.as_ptr()), Some(hwnd.into())) }.ok()?;
        // The press epoch expires independently of the saved window.
        let mut target = target.clone();
        target.epoch = None;
        Some(Self { target, property })
    }

    fn marked(&self) -> bool {
        let hwnd = self.target.window.hwnd();
        // SAFETY: property key remains null-terminated for this lookup.
        unsafe { wm::GetPropW(hwnd, PCWSTR(self.property.as_ptr())) == hwnd.into() }
    }
}

impl Drop for Minimized {
    fn drop(&mut self) {
        if self.marked() {
            // SAFETY: remove only this instance's marker. Its value is borrowed.
            unsafe {
                let _ = wm::RemovePropW(self.target.window.hwnd(), PCWSTR(self.property.as_ptr()));
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Actions {
    minimized: Option<Minimized>,
}

impl Actions {
    pub(super) fn execute_rule(
        &mut self,
        target: &Target,
        rule: &Rule,
    ) -> Result<(), &'static str> {
        if !target.valid() || target.elevated {
            return Err(CHANGED);
        }
        match rule.action {
            Action::Shortcut => target.send(&crate::gestures::shortcut::keys(&rule.value)?),
            Action::Open => super::launcher::open_with(&rule.value, "", "", false, &[])
                .map_err(|_| "无法打开手势目标，请检查路径或默认应用"),
            other => self.execute(target, other),
        }
    }

    fn execute(&mut self, target: &Target, action: Action) -> Result<(), &'static str> {
        use Action::*;
        if matches!(action, NoOp) {
            return Ok(());
        }
        if !target.valid() {
            return Err(CHANGED);
        }
        let mut hwnd = target.window.hwnd();
        if !target.allows(action) {
            return Ok(());
        }
        let recall = target.desktop && matches!(action, ToggleMaximize | Maximize | Restore);
        if recall {
            let Some(last) = self.minimized.take() else {
                return Ok(());
            };
            if !last.target.live(true) || !last.marked() {
                return Ok(());
            }
            hwnd = last.target.window.hwnd();
        }
        // SAFETY: direct window commands use the validated target only. The
        // desktop can recall a single marked window, never the active app.
        let show = match action {
            Minimize => wm::SW_MINIMIZE,
            Restore => wm::SW_RESTORE,
            ToggleMaximize if !recall && unsafe { wm::IsZoomed(hwnd).as_bool() } => wm::SW_RESTORE,
            ToggleMaximize | Maximize => wm::SW_MAXIMIZE,
            CloseWindow => {
                return unsafe { wm::PostMessageW(Some(hwnd), wm::WM_CLOSE, WPARAM(0), LPARAM(0)) }
                    .map_err(|_| REFUSED);
            }
            OpenDirectory => return target.open_directory(),
            Shortcut | Open => return Err(REFUSED),
            _ => return target.send(shortcut(action)),
        };
        let marker = if matches!(action, Minimize) {
            Minimized::mark(target)
        } else {
            None
        };
        if !target.valid() {
            return Err(CHANGED);
        }
        unsafe {
            if !wm::ShowWindowAsync(hwnd, show).as_bool() {
                return Err(REFUSED);
            }
            if recall {
                let _ = wm::SetForegroundWindow(hwnd);
            }
        }
        if matches!(action, Minimize) {
            self.minimized = marker;
        }
        Ok(())
    }
}

// The elevated process accepts only a small set of commands for the original
// foreground, high-integrity window. It never loads the user's gesture file.
fn elevated_target(handle: isize, pid: u32) -> Result<Target, &'static str> {
    let window = Window::foreground().ok_or(CHANGED)?;
    if window.handle != handle || window.pid != pid {
        return Err(CHANGED);
    }
    Target::from_window(window, None, true)
        .filter(|target| target.elevated && !target.desktop && target.active())
        .ok_or(CHANGED)
}

pub(super) fn execute_elevated(
    handle: isize,
    pid: u32,
    action: Action,
) -> Result<(), &'static str> {
    if !super::gesture_admin::permitted(action) || !keys_released(&[]) {
        return Err(REFUSED);
    }
    let target = elevated_target(handle, pid)?;
    Actions::default().execute(&target, action)
}

pub(super) fn elevated_menu(handle: isize, pid: u32) -> Result<(), &'static str> {
    let target = elevated_target(handle, pid)?;
    let mut cursor = POINT::default();
    // SAFETY: use the live hit test and cursor position, never client-supplied
    // coordinates or a generic input event. The recipient is rechecked below.
    unsafe {
        wm::GetCursorPos(&mut cursor).map_err(|_| CHANGED)?;
        if !keys_released(&[key::VK_RBUTTON, key::VK_LBUTTON])
            || !target.same_window(Point {
                x: cursor.x,
                y: cursor.y,
            })
            || !target.active()
        {
            return Err(CHANGED);
        }
        let child = wm::WindowFromPoint(cursor);
        if wm::GetAncestor(child, wm::GA_ROOT) != target.window.hwnd()
            || Window::identify(child).is_none_or(|w| w.pid != pid)
        {
            return Err(CHANGED);
        }
        let xy = (cursor.x as u16 as u32) | ((cursor.y as u16 as u32) << 16);
        wm::PostMessageW(
            Some(child),
            wm::WM_CONTEXTMENU,
            WPARAM(child.0 as usize),
            LPARAM(xy as isize),
        )
        .map_err(|_| REFUSED)
    }
}

fn shortcut(action: Action) -> &'static [VIRTUAL_KEY] {
    use Action::*;
    match action {
        Bottom => &[key::VK_CONTROL, key::VK_END],
        Top => &[key::VK_CONTROL, key::VK_HOME],
        Delete => &[key::VK_DELETE],
        Back => &[key::VK_MENU, key::VK_LEFT],
        Forward => &[key::VK_MENU, key::VK_RIGHT],
        Cancel => &[key::VK_ESCAPE],
        Refresh => &[key::VK_F5],
        CloseTab => &[key::VK_CONTROL, key::VK_W],
        NewTab => &[key::VK_CONTROL, key::VK_T],
        Copy => &[key::VK_CONTROL, key::VK_C],
        Paste => &[key::VK_CONTROL, key::VK_V],
        VolumeUp => &[key::VK_VOLUME_UP],
        VolumeDown => &[key::VK_VOLUME_DOWN],
        Mute => &[key::VK_VOLUME_MUTE],
        PlayPause => &[key::VK_MEDIA_PLAY_PAUSE],
        Minimize | ToggleMaximize | Maximize | Restore | CloseWindow | OpenDirectory | NoOp
        | Shortcut | Open => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trace(action: Action) -> Vec<(VIRTUAL_KEY, key::KEYBD_EVENT_FLAGS)> {
        keystrokes(shortcut(action))
            .into_iter()
            .map(|event| {
                assert_eq!(event.r#type, key::INPUT_KEYBOARD);
                // SAFETY: keystrokes constructs only keyboard records.
                let k = unsafe { event.Anonymous.ki };
                assert_eq!(k.dwExtraInfo, GESTURE_TAG);
                (k.wVk, k.dwFlags)
            })
            .collect()
    }

    #[test]
    fn refresh_is_a_single_unmodified_f5_press_and_release() {
        assert_eq!(
            trace(Action::Refresh),
            [
                (key::VK_F5, key::KEYBD_EVENT_FLAGS::default()),
                (key::VK_F5, key::KEYEVENTF_KEYUP),
            ]
        );
        assert_eq!(shortcut(Action::Delete), &[key::VK_DELETE]);
        assert_eq!(shortcut(Action::Cancel), &[key::VK_ESCAPE]);
        assert!(shortcut(Action::NoOp).is_empty());
    }

    #[test]
    fn shortcut_releases_in_reverse_order_including_extended_keys() {
        assert_eq!(
            trace(Action::Back),
            [
                (key::VK_MENU, key::KEYBD_EVENT_FLAGS::default()),
                (key::VK_LEFT, key::KEYEVENTF_EXTENDEDKEY),
                (
                    key::VK_LEFT,
                    key::KEYEVENTF_EXTENDEDKEY | key::KEYEVENTF_KEYUP
                ),
                (key::VK_MENU, key::KEYEVENTF_KEYUP),
            ]
        );
        assert_eq!(shortcut(Action::CloseTab), &[key::VK_CONTROL, key::VK_W]);
    }
}
