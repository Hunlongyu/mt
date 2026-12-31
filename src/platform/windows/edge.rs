//! Edge detection only reads pointer geometry. After a successful summon
//! the temporary outside-click observer lives until dismissal.
mod clicks;
use super::{Anchor, Location, display_point};
pub(crate) use clicks::Clicks;
use nsh_platform_windows::windows::{
    Win32::{
        Foundation::{POINT, RECT},
        Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromPoint},
        System::Threading::{
            OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            WindowsAndMessaging::{GetCursorPos, GetForegroundWindow, GetWindowThreadProcessId},
        },
    },
    core::{Owned, PWSTR},
};
use std::time::{Duration, Instant};

// The settings grid is stored row-wise, skipping its center.
const LEFT: usize = 3;
const RIGHT: usize = 4;
const TOP: usize = 1;
const BOTTOM: usize = 6;

fn zone_at(
    p: POINT,
    r: RECT,
    dpi: u32,
    zones: &[bool; 8],
    exposed: impl Fn(POINT) -> bool,
) -> Option<usize> {
    let pixels = |dip: u32| ((dip * dpi + 48) / 96).max(1) as i32;
    let thickness = pixels(4);
    let corner = pixels(16);
    // RECT excludes the final column and row. Probe just beyond each
    // physical edge at the cursor's other coordinate, including partial seams.
    let sides = [
        (
            LEFT,
            p.x - r.left,
            POINT {
                x: r.left - 1,
                y: p.y,
            },
        ),
        (RIGHT, r.right - 1 - p.x, POINT { x: r.right, y: p.y }),
        (
            TOP,
            p.y - r.top,
            POINT {
                x: p.x,
                y: r.top - 1,
            },
        ),
        (
            BOTTOM,
            r.bottom - 1 - p.y,
            POINT {
                x: p.x,
                y: r.bottom,
            },
        ),
    ];
    if sides.iter().any(|&(_, d, _)| d < 0) || sides.iter().all(|&(_, d, _)| d >= thickness) {
        return None;
    }
    let open = sides.map(|(_, d, probe)| d < corner && exposed(probe));
    for (zone, x, y) in [(0, 0, 2), (2, 1, 2), (5, 0, 3), (7, 1, 3)] {
        if zones[zone] && open[x] && open[y] && (sides[x].1 < thickness || sides[y].1 < thickness) {
            return Some(zone);
        }
    }
    sides
        .iter()
        .enumerate()
        .find_map(|(i, &(zone, d, _))| (zones[zone] && open[i] && d < thickness).then_some(zone))
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Site {
    display: usize,
    zone: usize,
}

fn sample(cursor: POINT, zones: &[bool; 8], every_screen: bool) -> Option<Site> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: all handles are borrowed, and all outputs use local buffers.
    unsafe {
        let monitor = MonitorFromPoint(cursor, MONITOR_DEFAULTTONULL);
        if monitor.is_invalid() || !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return None;
        }
        let (mut dx, mut dy) = (96, 96);
        if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy).is_err() {
            dx = 96;
        }
        let zone = zone_at(cursor, info.rcMonitor, dx, zones, |probe| {
            every_screen || MonitorFromPoint(probe, MONITOR_DEFAULTTONULL).is_invalid()
        })?;
        Some(Site {
            display: monitor.0 as usize,
            zone,
        })
    }
}

#[derive(Default)]
pub(crate) struct Dwell {
    last: Option<POINT>,
    pending: Option<(Site, Instant)>,
    fired: Option<Site>,
    cooldown: Option<Instant>,
}

impl Dwell {
    pub(crate) fn at_start(zones: &[bool; 8], every_screen: bool) -> Self {
        let mut cursor = POINT::default();
        // A pointer already parked at an edge is not a new invocation.
        // SAFETY: Windows writes only to this local point.
        if unsafe { GetCursorPos(&mut cursor) }.is_err() {
            return Self::default();
        }
        Self::primed(cursor, sample(cursor, zones, every_screen))
    }

    fn primed(cursor: POINT, site: Option<Site>) -> Self {
        Self {
            last: Some(cursor),
            fired: site,
            ..Self::default()
        }
    }

    fn ready(&mut self, site: Option<Site>, now: Instant) -> bool {
        if self.fired.is_some() && self.fired == site {
            return false;
        }
        self.fired = None;
        if self.cooldown.is_some_and(|end| now < end) {
            // Recheck at the end of cooldown even if the pointer re-entered
            // immediately and then stopped moving.
            self.last = None;
            return false;
        }
        self.cooldown = None;
        let Some(site) = site else {
            self.pending = None;
            return false;
        };
        let Some((_, since)) = self.pending.filter(|&(old, _)| old == site) else {
            self.pending = Some((site, now));
            return false;
        };
        if now.duration_since(since) < Duration::from_millis(180) {
            return false;
        }
        self.pending = None;
        self.fired = Some(site);
        self.cooldown = Some(now + Duration::from_millis(100));
        true
    }

