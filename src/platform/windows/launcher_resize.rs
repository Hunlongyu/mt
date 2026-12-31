//! Track interactive resizing of the two frameless panels. Their client areas
//! fill the proposed WM_SIZING rectangles. Only the launcher snaps to a grid.
use crate::launcher_layout::{shape, snap_height, snap_width};
use nsh_platform_windows::windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow},
    UI::{
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::VK_ESCAPE,
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            GetClientRect, HTCAPTION, HTCLIENT, IsWindowVisible, WM_CANCELMODE, WM_ENTERSIZEMOVE,
            WM_EXITSIZEMOVE, WM_KEYDOWN, WM_NCDESTROY, WM_SETCURSOR, WM_SHOWWINDOW, WM_SIZING,
            WMSZ_BOTTOM, WMSZ_BOTTOMLEFT, WMSZ_BOTTOMRIGHT, WMSZ_LEFT, WMSZ_RIGHT, WMSZ_TOP,
            WMSZ_TOPLEFT, WMSZ_TOPRIGHT,
        },
    },
};
use std::{
    cell::{Cell, RefCell},
    panic::catch_unwind,
};
use tokio::sync::mpsc::UnboundedSender;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct GridResize {
    pub(crate) cols: Option<u16>,
    pub(crate) rows: Option<u16>,
}

// Per-axis changes in cells for the launcher, logical pixels for the clipboard.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct SizeChange {
    pub(crate) width: Option<u16>,
    pub(crate) height: Option<u16>,
}

#[derive(Clone, Copy)]
struct Drag {
    hwnd: HWND,
    start: (u16, u16),
    proposal: SizeChange,
}

impl Drag {
    fn propose(&mut self, edge: u32, (width, height): (u16, u16)) {
        let corner = matches!(
            edge,
            WMSZ_TOPLEFT | WMSZ_TOPRIGHT | WMSZ_BOTTOMLEFT | WMSZ_BOTTOMRIGHT
        );
        self.proposal = SizeChange {
            width: (corner || matches!(edge, WMSZ_LEFT | WMSZ_RIGHT)).then_some(width),
            height: (corner || matches!(edge, WMSZ_TOP | WMSZ_BOTTOM)).then_some(height),
        };
    }

    // The last proposed size might never be applied (e.g. Escape). A move
    // across monitors also enters the modal loop, but has no sizing proposal.
    fn finish(self, (width, height): (u16, u16)) -> Option<SizeChange> {
        let change = SizeChange {
            width: self
                .proposal
                .width
                .filter(|&n| n == width && n != self.start.0),
            height: self
                .proposal
                .height
                .filter(|&n| n == height && n != self.start.1),
        };
        (change != SizeChange::default()).then_some(change)
    }
}

// One native move/size loop at a time. Reapplying styles during a drag
// must not reset its starting size.
thread_local! {
    static DRAG: Cell<Option<Drag>> = const { Cell::new(None) };
    static UPDATES: RefCell<Option<UnboundedSender<GridResize>>> = const { RefCell::new(None) };
    static CLIPBOARD: RefCell<Option<UnboundedSender<SizeChange>>> = const { RefCell::new(None) };
}

pub(crate) fn listen(sender: UnboundedSender<GridResize>) {
    DRAG.set(None);
    UPDATES.set(Some(sender));
}

pub(crate) fn listen_clipboard(sender: UnboundedSender<SizeChange>) {
    CLIPBOARD.set(Some(sender));
}

fn dimensions(rect: RECT, dpi: u32, launcher: bool) -> (u16, u16) {
    let scale = dpi as f32 / 96.0;
    let width = (rect.right - rect.left) as f32 / scale;
    let height = (rect.bottom - rect.top) as f32 / scale;
    if launcher {
        shape(width, height)
    } else {
        (width.round() as u16, height.round() as u16)
    }
}

fn client_size(hwnd: HWND, launcher: bool) -> Option<(u16, u16)> {
    let mut rect = RECT::default();
    // SAFETY: the subclass owns a live HWND, and the result is copied.
    let dpi = unsafe {
        if !IsWindowVisible(hwnd).as_bool() || GetClientRect(hwnd, &mut rect).is_err() {
            return None;
        }
        GetDpiForWindow(hwnd)
    };
    (dpi != 0 && rect.right > 0 && rect.bottom > 0).then(|| dimensions(rect, dpi, launcher))
}

fn take_drag(hwnd: HWND) -> Option<Drag> {
    if DRAG.get().is_some_and(|drag| drag.hwnd == hwnd) {
        DRAG.take()
    } else {
        None
    }
}

pub(super) fn install(hwnd: HWND, launcher: bool) {
    // SAFETY: style_windows enumerates only the current GUI thread's windows.
    // Reusing the same procedure and ID updates the existing subclass in place.
    unsafe {
        if SetWindowSubclass(hwnd, Some(resize), 1, usize::from(launcher)).as_bool() && launcher {
            super::instance::mark_launcher(hwnd.0, true);
            super::gesture_input::launcher_window(hwnd, IsWindowVisible(hwnd).as_bool());
        }
    }
}

