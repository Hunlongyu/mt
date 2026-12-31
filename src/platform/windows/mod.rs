mod browse;
pub mod clipboard;
use std::sync::atomic::{AtomicU8, Ordering};
mod caret;
pub(crate) mod edge;
pub(crate) mod favicon;
mod gesture_actions;
pub(crate) mod gesture_admin;
mod gesture_input;
mod gesture_overlay;
pub(crate) mod instance;
pub(crate) mod launcher;
pub(crate) mod launcher_icons;
pub(crate) mod launcher_picker;
pub(crate) mod launcher_resize;
pub(crate) mod lock_password;
pub(crate) mod screen_lock;
pub(crate) mod startup;
pub(crate) mod update_http;
pub(crate) mod update_install;

const GESTURE_TAG: usize = 0x4d54_4753;

pub(crate) use browse::LeftPress;
pub use browse::{BrowseInput, Foreground};
pub use caret::{CaretLocator, TextTarget};
pub use gesture_input::{Frame as GestureFrame, GestureEvent, GestureService, GestureUpdates};
use nsh_core::{
    desktop::{Display, DisplayId},
    element::desktop,
    geometry::{Bounds, Point, Points, point, size},
};
use nsh_platform_windows::windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, POINT, RECT},
        Graphics::{
            Dwm::{
                DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
                DwmSetWindowAttribute,
            },
            Gdi::{
                DISPLAY_DEVICEW, EnumDisplayDevicesW, GetMonitorInfoW, MONITOR_DEFAULTTONULL,
                MONITORINFOEXW, MonitorFromPoint,
            },
        },
        System::Threading::GetCurrentThreadId,
        UI::WindowsAndMessaging::{
            EDD_GET_DEVICE_INTERFACE_NAME, EnumThreadWindows, GWL_EXSTYLE, GetCursorPos,
            GetWindowLongPtrW, GetWindowTextW, LWA_ALPHA, SetLayeredWindowAttributes,
            SetWindowLongPtrW, WS_EX_LAYERED,
        },
    },
    core::{BOOL, PCWSTR},
};

#[derive(Clone, Copy)]
pub enum Location {
    Mouse(Point<Points>),
    Caret(Bounds<Points>),
}

#[derive(Clone, Copy)]
pub struct Anchor {
    pub target: Location,
    pub area: Bounds<Points>,
    pub scale: f32,
}

impl Anchor {
    fn new(target: Location, display: &Display) -> Self {
        Self {
            target,
            area: display.visible_bounds,
            scale: display.scale_factor,
        }
    }
}

/// NSH rounds the requested position and size separately on Windows. Clamp
/// after rounding both, so a half-pixel tie cannot escape into the next screen.
pub(crate) fn fit_to_pixels(
    bounds: Bounds<Points>,
    area: Bounds<Points>,
    scale: f32,
) -> Bounds<Points> {
    let axis = |start: Points, span: Points, origin: Points, extent: Points| {
        let available = (span.0 * scale).round().max(1.0);
        let length = (extent.0 * scale).round().clamp(1.0, available);
        let offset = ((origin - start).0 * scale)
            .round()
            .clamp(0.0, available - length);
        (start + Points(offset / scale), Points(length / scale))
    };
    let (x, w) = axis(
        area.left(),
        area.size.width,
        bounds.left(),
        bounds.size.width,
    );
    let (y, h) = axis(
        area.top(),
        area.size.height,
        bounds.top(),
        bounds.size.height,
    );
    Bounds::new(point(x, y), size(w, h))
}

/// The app's theme preview overrides NSH's color scheme, but not Windows' tooltips.
pub fn system_uses_dark_theme() -> bool {
    use nsh_platform_windows::windows::{
        Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
        core::w,
    };

    let mut light = 1u32;
    let mut size = size_of_val(&light) as u32;
    // SAFETY: the DWORD is written synchronously into a correctly sized buffer.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut light).cast()),
            Some(&mut size),
        )
        .is_ok()
            && light == 0
    }
}

pub fn mouse_anchor() -> Option<Anchor> {
    let mut cursor = POINT::default();
    // SAFETY: the mouse position is copied into our stack buffer.
    unsafe { GetCursorPos(&mut cursor) }.ok()?;
    let (position, display) = display_point(cursor)?;
    Some(Anchor::new(Location::Mouse(position), &display))
}

