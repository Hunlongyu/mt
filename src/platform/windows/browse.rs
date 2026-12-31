//! The foreground app keeps its input queue while the clipboard is open.
use nsh_platform_windows::windows::Win32::{
    Foundation::{HWND, POINT},
    System::Threading::GetCurrentProcessId,
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, VIRTUAL_KEY, VK_DOWN, VK_LBUTTON, VK_LEFT, VK_MBUTTON, VK_RBUTTON,
            VK_RIGHT, VK_SPACE, VK_UP,
        },
        WindowsAndMessaging::{
            GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindowThreadProcessId,
            IsIconic, IsWindowVisible, SM_CXDRAG, SM_CYDRAG, SetForegroundWindow, WindowFromPoint,
        },
    },
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Foreground {
    // Store only an identity token. The clipboard worker may compare it
    // with the current foreground, never carry an owned HWND across threads.
    window: usize,
    thread: u32,
    process: u32,
}

impl Foreground {
    fn identify(window: HWND) -> Option<Self> {
        let mut process = 0;
        // SAFETY: only the local process-id output is written. No HWND is owned.
        let thread = unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
        (thread != 0).then_some(Self {
            window: window.0 as usize,
            thread,
            process,
        })
    }

    pub(crate) fn ours(self) -> bool {
        // SAFETY: process identity query only.
        self.process == unsafe { GetCurrentProcessId() }
    }

    pub fn capture() -> Option<Self> {
        Self::current().filter(|w| !w.ours())
    }

    pub(crate) fn current() -> Option<Self> {
        // SAFETY: query only, not a request to activate the window.
        Self::identify(unsafe { GetForegroundWindow() })
    }

    pub fn is_current(self) -> bool {
        Self::capture() == Some(self)
    }

    pub(super) fn identity(self) -> (usize, u32, u32) {
        (self.window, self.thread, self.process)
    }

    pub fn is_fullscreen() -> bool {
        use nsh_platform_windows::windows::Win32::{
            Foundation::RECT,
            Graphics::Gdi::{
                GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromWindow,
            },
            UI::WindowsAndMessaging as wm,
        };
        let Some(target) = Self::capture() else {
            return false;
        };
        let window = HWND(target.window as _);
        let mut class = [0u16; 64];
        let mut rect = RECT::default();
        let mut monitor = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: all handles are borrowed, and all output buffers are local.
        // The wallpaper and ordinary maximized windows can cover the whole
        // monitor as well. Neither should suppress the clipboard shortcut.
        unsafe {
            if window == wm::GetShellWindow() || window == wm::GetDesktopWindow() {
                return false;
            }
            let len = wm::GetClassNameW(window, &mut class) as usize;
            if ["Progman", "WorkerW"]
                .iter()
                .any(|name| class[..len].iter().copied().eq(name.encode_utf16()))
                || wm::GetWindowLongW(window, wm::GWL_STYLE) as u32
                    & (wm::WS_DLGFRAME | wm::WS_THICKFRAME).0
                    != 0
                || wm::GetWindowLongW(window, wm::GWL_EXSTYLE) as u32
                    & (wm::WS_EX_WINDOWEDGE | wm::WS_EX_TOOLWINDOW).0
                    != 0
                || wm::GetWindowRect(window, &mut rect).is_err()
                || !GetMonitorInfoW(
                    MonitorFromWindow(window, MONITOR_DEFAULTTONULL),
                    &mut monitor,
                )
                .as_bool()
            {
                return false;
            }
        }
        let area = monitor.rcMonitor;
        rect.left <= area.left
            && rect.top <= area.top
            && rect.right >= area.right
            && rect.bottom >= area.bottom
    }

    pub(super) fn can_paste(self) -> bool {
        let window = HWND(self.window as _);
        // SAFETY: only query a window whose thread and process still match.
        self.is_current()
            && unsafe { IsWindowVisible(window).as_bool() && !IsIconic(window).as_bool() }
    }

