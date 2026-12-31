//! An opaque, focusable privacy curtain on the existing GUI message loop.
//! Never block system input, change power policy or lock the Windows account.

use crate::screen_lock::{Display, MIN_SIZE, unlock_hint};
use nsh_platform_windows::windows::Win32::{
    Foundation::HWND as NativeWindow,
    UI::Input::Ime::{HIMC, ImmAssociateContext},
};
use std::{
    cell::{Cell, RefCell},
    panic::{AssertUnwindSafe, catch_unwind},
    ptr::{null, null_mut},
    rc::Rc,
    sync::OnceLock,
};
use tokio::sync::mpsc::UnboundedSender;
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{
            BLACK_BRUSH, BeginPaint, CreateFontIndirectW, DT_CALCRECT, DT_CENTER, DT_EDITCONTROL,
            DT_END_ELLIPSIS, DT_NOPREFIX, DT_WORDBREAK, DeleteObject, DrawTextW, EndPaint, FW_BOLD,
            FW_NORMAL, FillRect, GetStockObject, HDC, HFONT, InvalidateRect, LOGFONTW,
            MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint, PAINTSTRUCT, SelectObject, SetBkMode,
            SetTextColor, TRANSPARENT, UpdateWindow,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::{
                GetDpiForMonitor, GetDpiForSystem, MDT_EFFECTIVE_DPI, SystemParametersInfoForDpi,
            },
            Input::KeyboardAndMouse::{GetFocus, VK_BACK, VK_ESCAPE, VK_RETURN},
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetCursor,
                GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindowLongPtrW,
                HWND_TOPMOST, IDC_ARROW, IsWindowVisible, LoadCursorW, NONCLIENTMETRICSW,
                PostMessageW, RegisterClassW, SC_CLOSE, SM_CXSCREEN, SM_CXVIRTUALSCREEN,
                SM_CYSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
                SPI_GETNONCLIENTMETRICS, SW_SHOW, SWP_NOACTIVATE, SetCursor, SetForegroundWindow,
                SetWindowLongPtrW, SetWindowPos, ShowWindow, WM_APP, WM_CHAR, WM_DISPLAYCHANGE,
                WM_DPICHANGED, WM_KEYDOWN, WM_KILLFOCUS, WM_NCDESTROY, WM_PAINT, WM_SETCURSOR,
                WM_SETFOCUS, WM_SYSCOMMAND, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
                WindowFromPoint,
            },
        },
    },
    core::w,
};
use zeroize::{Zeroize, Zeroizing};

pub(crate) enum Request {
    Unlock,
    Password(Zeroizing<String>),
    Closed,
}

const RECOVER_BOUNDS: u32 = WM_APP + 1;

struct Entry {
    password: bool,
    secret: Zeroizing<String>,
    checking: bool,
    wrong: bool,
}

impl Entry {
    fn new(password: bool) -> Self {
        Self {
            password,
            secret: Zeroizing::new(String::with_capacity(128)),
            checking: false,
            wrong: false,
        }
    }

    fn input(&mut self, ch: u16) -> Option<Request> {
        if self.checking {
            return None;
        }
        match ch {
            VK_RETURN if !self.password => {
                self.checking = true;
                return Some(Request::Unlock);
            }
            VK_RETURN if !self.secret.is_empty() => {
                self.checking = true;
                return Some(Request::Password(std::mem::replace(
                    &mut self.secret,
                    Zeroizing::new(String::with_capacity(128)),
                )));
            }
            VK_ESCAPE => {
                self.wrong = false;
                self.secret.zeroize();
            }
            VK_BACK => {
                self.secret.pop();
            }
            n if self.password
                && self.secret.len() < 128
                && n < 128
                && (n as u8).is_ascii_alphanumeric() =>
            {
                self.wrong = false;
                self.secret.push(n as u8 as char);
            }
            _ => {}
        }
        None
    }

