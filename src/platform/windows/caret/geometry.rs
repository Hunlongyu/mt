//! Map edit-control geometry into physical screen pixels. A hidden Qt input
//! child can report coordinates outside its client box (notably DingTalk).
use nsh_platform_windows::windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::Gdi::{ClientToScreen, MONITOR_DEFAULTTONEAREST, MonitorFromPoint},
    UI::{
        HiDpi::{
            DPI_AWARENESS_CONTEXT, DPI_AWARENESS_PER_MONITOR_AWARE,
            GetAwarenessFromDpiAwarenessContext, GetDpiForMonitor, GetWindowDpiAwarenessContext,
            MDT_EFFECTIVE_DPI, SetThreadDpiAwarenessContext,
        },
        WindowsAndMessaging::{GA_ROOT, GetAncestor, GetWindowRect},
    },
};

struct DpiScope(DPI_AWARENESS_CONTEXT);

impl Drop for DpiScope {
    fn drop(&mut self) {
        // SAFETY: the previous context was saved on this thread. This guard
        // never crosses an await or a thread boundary.
        unsafe {
            SetThreadDpiAwarenessContext(self.0);
        }
    }
}

fn window_rect(window: HWND) -> Option<RECT> {
    let mut bounds = RECT::default();
    // SAFETY: the destination lives through the call. Stale handles fail.
    unsafe { GetWindowRect(window, &mut bounds) }.ok()?;
    Some(bounds)
}

#[derive(Clone, Copy)]
pub(super) enum Space {
    Client,
    Screen,
}

pub(super) fn physical(owner: HWND, mut rect: RECT, space: Space) -> Option<RECT> {
    if owner.is_invalid() {
        return None;
    }
    // SAFETY: window queries only. Restore the original per-monitor context
    // on every path before returning to the application's other work.
    unsafe {
        let context = GetWindowDpiAwarenessContext(owner);
        let previous = SetThreadDpiAwarenessContext(context);
        if previous.0.is_null() {
            return None;
        }
        let scope = DpiScope(previous);
        if matches!(space, Space::Client) {
            let mut a = POINT {
                x: rect.left,
                y: rect.top,
            };
            let mut b = POINT {
                x: rect.right,
                y: rect.bottom,
            };
            if !ClientToScreen(owner, &mut a).as_bool() || !ClientToScreen(owner, &mut b).as_bool()
            {
                return None;
            }
            rect = RECT {
                left: a.x.min(b.x),
                right: a.x.max(b.x),
                top: a.y,
                bottom: b.y,
            };
        }
        if GetAwarenessFromDpiAwarenessContext(context) == DPI_AWARENESS_PER_MONITOR_AWARE {
            return Some(rect);
        }
        // Child HWNDs can reject LogicalToPhysicalPointForPerMonitorDPI.
        // Read the same top-level frame in each coordinate space instead.
        let root = GetAncestor(owner, GA_ROOT);
        let logical = window_rect(root)?;
        drop(scope);
        remap(rect, logical, window_rect(root)?)
    }
}

fn remap(rect: RECT, from: RECT, to: RECT) -> Option<RECT> {
    fn axis(lo: i32, hi: i32, start: i32, end: i32) -> Option<impl Fn(i32) -> i32> {
        if hi <= lo || end <= start {
            return None;
        }
        let scale = (f64::from(end) - f64::from(start)) / (f64::from(hi) - f64::from(lo));
        Some(move |p| (f64::from(start) + (f64::from(p) - f64::from(lo)) * scale).round() as i32)
    }
    let x = axis(from.left, from.right, to.left, to.right)?;
    let y = axis(from.top, from.bottom, to.top, to.bottom)?;
    Some(RECT {
        left: x(rect.left),
        right: x(rect.right),
        top: y(rect.top),
        bottom: y(rect.bottom),
    })
}

fn monitor_dpi(pos: POINT) -> u32 {
    let (mut x, mut y) = (0, 0);
    // SAFETY: only queries the monitor containing the physical caret.
    unsafe {
        let monitor = MonitorFromPoint(pos, MONITOR_DEFAULTTONEAREST);
        if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y).is_ok() && y != 0 {
            return y;
        }
    }
    96
}