/// The caret and mouse may be on different screens with different scales.
/// Reject off-screen points so a stale caret can fall back to the mouse.
fn display_point(position: POINT) -> Option<(Point<Points>, Display)> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let mut device = DISPLAY_DEVICEW {
        cb: size_of::<DISPLAY_DEVICEW>() as u32,
        ..Default::default()
    };
    // SAFETY: synchronous queries, with sized output buffers. szDevice from
    // GetMonitorInfoW is a null-terminated display name.
    let interface = unsafe {
        let monitor = MonitorFromPoint(position, MONITOR_DEFAULTTONULL);
        if monitor.is_invalid() || !GetMonitorInfoW(monitor, &mut info.monitorInfo).as_bool() {
            return None;
        }
        EnumDisplayDevicesW(
            PCWSTR(info.szDevice.as_ptr()),
            0,
            &mut device,
            EDD_GET_DEVICE_INTERFACE_NAME,
        )
        .as_bool()
    };
    // Match the Windows backend's stable monitor key, including its fallback.
    let units: &[u16] = if interface && device.DeviceID[0] != 0 {
        &device.DeviceID
    } else {
        &info.szDevice
    };
    let name = String::from_utf16_lossy(units.split(|&u| u == 0).next()?);
    let display = desktop::display(DisplayId::from_name(name.as_bytes()))?;
    let pos = logical_point(position, info.monitorInfo.rcMonitor, &display);
    Some((pos, display))
}

fn logical_point(position: POINT, screen: RECT, display: &Display) -> Point<Points> {
    point(
        display.bounds.left() + Points((position.x - screen.left) as f32 / display.scale_factor),
        display.bounds.top() + Points((position.y - screen.top) as f32 / display.scale_factor),
    )
}

#[cfg(test)]
#[test]
fn physical_coordinates_use_the_destination_monitors_local_origin() {
    let screen = RECT {
        left: -2400,
        top: -1200,
        right: 0,
        bottom: 150,
    };
    let bounds = Bounds::new(
        point(Points(-1600.0), Points(-600.0)),
        size(Points(1600.0), Points(900.0)),
    );
    let mut display = Display::new(DisplayId(2), bounds, bounds, false);
    display.scale_factor = 1.5;
    let pixel = POINT { x: -2100, y: -525 };
    assert_eq!(
        logical_point(pixel, screen, &display),
        point(Points(-1400.0), Points(-150.0))
    );
    let corner = POINT { x: -1, y: -1 };
    let point = logical_point(corner, screen, &display);
    assert_eq!(
        ((point.x - bounds.left()).0 * display.scale_factor).round(),
        2399.0
    );
    assert_eq!(
        ((point.y - bounds.top()).0 * display.scale_factor).round(),
        1199.0
    );
}

/// Suppress the DWM accent line on the panel pair and their owned popups.
/// The active HWND alone would miss the other panel and non-activating previews.
pub fn style_windows() {
    unsafe extern "system" fn style(hwnd: HWND, _: LPARAM) -> BOOL {
        let color = DWMWA_COLOR_NONE;
        // SAFETY: DWM copies the supplied values synchronously. Older
        // Windows versions can retain their default decoration.
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                (&raw const color).cast(),
                size_of_val(&color) as u32,
            );
            let mut title = [0_u16; 32];
            let len = GetWindowTextW(hwnd, &mut title) as usize;
            let named = |name: &str| {
                title
                    .get(..len)
                    .is_some_and(|text| text.iter().copied().eq(name.encode_utf16()))
            };
            let launcher = named("启动面板 - MT");
            let clipboard = named("剪贴板 - MT");
            let preview = named("MT · 剪贴板预览");
            if launcher || clipboard || preview {
                let alpha = if launcher {
                    &LAUNCHER_ALPHA
                } else {
                    &CLIPBOARD_ALPHA
                };
                apply_panel_opacity(hwnd, alpha.load(Ordering::Relaxed));
            }
            if preview {
                // DWM defaults to smaller corners on fixed-size tool windows.
                // Request the same system rounding as the clipboard window.
                let corners = DWMWCP_ROUND;
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_WINDOW_CORNER_PREFERENCE,
                    (&raw const corners).cast(),
                    size_of_val(&corners) as u32,
                );
            }
            if launcher || clipboard {
                launcher_resize::install(hwnd, launcher);
            }
        }
        BOOL(1)
    }
    // SAFETY: NSH calls this on the UI thread. Only top-level HWNDs of
    // this thread are visited during the call. No handles are retained.
    unsafe {
        let _ = EnumThreadWindows(GetCurrentThreadId(), Some(style), LPARAM(0));
    }
}

static LAUNCHER_ALPHA: AtomicU8 = AtomicU8::new(242);
static CLIPBOARD_ALPHA: AtomicU8 = AtomicU8::new(242);

pub fn set_panel_opacity(launcher: u8, clipboard: u8) {
    let alpha = |percent: u8| ((u16::from(percent) * 255 + 50) / 100) as u8;
    LAUNCHER_ALPHA.store(alpha(launcher), Ordering::Relaxed);
    CLIPBOARD_ALPHA.store(alpha(clipboard), Ordering::Relaxed);
}

/// Use whole-window alpha. A transparent NSH surface would turn off the
/// system frame, including DWM corners and shadow.
fn apply_panel_opacity(hwnd: HWND, alpha: u8) {
    // SAFETY: the handle belongs to this UI thread and is used only while
    // enumerating its windows. Preserve NSH's other extended styles.
    unsafe {
        let old = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let layered = old | WS_EX_LAYERED.0 as isize;
        if layered != old {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, layered);
        }
        if SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA).is_err()
            && layered != old
        {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, old);
        }
    }
}