unsafe extern "system" fn resize(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    let launcher = data != 0;
    if launcher && message == WM_SETCURSOR && lparam.0 & 0xffff == HTCAPTION as isize {
        // NSH only resolves view cursors for HTCLIENT. Keep the original
        // caption hit test for clicking and dragging empty launcher slots.
        let client = LPARAM((lparam.0 & !0xffff) | HTCLIENT as isize);
        // SAFETY: only the cursor query's hit code changes, never its HWND.
        return unsafe { DefSubclassProc(hwnd, message, wparam, client) };
    }
    if message == WM_SIZING && lparam.0 == 0 {
        return LRESULT(0);
    }
    let adjusted = catch_unwind(|| match message {
        WM_ENTERSIZEMOVE => {
            DRAG.set(client_size(hwnd, launcher).map(|start| Drag {
                hwnd,
                start,
                proposal: SizeChange::default(),
            }));
            false
        }
        WM_SIZING => {
            let pending = take_drag(hwnd);
            // SAFETY: the window is live and Windows supplies a writable RECT
            // for this message. Do not retain it across the call to NSH.
            unsafe {
                let dpi = GetDpiForWindow(hwnd);
                if dpi == 0 {
                    return false;
                }
                let rect = lparam.0 as *mut RECT;
                if launcher {
                    let mut monitor = MONITORINFO {
                        cbSize: size_of::<MONITORINFO>() as u32,
                        ..Default::default()
                    };
                    let display = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                    if !GetMonitorInfoW(display, &mut monitor).as_bool() {
                        return false;
                    }
                    *rect = snapped(*rect, wparam.0 as u32, monitor.rcWork, dpi);
                }
                if let Some(mut drag) = pending {
                    drag.propose(wparam.0 as u32, dimensions(*rect, dpi, launcher));
                    DRAG.set(Some(drag));
                }
            }
            launcher
        }
        WM_EXITSIZEMOVE => {
            if let Some(drag) = take_drag(hwnd)
                && let Some(change) = client_size(hwnd, launcher).and_then(|end| drag.finish(end))
            {
                if launcher {
                    UPDATES.with_borrow(|sender| {
                        if let Some(sender) = sender {
                            let _ = sender.send(GridResize {
                                cols: change.width,
                                rows: change.height,
                            });
                        }
                    });
                } else {
                    CLIPBOARD.with_borrow(|sender| {
                        if let Some(sender) = sender {
                            let _ = sender.send(change);
                        }
                    });
                }
            }
            false
        }
        WM_CANCELMODE | WM_KEYDOWN => {
            if message == WM_CANCELMODE || wparam.0 == VK_ESCAPE.0 as usize {
                let _ = take_drag(hwnd);
            }
            false
        }
        WM_SHOWWINDOW => {
            if wparam.0 == 0 {
                let _ = take_drag(hwnd);
            }
            if launcher {
                super::gesture_input::launcher_window(hwnd, wparam.0 != 0);
            }
            false
        }
        WM_NCDESTROY => {
            let _ = take_drag(hwnd);
            if launcher {
                super::instance::mark_launcher(hwnd.0, false);
                super::gesture_input::launcher_window(hwnd, false);
            }
            // SAFETY: the subclass is detached before forwarding final destruction.
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, Some(resize), id);
            }
            false
        }
        _ => false,
    })
    .unwrap_or(false);
    // SAFETY: NSH prepares the next frame during WM_SIZING. Forward the
    // adjusted rectangle so it paints the same size Windows will apply.
    let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
    if adjusted { LRESULT(1) } else { result }
}

