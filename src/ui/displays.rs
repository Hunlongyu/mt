//! Resolve a window against the current desktop, including the brief interval
//! when Windows has removed a monitor but NSH still reports its old id.
use super::*;
use crate::platform::windows::fit_to_pixels;
use nsh_core::desktop::{Display, DisplayId, WindowMode, WindowState};

pub(super) fn resolve(
    screens: &[Display],
    id: Option<DisplayId>,
    bounds: Bounds<Points>,
) -> Option<&Display> {
    if let Some(current) = screens
        .iter()
        .find(|d| Some(d.id) == id && d.bounds.intersects(&bounds))
    {
        return Some(current);
    }
    // Largest overlap first. If the whole window was on an unplugged
    // monitor, bring it back to the nearest remaining work area.
    let score = |d: &Display| {
        let overlap = bounds.intersect(&d.bounds).size;
        let area = overlap.width.0 * overlap.height.0;
        if area > 0.0 {
            return area;
        }
        let center = bounds.center();
        let dx = center.x.0 - center.x.0.clamp(d.bounds.left().0, d.bounds.right().0);
        let dy = center.y.0 - center.y.0.clamp(d.bounds.top().0, d.bounds.bottom().0);
        -(dx * dx + dy * dy)
    };
    screens.iter().max_by(|a, b| score(a).total_cmp(&score(b)))
}

pub(super) fn for_window(state: WindowState) -> Option<Display> {
    resolve(&desktop::displays(), state.display, state.bounds).cloned()
}

pub(super) fn fit(
    panel: Panel,
    origin: Point<Points>,
    mut requested: Size<Points>,
    screen: &Display,
) -> Bounds<Points> {
    let area = screen.visible_bounds;
    if panel == Panel::Launcher {
        let (w, h) = launcher_layout::fit(
            requested.width.0.min(area.size.width.0),
            requested.height.0.min(area.size.height.0),
        );
        requested = size(px(w), px(h));
    }
    fit_to_pixels(Bounds::new(origin, requested), area, screen.scale_factor)
}

pub(super) fn frame(bounds: Bounds<Points>) -> WindowFrame {
    WindowFrame {
        x: Some(bounds.left()),
        y: Some(bounds.top()),
        width: Some(bounds.size.width),
        height: Some(bounds.size.height),
        ..Default::default()
    }
}

pub(super) fn bind(shell: Shell) {
    // Subscribe only to changes in the desktop. Never chase ordinary moves,
    // snap during a manual resize or feed our own bounds back into this effect.
    effect(move || {
        let screens = desktop::displays();
        untracked(|| {
            for panel in [Panel::Settings, Panel::Clipboard, Panel::Launcher] {
                if (panel == Panel::Settings) != shell.settings.get() {
                    continue; // The settings preview controls its borrowed window.
                }
                let Some(window) = shell.window(panel) else {
                    continue;
                };
                let Some(state) = window
                    .state()
                    .filter(|s| s.visible && !s.minimized && s.mode == WindowMode::Normal)
                else {
                    continue;
                };
                let Some(screen) = resolve(&screens, state.display, state.bounds) else {
                    continue;
                };
                let requested = shell.requested_panel_size(panel, state.bounds.size);
                let next = fit(panel, state.bounds.origin, requested, screen);
                if next != state.bounds {
                    window.set_bounds(frame(next));
                }
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Points> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    #[test]
    fn stale_monitor_id_follows_overlap_then_nearest_screen_on_disconnect() {
        let a = rect(0.0, 0.0, 1920.0, 1080.0);
        let b = rect(-1280.0, -160.0, 1280.0, 960.0);
        let mut screens = [
            Display::new(DisplayId(1), a, a, true),
            Display::new(DisplayId(2), b, rect(-1280.0, -160.0, 1280.0, 920.0), false),
        ];
        screens[1].scale_factor = 1.25;
        let removed = rect(-1740.0, 700.0, 344.0, 516.0);
        assert!(resolve(&[], None, removed).is_none());
        for (id, bounds) in [
            (Some(DisplayId(9)), removed),
            (Some(DisplayId(1)), rect(-1000.0, 5.0, 344.0, 516.0)),
            (None, rect(-300.0, 5.0, 344.0, 516.0)),
        ] {
            let screen = resolve(&screens, id, bounds).unwrap();
            assert_eq!(screen.id, DisplayId(2));
            let result = fit(Panel::Clipboard, bounds.origin, bounds.size, screen);
            assert_eq!(result, result.intersect(&screen.visible_bounds));
        }
    }

    #[test]
    fn work_area_shrink_and_restore_use_the_original_grid_and_settings_size() {
        let area = rect(1916.0, 1080.0, 900.0, 660.0);
        let mut d = Display::new(
            DisplayId(3),
            area,
            rect(1916.0, 1112.0, 775.2, 480.0),
            false,
        );
        d.scale_factor = 1.25;
        let origin = point(px(2560.0), px(1610.0));
        let grid = size(px(320.0), px(516.0));
        let small = fit(Panel::Launcher, origin, grid, &d);
        assert_eq!(small.size, size(px(320.0), px(436.0)));
        assert_eq!(small.right(), d.visible_bounds.right());
        assert_eq!(small.bottom(), d.visible_bounds.bottom());
        assert_eq!(
            fit(Panel::Settings, origin, size(px(800.0), px(600.0)), &d),
            d.visible_bounds
        );
        d.visible_bounds = area;
        d.scale_factor = 1.5;
        let restored = fit(Panel::Launcher, small.origin, grid, &d);
        assert_eq!(restored.size, grid);
        assert_eq!(restored, restored.intersect(&area));
    }
}