    fn hint(&self, hotkey: &str, focused: bool) -> String {
        if !focused {
            return "单击屏幕以继续解锁".into();
        }
        if self.password && self.checking {
            return "正在验证密码…".into();
        }
        if self.wrong {
            return "密码不正确，请重新输入".into();
        }
        if !self.password || self.secret.is_empty() {
            return unlock_hint(hotkey, self.password);
        }
        format!("{}    按回车解锁", "•".repeat(self.secret.len().min(16)))
    }
}

struct State {
    hwnd: Cell<HWND>,
    hotkey: String,
    display: Display,
    rgb: u32,
    entry: RefCell<Entry>,
    requests: UnboundedSender<Request>,
    resize: Cell<bool>,
    failed: Cell<bool>,
}

impl State {
    fn interrupted(&self) {
        if !self.failed.replace(true) {
            // WM_NCDESTROY and the callback's panic handler both come here.
            let _ = catch_unwind(AssertUnwindSafe(|| self.requests.send(Request::Closed)));
        }
    }

    fn request_resize(&self, post: impl FnOnce() -> bool) {
        if !self.resize.replace(true) && !post() {
            self.interrupted();
        }
    }

    fn apply_resize(&self, resize: impl FnOnce() -> bool) {
        if self.resize.replace(false) && !resize() {
            self.interrupted();
        }
    }
}

/// Both the handle and its window procedure live on the same GUI thread.
pub(crate) struct Curtain(Rc<State>);

impl Curtain {
    pub(crate) fn show(
        hotkey: &str,
        password: bool,
        display: &Display,
        rgb: u32,
        requests: UnboundedSender<Request>,
    ) -> Result<Self, &'static str> {
        const CLASS: *const u16 = w!("dev.hly.com.mt.screen_lock");
        static REGISTERED: OnceLock<bool> = OnceLock::new();
        let curtain = Self(Rc::new(State {
            hwnd: Cell::new(null_mut()),
            hotkey: hotkey.to_owned(),
            display: display.clone(),
            rgb,
            entry: RefCell::new(Entry::new(password)),
            requests,
            resize: Cell::new(false),
            failed: Cell::new(false),
        }));
        // SAFETY: the procedure and class name are static. Attach state only
        // after successful creation and before making this popup visible.
        unsafe {
            let instance = GetModuleHandleW(null());
            if !*REGISTERED.get_or_init(|| {
                RegisterClassW(&WNDCLASSW {
                    hInstance: instance,
                    lpszClassName: CLASS,
                    lpfnWndProc: Some(window_proc),
                    hbrBackground: GetStockObject(BLACK_BRUSH),
                    hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                    ..Default::default()
                }) != 0
            }) {
                return Err("无法初始化锁屏窗口");
            }
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                CLASS,
                w!("锁屏 - MT"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if hwnd.is_null() {
                return Err("无法创建锁屏窗口");
            }
            curtain.0.hwnd.set(hwnd);
            let state = Rc::into_raw(curtain.0.clone());
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, state as isize);
            if GetWindowLongPtrW(hwnd, GWLP_USERDATA) != state as isize {
                drop(Rc::from_raw(state));
                return Err("无法初始化锁屏窗口");
            }
            // Keep password keystrokes out of IME composition and candidate
            // windows. This applies only to our newly created popup.
            ImmAssociateContext(NativeWindow(hwnd), HIMC::default());
            if !cover(hwnd) {
                return Err("无法遮挡屏幕");
            }
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
            UpdateWindow(hwnd);
            if curtain.0.failed.get() || IsWindowVisible(hwnd) == 0 {
                return Err("无法显示锁屏窗口");
            }
            // A stationary pointer may not receive WM_SETCURSOR when the curtain opens.
            let mut point = POINT::default();
            if display.blackout && GetCursorPos(&mut point) != 0 && WindowFromPoint(point) == hwnd {
                SetCursor(null_mut());
            }
        }
        Ok(curtain)
    }

    pub(crate) fn wrong_password(&mut self) {
        {
            let mut entry = self.0.entry.borrow_mut();
            entry.checking = false;
            entry.wrong = true;
        }
        redraw(&self.0);
    }
}