    /// Only an explicit exit from MT's own search can return activation.
    /// Never raise a closed, hidden or minimized target, or leave a third app.
    pub fn request_resume(self) -> bool {
        let window = HWND(self.window as _);
        // SAFETY: verify both identities immediately before the request.
        unsafe {
            if !Self::identify(GetForegroundWindow()).is_some_and(Self::ours)
                || Self::identify(window) != Some(self)
                || !IsWindowVisible(window).as_bool()
                || IsIconic(window).as_bool()
            {
                return false;
            }
            // Activation across input queues may complete after this call.
            // The browsing watcher verifies the actual foreground window.
            let _ = SetForegroundWindow(window);
            true
        }
    }
}

/// Track press edges only while browsing, including a click in the same
/// input field (no foreground-window or focus change in that case).
pub struct BrowseInput {
    buttons: [bool; 3],
}

fn down(key: VIRTUAL_KEY) -> bool {
    // SAFETY: read the current down bit of this button, never input text.
    unsafe { GetAsyncKeyState(i32::from(key.0)) < 0 }
}

/// Keep the press identity even if the next click is at the same position.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct LeftPress {
    started: std::time::Instant,
    origin: POINT,
    threshold: (u32, u32),
}

impl LeftPress {
    pub(crate) fn capture() -> Option<Self> {
        if !down(VK_LBUTTON) {
            return None;
        }
        let mut origin = POINT::default();
        // SAFETY: read only screen coordinates and the system drag distances.
        unsafe {
            GetCursorPos(&mut origin).ok()?;
            Some(Self {
                started: std::time::Instant::now(),
                origin,
                threshold: (
                    GetSystemMetrics(SM_CXDRAG).max(1) as u32,
                    GetSystemMetrics(SM_CYDRAG).max(1) as u32,
                ),
            })
        }
    }

    pub(crate) fn held() -> bool {
        down(VK_LBUTTON)
    }

    pub(crate) fn moved(self) -> bool {
        let mut point = POINT::default();
        // SAFETY: GetCursorPos only writes the supplied point.
        unsafe { GetCursorPos(&mut point) }.is_ok() && self.beyond_threshold(point)
    }

    fn beyond_threshold(self, point: POINT) -> bool {
        self.origin.x.abs_diff(point.x) >= self.threshold.0
            || self.origin.y.abs_diff(point.y) >= self.threshold.1
    }
}

impl BrowseInput {
    pub fn new() -> Self {
        Self {
            buttons: [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].map(down),
        }
    }

    pub fn pressed_outside(&mut self) -> bool {
        let now = Self::new().buttons;
        let old = std::mem::replace(&mut self.buttons, now);
        if !now.into_iter().zip(old).any(|(now, was)| now && !was) {
            return false;
        }
        let mut position = POINT::default();
        // SAFETY: the cursor is copied into a local buffer. Include owned
        // preview and undo windows, which belong to this process too.
        unsafe { GetCursorPos(&mut position).is_ok() && Self::outside(position) }
    }

    pub(super) fn outside(position: POINT) -> bool {
        // SAFETY: a borrowed window is only queried for its process identity.
        !Foreground::identify(unsafe { WindowFromPoint(position) }).is_some_and(Foreground::ours)
    }

    pub fn held(key: &str) -> bool {
        match key {
            "space" => down(VK_SPACE),
            "up" => down(VK_UP),
            "down" => down(VK_DOWN),
            "left" => down(VK_LEFT),
            "right" => down(VK_RIGHT),
            _ => false,
        }
    }
}

#[test]
fn outside_click_tolerates_jitter_until_a_system_drag_distance_is_reached() {
    let press = LeftPress {
        started: std::time::Instant::now(),
        origin: POINT { x: -2, y: 40 },
        threshold: (4, 6),
    };
    assert!(!press.beyond_threshold(press.origin));
    assert!(!press.beyond_threshold(POINT { x: 1, y: 35 }));
    assert!(press.beyond_threshold(POINT { x: 2, y: 40 }));
    assert!(press.beyond_threshold(POINT { x: -2, y: 34 }));
}