fn snapped(mut rect: RECT, edge: u32, work: RECT, dpi: u32) -> RECT {
    let left = matches!(edge, WMSZ_LEFT | WMSZ_TOPLEFT | WMSZ_BOTTOMLEFT);
    let top = matches!(edge, WMSZ_TOP | WMSZ_TOPLEFT | WMSZ_TOPRIGHT);
    if left || matches!(edge, WMSZ_RIGHT | WMSZ_TOPRIGHT | WMSZ_BOTTOMRIGHT) {
        let available = if left {
            rect.right - work.left
        } else {
            work.right - rect.left
        };
        let limit = available.min(work.right - work.left);
        let width = snap_width(rect.right - rect.left, limit, dpi);
        if left {
            rect.left = rect.right - width;
        } else {
            rect.right = rect.left + width;
        }
    }
    if top || matches!(edge, WMSZ_BOTTOM | WMSZ_BOTTOMLEFT | WMSZ_BOTTOMRIGHT) {
        let available = if top {
            rect.bottom - work.top
        } else {
            work.bottom - rect.top
        };
        let limit = available.min(work.bottom - work.top);
        let height = snap_height(rect.bottom - rect.top, limit, dpi);
        if top {
            rect.top = rect.bottom - height;
        } else {
            rect.bottom = rect.top + height;
        }
    }
    rect
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: RECT = RECT {
        left: -1920,
        top: -1050,
        right: 0,
        bottom: -10,
    };

    #[test]
    fn a_move_or_cancelled_resize_does_not_commit_a_transient_grid() {
        let mut drag = Drag {
            hwnd: HWND::default(),
            start: (4, 6),
            proposal: SizeChange::default(),
        };
        assert_eq!(drag.finish((3, 5)), None);
        drag.propose(WMSZ_BOTTOMRIGHT, (3, 5));
        assert_eq!(drag.finish((4, 6)), None);
        assert_eq!(drag.finish((5, 7)), None);
        drag.propose(WMSZ_BOTTOMRIGHT, (4, 6));
        assert_eq!(drag.finish((4, 6)), None);
    }

    #[test]
    fn only_last_confirmed_drag_axes_change_even_at_fractional_dpi() {
        let start = dimensions(
            RECT {
                right: 400,
                bottom: 645,
                ..Default::default()
            },
            120,
            true,
        );
        assert_eq!(start, (4, 6));
        let mut drag = Drag {
            hwnd: HWND::default(),
            start,
            proposal: SizeChange::default(),
        };
        let end = dimensions(
            RECT {
                right: 366,
                bottom: 654,
                ..Default::default()
            },
            144,
            true,
        );
        assert_eq!(end, (3, 5));
        for (edge, cols, rows) in [
            (WMSZ_LEFT, Some(3), None),
            (WMSZ_BOTTOM, None, Some(5)),
            (WMSZ_TOPRIGHT, Some(3), Some(5)),
        ] {
            drag.propose(edge, (7, 8));
            drag.propose(edge, end);
            assert_eq!(
                drag.finish(end),
                Some(SizeChange {
                    width: cols,
                    height: rows
                })
            );
        }
    }

    #[test]
    fn clipboard_remembers_only_confirmed_drag_axes_in_logical_pixels() {
        let measured = |right, bottom, dpi| {
            dimensions(
                RECT {
                    right,
                    bottom,
                    ..Default::default()
                },
                dpi,
                false,
            )
        };
        let start = measured(430, 500, 120);
        assert_eq!(start, (344, 400));
        let mut drag = Drag {
            hwnd: HWND::default(),
            start,
            proposal: SizeChange::default(),
        };
        // A monitor transition has no WM_SIZING proposal.
        assert_eq!(drag.finish(measured(516, 594, 144)), None);
        let proposed = measured(399, 500, 120);
        drag.propose(WMSZ_LEFT, proposed);
        assert_eq!(drag.finish(start), None);
        assert_eq!(
            drag.finish(proposed),
            Some(SizeChange {
                width: Some(319),
                height: None,
            })
        );
        drag.propose(WMSZ_BOTTOMRIGHT, measured(690, 771, 144));
        assert_eq!(
            drag.finish((460, 514)),
            Some(SizeChange {
                width: Some(460),
                height: Some(514),
            })
        );
    }

    #[test]
    fn only_dragged_edges_move() {
        let proposal = RECT {
            left: -1200,
            top: -800,
            right: -867,
            bottom: -275,
        };
        for (edge, left, top, right, bottom) in [
            (WMSZ_LEFT, -1187, -800, -867, -275),
            (WMSZ_RIGHT, -1200, -800, -880, -275),
            (WMSZ_TOP, -1200, -791, -867, -275),
            (WMSZ_BOTTOM, -1200, -800, -867, -284),
            (WMSZ_TOPLEFT, -1187, -791, -867, -275),
            (WMSZ_TOPRIGHT, -1200, -791, -880, -275),
            (WMSZ_BOTTOMLEFT, -1187, -800, -867, -284),
            (WMSZ_BOTTOMRIGHT, -1200, -800, -880, -284),
        ] {
            let expected = RECT {
                left,
                top,
                right,
                bottom,
            };
            assert_eq!(snapped(proposal, edge, WORK, 96), expected, "edge {edge}");
            assert_eq!(snapped(expected, edge, WORK, 96), expected);
        }
    }

    #[test]
    fn corners_stop_at_the_work_area_at_150_percent() {
        let proposal = RECT {
            left: -480,
            top: -784,
            right: 240,
            bottom: 260,
        };
        let lower = snapped(proposal, WMSZ_BOTTOMRIGHT, WORK, 144);
        assert_eq!(
            lower,
            RECT {
                right: WORK.right,
                bottom: WORK.bottom,
                ..proposal
            }
        );

        let proposal = RECT {
            left: -2220,
            top: -1300,
            right: -1440,
            bottom: -276,
        };
        let upper = snapped(proposal, WMSZ_TOPLEFT, WORK, 144);
        assert_eq!(
            upper,
            RECT {
                left: WORK.left,
                top: WORK.top,
                ..proposal
            }
        );
    }
}