impl Drop for Curtain {
    fn drop(&mut self) {
        let hwnd = self.0.hwnd.get();
        if !hwnd.is_null() {
            // SAFETY: WM_NCDESTROY clears the handle before it can be reused.
            unsafe { DestroyWindow(hwnd) };
        }
    }
}

fn cover(hwnd: HWND) -> bool {
    // SAFETY: these are physical pixels in MT's per-monitor aware GUI thread.
    // The virtual origin may be above or left of the primary screen's origin.
    unsafe {
        let width = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let height = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if width <= 0
            || height <= 0
            || SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                width,
                height,
                SWP_NOACTIVATE,
            ) == 0
        {
            return false;
        }
        InvalidateRect(hwnd, null(), 0);
    }
    true
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: one Rc is owned by GWLP_USERDATA until WM_NCDESTROY. Retain
    // another during each callback in case Win32 synchronously reenters it.
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const State;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        if msg == WM_NCDESTROY {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let state = Rc::from_raw(ptr);
            state.hwnd.set(null_mut());
            state.interrupted();
            if state.display.blackout && GetCursor().is_null() {
                SetCursor(LoadCursorW(null_mut(), IDC_ARROW));
            }
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        // Limit pointer hiding to the curtain. Never change the system cursor count.
        if msg == WM_SETCURSOR && wp == hwnd as usize && (*ptr).display.blackout {
            SetCursor(null_mut());
            return 1;
        }
        Rc::increment_strong_count(ptr);
        let state = Rc::from_raw(ptr);
        match catch_unwind(AssertUnwindSafe(|| handle(&state, hwnd, msg, wp, lp))) {
            Ok(true) => 0,
            Ok(false) => DefWindowProcW(hwnd, msg, wp, lp),
            Err(_) => {
                state.interrupted();
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
    }
}

fn handle(state: &State, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> bool {
    let focused = || {
        // SAFETY: read only the active window and GUI thread's keyboard focus.
        unsafe { GetForegroundWindow() == hwnd && GetFocus() == hwnd }
    };
    match msg {
        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            // SetWindowPos can synchronously trigger a DPI change. Coalesce
            // updates on the HWND queue, independently of password checks.
            // SAFETY: no pointers or handles are passed in the message.
            state.request_resize(|| unsafe { PostMessageW(hwnd, RECOVER_BOUNDS, 0, 0) != 0 });
        }
        RECOVER_BOUNDS => state.apply_resize(|| cover(hwnd)),
        WM_KILLFOCUS | WM_SETFOCUS => {
            if msg == WM_KILLFOCUS {
                state.entry.borrow_mut().secret.zeroize();
            }
            redraw(state);
        }
        WM_CHAR | WM_KEYDOWN => {
            if focused()
                && let Some(ch) = input_key(msg, wp, lp)
            {
                if let Some(request) = state.entry.borrow_mut().input(ch) {
                    let _ = state.requests.send(request);
                }
                redraw(state);
            }
        }
        // Alt+F4 must not act as password entry. Explicit WM_CLOSE and
        // session shutdown still follow the standard destruction path.
        WM_SYSCOMMAND if wp & 0xfff0 == SC_CLOSE as usize && state.entry.borrow().password => {}
        WM_PAINT => {
            paint(hwnd, &state.display, state.rgb, || {
                state.entry.borrow().hint(&state.hotkey, focused())
            });
        }
        _ => return false,
    }
    true
}

fn input_key(msg: u32, wp: WPARAM, lp: LPARAM) -> Option<u16> {
    // Use physical control keys, not their WM_CHAR equivalents (e.g. Ctrl+M
    // also translates to CR). Use translated characters for letters/digits.
    let key = u16::try_from(wp).ok()?;
    match (msg, key) {
        (WM_KEYDOWN, VK_RETURN) if lp & (1 << 30) == 0 => Some(key),
        (WM_KEYDOWN, VK_ESCAPE | VK_BACK) => Some(key),
        (WM_CHAR, 32..=126) => Some(key),
        _ => None,
    }
}

fn primary() -> RECT {
    // SAFETY: these metrics are read synchronously. The primary screen
    // starts at desktop (0, 0), not necessarily at the popup's top left.
    unsafe {
        let left = -GetSystemMetrics(SM_XVIRTUALSCREEN);
        let top = -GetSystemMetrics(SM_YVIRTUALSCREEN);
        RECT {
            left,
            top,
            right: left + GetSystemMetrics(SM_CXSCREEN),
            bottom: top + GetSystemMetrics(SM_CYSCREEN),
        }
    }
}

fn redraw(state: &State) {
    let hwnd = state.hwnd.get();
    if !state.display.blackout && !hwnd.is_null() {
        // A changed prompt may reflow the entire group, including its title.
        // SAFETY: only invalidate this popup, never the desktop.
        unsafe { InvalidateRect(hwnd, &primary(), 0) };
    }
}

fn primary_dpi() -> u32 {
    // The popup spans all monitors, so its own DPI can belong to another
    // monitor. Always measure the text for the screen where it is drawn.
    let (mut x, mut y) = (0, 0);
    // SAFETY: (0, 0) lies on the primary monitor. All outputs are local.
    unsafe {
        let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
        if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) == 0 && y > 0 {
            y
        } else {
            GetDpiForSystem().max(96)
        }
    }
}