pub(super) fn center(rect: RECT) -> POINT {
    // Win32's right/bottom edges are exclusive. Rounding toward zero would
    // move [-1, 0) onto the display to the right (or below) of the seam.
    let middle = |a, b| (i64::from(a) + i64::from(b)).div_euclid(2) as i32;
    POINT {
        x: middle(rect.left, rect.right),
        y: middle(rect.top, rect.bottom),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Caret {
    pub rect: RECT,
    /// The actual insertion point selects the display, even if a synthetic
    /// line height for a tiny caret extends across the next monitor.
    pub position: POINT,
}

pub(super) struct Viewport {
    bounds: RECT,
    origin: Option<POINT>,
}

impl Viewport {
    pub(super) fn capture(window: HWND, owner: HWND) -> Option<Self> {
        let bounds = window_rect(window)?;
        let origin = physical(owner, RECT::default(), Space::Client).map(center);
        Some(Self { bounds, origin })
    }

    pub(super) fn accept(&self, rect: RECT) -> Option<Caret> {
        self.validate(rect, monitor_dpi)
    }

    fn validate(&self, mut rect: RECT, dpi: impl FnOnce(POINT) -> u32) -> Option<Caret> {
        let width = rect.right.checked_sub(rect.left)?;
        let height = rect.bottom.checked_sub(rect.top)?;
        if height <= 0 || width < 0 || height > 512 {
            return None;
        }
        // Some controls park a dummy caret at the client origin. A tiny
        // caret away from it, however, marks a real input line in DingTalk.
        if self
            .origin
            .is_some_and(|p| p.x.abs_diff(rect.left) <= 1 && p.y.abs_diff(rect.top) <= 1)
        {
            return None;
        }
        let position = center(rect);
        if !(self.bounds.left..self.bounds.right).contains(&position.x)
            || !(self.bounds.top..self.bounds.bottom).contains(&position.y)
        {
            return None;
        }
        if height < 4 {
            let scale = dpi(position);
            let line = ((18 * u64::from(scale) + 48) / 96) as i32;
            rect.bottom = rect.top.checked_add(line)?;
        }
        if width > rect.bottom - rect.top {
            return None;
        }
        Some(Caret { rect, position })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn viewport() -> Viewport {
        Viewport {
            bounds: RECT {
                left: -1760,
                right: -400,
                top: -450,
                bottom: 370,
            },
            origin: Some(POINT { x: -1700, y: -400 }),
        }
    }

    #[test]
    fn insertion_pixel_selects_the_display_before_line_height_expansion() {
        let bounds = RECT {
            left: i32::MIN,
            top: i32::MIN,
            right: 0,
            bottom: 0,
        };
        let edge = RECT {
            left: -1,
            top: -1,
            ..bounds
        };
        let caret = Viewport {
            bounds,
            origin: None,
        }
        .validate(edge, |pixel| {
            assert_eq!(pixel, POINT { x: -1, y: -1 });
            144
        })
        .unwrap();
        assert_eq!(caret.position, POINT { x: -1, y: -1 });
        assert_eq!(caret.rect.bottom, 26);
        let extreme = RECT {
            right: i32::MAX,
            bottom: i32::MIN + 1,
            ..bounds
        };
        assert_eq!(center(extreme), POINT { x: -1, y: i32::MIN });
    }

    #[test]
    fn tiny_caret_marks_the_top_of_a_dpi_scaled_line() {
        for (height, dpi, expected) in [(1, 96, 18), (2, 120, 23), (3, 144, 27)] {
            let caret = RECT {
                left: -810,
                right: -808,
                top: 100,
                bottom: 100 + height,
            };
            let line = viewport().validate(caret, |_| dpi).unwrap();
            assert_eq!(
                line.rect,
                RECT {
                    bottom: 100 + expected,
                    ..caret
                }
            );
        }
    }

    #[test]
    fn rejects_dummy_and_out_of_window_positions_but_preserves_a_thin_caret() {
        let caret = RECT {
            left: -1699,
            right: -1699,
            top: -400,
            bottom: -399,
        };
        assert!(viewport().accept(caret).is_none());
        let regular = RECT {
            top: 100,
            bottom: 120,
            ..caret
        };
        assert_eq!(viewport().accept(regular).unwrap().rect, regular);
        assert!(
            viewport()
                .accept(RECT {
                    left: -400,
                    right: -400,
                    ..regular
                })
                .is_none()
        );
        assert!(
            viewport()
                .accept(RECT {
                    right: -500,
                    ..regular
                })
                .is_none()
        );
    }

    #[test]
    fn child_coordinates_use_the_top_level_scale_and_offset() {
        let logical = RECT {
            left: -800,
            top: 40,
            right: 0,
            bottom: 640,
        };
        let physical = RECT {
            left: -1200,
            top: 100,
            right: 0,
            bottom: 1000,
        };
        let caret = RECT {
            left: -600,
            top: 140,
            right: -598,
            bottom: 142,
        };
        assert_eq!(
            remap(caret, logical, physical),
            Some(RECT {
                left: -900,
                top: 250,
                right: -897,
                bottom: 253
            })
        );
        assert!(remap(caret, RECT::default(), physical).is_none());
    }
}