    pub(crate) fn pause(&mut self) {
        self.last = None;
        self.pending = None;
    }

    pub(crate) fn poll(&mut self, zones: &[bool; 8], every_screen: bool) -> Option<Anchor> {
        let mut cursor = POINT::default();
        // SAFETY: Windows writes a position into the local output buffer.
        if unsafe { GetCursorPos(&mut cursor) }.is_err() {
            self.pause();
            return None;
        }
        // An idle pointer outside a pending dwell needs no monitor queries.
        if self.last.replace(cursor) == Some(cursor) && self.pending.is_none() {
            return None;
        }
        if !self.ready(sample(cursor, zones, every_screen), Instant::now()) {
            return None;
        }
        // Resolve NSH's display identity only on a completed dwell. Anchor to
        // the same sample, even if the mouse subsequently crosses a seam.
        let (point, display) = display_point(cursor)?;
        Some(Anchor::new(Location::Mouse(point), &display))
    }
}

/// Called only after a completed dwell and only for nonempty process lists.
pub(crate) fn foreground_process() -> Option<String> {
    let mut pid = 0;
    // SAFETY: query-only handle is released by Owned, len is in UTF-16 units.
    unsafe {
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let process = Owned::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?);
        let mut path = vec![0u16; 32768];
        let mut len = path.len() as u32;
        QueryFullProcessImageNameW(
            *process,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut len,
        )
        .ok()?;
        let name = path[..len as usize].rsplit(|&c| c == b'\\' as u16).next()?;
        String::from_utf16(name).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DISPLAY: RECT = RECT {
        left: -1200,
        top: 0,
        right: 0,
        bottom: 900,
    };

    #[test]
    fn zones_use_the_grid_order_and_physical_last_pixel() {
        for (zone, (x, y)) in [
            (-1200, 0),
            (-600, 0),
            (-1, 0),
            (-1200, 450),
            (-1, 450),
            (-1200, 899),
            (-600, 899),
            (-1, 899),
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(
                zone_at(POINT { x, y }, DISPLAY, 96, &[true; 8], |_| true),
                Some(zone)
            );
        }
    }

    #[test]
    fn seams_are_per_pixel_and_corners_require_two_exposed_sides() {
        let outer = |x, y| {
            zone_at(POINT { x, y }, DISPLAY, 96, &[true; 8], |p| {
                p.x != 0 || p.y >= 500
            })
        };
        assert_eq!(outer(-1, 100), None);
        assert_eq!(outer(-1, 501), Some(RIGHT));
        assert_eq!(outer(-1, 0), Some(TOP));
        assert_eq!(outer(-1, 899), Some(7));
        assert_eq!(outer(-10, 10), None);
        let p = POINT { x: -6, y: 27 };
        assert_eq!(zone_at(p, DISPLAY, 96, &[true; 8], |_| true), None);
        assert_eq!(zone_at(p, DISPLAY, 192, &[true; 8], |_| true), Some(2));
    }

    #[test]
    fn starting_on_an_edge_requires_leaving_and_reentering() {
        let site = Some(Site {
            display: 1,
            zone: LEFT,
        });
        let mut dwell = Dwell::primed(POINT::default(), site);
        let now = Instant::now();
        assert!(!dwell.ready(site, now));
        assert!(!dwell.ready(site, now + Duration::from_secs(1)));
        assert!(!dwell.ready(None, now + Duration::from_secs(2)));
        assert!(!dwell.ready(site, now + Duration::from_secs(3)));
        assert!(dwell.ready(site, now + Duration::from_millis(3200)));
    }

    #[test]
    fn dwell_restarts_between_displays_and_must_leave_to_rearm() {
        let start = Instant::now();
        let mut dwell = Dwell::default();
        let mut at = |ms, display| {
            let hit = (display > 0).then_some(Site {
                display,
                zone: LEFT,
            });
            dwell.ready(hit, start + Duration::from_millis(ms))
        };
        assert!(!at(0, 1));
        assert!(!at(170, 2));
        assert!(!at(349, 2));
        assert!(at(350, 2));
        assert!(!at(360, 0));
        assert!(!at(380, 2));
        assert!(!at(450, 2));
        assert!(!at(560, 2));
        assert!(at(630, 2));
        assert!(!at(1300, 2));
        assert!(!at(1800, 2));
    }
}