fn px(size: u16, dpi: u32) -> i32 {
    ((u32::from(size) * dpi + 48) / 96) as i32
}

fn color_ref(rgb: u32) -> u32 {
    let [_, red, green, blue] = rgb.to_be_bytes();
    u32::from_le_bytes([red, green, blue, 0])
}

fn fonts(display: &Display, rgb: u32, dpi: u32, system: LOGFONTW) -> (LOGFONTW, LOGFONTW, u32) {
    let face = LOGFONTW {
        lfHeight: -px(display.size, dpi),
        lfWeight: if display.style.bold() {
            FW_BOLD
        } else {
            FW_NORMAL
        } as i32,
        lfItalic: u8::from(display.style.italic()),
        ..system
    };
    if display.text.trim().is_empty() {
        // Without a custom title, the hint is itself the user's styled text.
        return (face, face, rgb);
    }
    let help = LOGFONTW {
        lfHeight: -px(14, dpi),
        lfWeight: FW_NORMAL as i32,
        lfItalic: 0,
        ..face
    };
    (face, help, 0xb2bbcb)
}

struct Label<'a> {
    text: &'a [u16],
    font: HFONT,
    rgb: u32,
    height: i32,
}

impl Drop for Label<'_> {
    fn drop(&mut self) {
        if !self.font.is_null() {
            // SAFETY: draw() has already restored the DC's previous font.
            unsafe { DeleteObject(self.font) };
        }
    }
}

impl<'a> Label<'a> {
    fn fit(
        dc: HDC,
        text: &'a [u16],
        mut face: LOGFONTW,
        rgb: u32,
        area: RECT,
        min_size: i32,
    ) -> Self {
        let width = area.right - area.left;
        let height = area.bottom - area.top;
        loop {
            let mut label = Self {
                text,
                // SAFETY: GDI copies the initialized system font description.
                font: unsafe { CreateFontIndirectW(&face) },
                rgb,
                height: 0,
            };
            let mut measured = RECT {
                right: width,
                ..Default::default()
            };
            label.draw(dc, &mut measured, DT_CALCRECT);
            if (measured.right <= width && measured.bottom <= height)
                || -face.lfHeight <= min_size
                || label.font.is_null()
            {
                label.height = measured.bottom.min(height);
                return label;
            }
            // Preserve the requested size unless wrapping alone cannot fit.
            face.lfHeight = -((-face.lfHeight * 7 / 8).max(min_size));
        }
    }

    fn draw(&self, dc: HDC, area: &mut RECT, flags: u32) {
        // SAFETY: this DC is valid inside the current paint scope. The
        // length is in UTF-16 units. Never request DT_MODIFYSTRING.
        unsafe {
            let old = if self.font.is_null() {
                null_mut()
            } else {
                SelectObject(dc, self.font)
            };
            SetTextColor(dc, color_ref(self.rgb));
            DrawTextW(
                dc,
                self.text.as_ptr(),
                self.text.len() as i32,
                area,
                DT_CENTER | DT_NOPREFIX | DT_EDITCONTROL | DT_WORDBREAK | flags,
            );
            if !old.is_null() {
                SelectObject(dc, old);
            }
        }
    }
}

fn centered(area: RECT, title: i32, hint: i32, gap: i32) -> (RECT, RECT) {
    let height = area.bottom - area.top;
    let gap = if title > 0 { gap } else { 0 };
    let top = area.top + (height - title - gap - hint) / 2;
    let title = RECT {
        top,
        bottom: top + title,
        ..area
    };
    let top = title.bottom + gap;
    (
        title,
        RECT {
            top,
            bottom: top + hint,
            ..area
        },
    )
}

struct Painting(HWND, PAINTSTRUCT);

impl Drop for Painting {
    fn drop(&mut self) {
        // SAFETY: paired with BeginPaint on the same thread and HWND.
        unsafe { EndPaint(self.0, &self.1) };
    }
}

fn paint(hwnd: HWND, display: &Display, rgb: u32, hint: impl FnOnce() -> String) {
    let mut paint = Painting(hwnd, PAINTSTRUCT::default());
    // SAFETY: the DC is scoped to this paint. GDI clips drawing to the update region.
    let dc = unsafe { BeginPaint(hwnd, &mut paint.1) };
    if !dc.is_null() {
        // SAFETY: the stock brush is borrowed only while the DC is valid.
        unsafe {
            FillRect(dc, &paint.1.rcPaint, GetStockObject(BLACK_BRUSH));
        }
        paint_text(dc, primary(), primary_dpi(), display, rgb, hint);
    }
}

fn paint_text(
    dc: HDC,
    mut area: RECT,
    dpi: u32,
    display: &Display,
    rgb: u32,
    hint: impl FnOnce() -> String,
) {
    if display.blackout {
        return;
    }
    let title: Vec<u16> = display.text.trim().encode_utf16().collect();
    let hint: Vec<u16> = hint().encode_utf16().collect();
    let margin = px(24, dpi).min((area.right - area.left).min(area.bottom - area.top) / 10);
    area.left += margin;
    area.right -= margin;
    area.top += margin;
    area.bottom -= margin;
    let mut metrics = NONCLIENTMETRICSW {
        cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
        ..Default::default()
    };
    // SAFETY: both the supplied DC and the metrics structure live through this call.
    unsafe {
        SetBkMode(dc, TRANSPARENT as i32);
        SystemParametersInfoForDpi(
            SPI_GETNONCLIENTMETRICS,
            metrics.cbSize,
            (&raw mut metrics).cast(),
            0,
            dpi,
        );
    }
    // Reserve space for the actual unlock instructions first.
    let (face, help_face, help_rgb) = fonts(display, rgb, dpi, metrics.lfMessageFont);
    let min_size = px(MIN_SIZE, dpi);
    let help = Label::fit(dc, &hint, help_face, help_rgb, area, min_size);
    let gap = px(14, dpi);
    let room = RECT {
        bottom: area.bottom - help.height - gap,
        ..area
    };
    let heading = (!title.is_empty() && room.bottom - room.top >= 2 * min_size)
        .then(|| Label::fit(dc, &title, face, rgb, room, min_size));
    let height = heading.as_ref().map_or(0, |label| label.height);
    let (mut upper, mut lower) = centered(area, height, help.height, gap);
    if let Some(heading) = heading {
        heading.draw(dc, &mut upper, DT_END_ELLIPSIS);
    }
    help.draw(dc, &mut lower, DT_END_ELLIPSIS);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_changes_coalesce_during_verification_and_report_failure_once() {
        let (requests, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut entry = Entry::new(true);
        entry.input('A' as u16);
        assert!(matches!(entry.input(VK_RETURN), Some(Request::Password(_))));
        let state = State {
            hwnd: Cell::new(null_mut()),
            hotkey: "Alt+L".into(),
            display: Display::default(),
            rgb: 0,
            entry: RefCell::new(entry),
            requests,
            resize: Cell::new(false),
            failed: Cell::new(false),
        };
        state.request_resize(|| true);
        state.request_resize(|| panic!("duplicate display notification"));
        let mut applied = false;
        state.apply_resize(|| {
            assert!(state.entry.borrow().checking);
            applied = true;
            true
        });
        assert!(applied && rx.is_empty());
        state.apply_resize(|| panic!("stale window message"));
        state.request_resize(|| true);
        state.apply_resize(|| false);
        state.interrupted();
        assert!(matches!(rx.try_recv(), Ok(Request::Closed)));
        assert!(rx.is_empty());
    }

    #[test]
    fn offscreen_long_title_and_unlock_hint_have_separate_visible_bands() {
        use windows_sys::Win32::Graphics::Gdi::{
            BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
            DeleteDC, GdiFlush,
        };
        const W: usize = 640;
        const H: usize = 360;
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: W as i32,
                biHeight: -(H as i32),
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let area = RECT {
            right: W as i32,
            bottom: H as i32,
            ..Default::default()
        };
        let display = Display {
            text: "暂时离开，稍后回来。".repeat(8),
            size: 72,
            style: crate::screen_lock::TextStyle::BoldItalic,
            ..Default::default()
        };
        // SAFETY: this test draws only into its own top-down 32-bit memory bitmap.
        // Flush before reading pixels and deselect the bitmap before deleting it.
        let (title_bottom, hint_top) = unsafe {
            let mut pixels = null_mut();
            let bitmap = CreateDIBSection(
                null_mut(),
                &info,
                DIB_RGB_COLORS,
                &mut pixels,
                null_mut(),
                0,
            );
            assert!(!bitmap.is_null() && !pixels.is_null());
            let dc = CreateCompatibleDC(null_mut());
            assert!(!dc.is_null());
            let old = SelectObject(dc, bitmap);
            FillRect(dc, &area, GetStockObject(BLACK_BRUSH));
            let black = Display {
                blackout: true,
                ..display.clone()
            };
            paint_text(dc, area, 144, &black, 0xffffff, || {
                panic!("blackout must not generate any hints")
            });
            assert_ne!(GdiFlush(), 0);
            assert!(
                std::slice::from_raw_parts(pixels.cast::<u32>(), W * H)
                    .iter()
                    .all(|p| p & 0xffffff == 0)
            );
            paint_text(dc, area, 144, &display, 0xff0000, || {
                unlock_hint("Alt+L", false)
            });
            assert_ne!(GdiFlush(), 0);
            let mut rows = std::slice::from_raw_parts(pixels.cast::<u32>(), W * H)
                .as_chunks::<W>()
                .0
                .iter();
            let title = rows
                .clone()
                .rposition(|row| row.iter().any(|p| p & 0xffffff == 0xff0000));
            let hint = rows.position(|row| row.iter().any(|p| p & 0xffffff == 0xb2bbcb));
            SelectObject(dc, old);
            DeleteObject(bitmap);
            DeleteDC(dc);
            (title, hint)
        };
        assert!(title_bottom.unwrap() + 10 < hint_top.unwrap());
    }

    #[test]
    fn idle_feedback_matches_the_preview_and_only_changes_on_interaction() {
        for password in [false, true] {
            let entry = Entry::new(password);
            assert_eq!(entry.hint("Alt+L", true), unlock_hint("Alt+L", password));
            assert_ne!(entry.hint("Alt+L", false), entry.hint("Alt+L", true));
        }
    }

    #[test]
    fn custom_title_leaves_instructions_plain_and_scales_both_fonts() {
        let mut display = Display {
            text: "离开片刻".into(),
            style: crate::screen_lock::TextStyle::BoldItalic,
            size: 32,
            ..Display::default()
        };
        let (title, help, color) = fonts(&display, 0x249acf, 144, LOGFONTW::default());
        assert_eq!(
            (title.lfHeight, title.lfWeight, title.lfItalic),
            (-48, 700, 1)
        );
        assert_eq!((help.lfHeight, help.lfWeight, help.lfItalic), (-21, 400, 0));
        assert_eq!(color, 0xb2bbcb);

        display.text = "  ".into();
        let (_, help, color) = fonts(&display, 0x249acf, 120, LOGFONTW::default());
        assert_eq!((help.lfHeight, help.lfWeight, help.lfItalic), (-40, 700, 1));
        assert_eq!(color_ref(color), 0xcf9a24);
    }

    #[test]
    fn centered_lines_leave_space_for_the_hint_on_an_offset_primary_screen() {
        let area = RECT {
            left: 1920,
            top: 300,
            right: 2400,
            bottom: 600,
        };
        let (heading, hint) = centered(area, 200, 40, 14);
        assert_eq!((heading.top, heading.bottom), (323, 523));
        assert_eq!((hint.top, hint.bottom), (537, 577));
        assert_eq!((hint.left, hint.right), (1920, 2400));
        let (_, hint) = centered(area, 0, 40, 14);
        assert_eq!((hint.top, hint.bottom), (430, 470));
    }

    #[test]
    fn translated_control_characters_and_held_enter_do_not_submit() {
        let enter = usize::from(VK_RETURN);
        assert_eq!(input_key(WM_CHAR, enter, 0), None);
        assert_eq!(input_key(WM_KEYDOWN, enter, 1 << 30), None);
        assert_eq!(input_key(WM_KEYDOWN, enter, 0), Some(VK_RETURN));
        assert_eq!(input_key(WM_KEYDOWN, 65, 0), None);
        assert_eq!(input_key(WM_CHAR, 97, 0), Some(97));
    }

    #[test]
    fn simple_unlock_requires_enter_and_does_not_store_typed_characters() {
        let mut entry = Entry::new(false);
        entry.input('x' as u16);
        entry.input(VK_ESCAPE);
        assert!(entry.secret.is_empty());
        assert!(matches!(entry.input(VK_RETURN), Some(Request::Unlock)));
        assert!(entry.input(VK_RETURN).is_none());
    }

    #[test]
    fn password_entry_masks_filters_clears_and_submits_once() {
        let mut entry = Entry::new(true);
        assert!(entry.input(VK_RETURN).is_none());
        for ch in "a7!中Q".encode_utf16() {
            entry.input(ch);
        }
        entry.input(VK_BACK);
        assert_eq!(entry.secret.as_str(), "a7");
        assert!(!entry.hint("", true).contains("a7"));
        entry.input(VK_ESCAPE);
        assert!(entry.secret.is_empty());
        for _ in 0..129 {
            entry.input('A' as u16);
        }
        let Some(Request::Password(secret)) = entry.input(VK_RETURN) else {
            panic!()
        };
        assert_eq!(secret.len(), 128);
        assert!(entry.secret.is_empty());
        entry.input('b' as u16);
        assert!(entry.input(VK_RETURN).is_none());
        assert!(entry.secret.is_empty());
    }
}
