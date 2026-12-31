//! Borrow the two live panel windows while editing their settings. A preview
//! is not a normal invocation: it has no activation or external paste target.
use super::*;
use crate::platform::windows::fit_to_pixels;
use displays::frame;
use launcher::{HoverEffect, TabAnimation, TabSpeed};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::ui) enum PanelPreview {
    Launcher {
        grid: (u16, u16),
        hover: HoverEffect,
        animation: TabAnimation,
        speed: TabSpeed,
    },
    Clipboard {
        mask_sensitive: bool,
        display_limit: usize,
        paused: bool,
    },
}

impl PanelPreview {
    pub(in crate::ui) fn panel(self) -> Panel {
        match self {
            Self::Launcher { .. } => Panel::Launcher,
            Self::Clipboard { .. } => Panel::Clipboard,
        }
    }
}

impl Settings {
    fn preview(self) -> Option<PanelPreview> {
        match self.page.get() {
            Page::Launcher if self.launch.config.with(|a| a.enabled) => {
                Some(PanelPreview::Launcher {
                    grid: self.appearance.grid.get(),
                    hover: self.appearance.hover.get(),
                    animation: self.appearance.tab_animation.get(),
                    speed: self.appearance.tab_speed.get(),
                })
            }
            Page::Clipboard => {
                let prefs = self.clips.values();
                let enabled = self.shell.clips.prefs.with(|p| p.enabled);
                (enabled && prefs.enabled).then_some(PanelPreview::Clipboard {
                    mask_sensitive: prefs.mask_sensitive,
                    display_limit: prefs.display_limit,
                    paused: prefs.paused,
                })
            }
            _ => None,
        }
    }

    pub(super) fn attach_panel(self) {
        let shell = self.shell;
        let settings = desktop::current_window();
        // A quick return from another app can beat the native bounds update.
        // Keep the pre-settings frames for the entire edit session.
        let original = untracked(|| {
            shell
                .windows
                .with(|windows| windows.each_ref().map(|window| window.as_ref()?.state()))
        });
        let active = move || shell.panel_preview.get_untracked().map(PanelPreview::panel);
        let detach = move || {
            let Some(panel) = active() else { return };
            shell.panel_preview.set(None);
            shell.preview_opacity.set(None);
            if let Some(saved) = original[panel as usize]
                && let Some(window) = shell.window(panel)
            {
                if shell.settings.get_untracked() || !shell.visible(panel).get_untracked() {
                    window.hide();
                }
                let requested = shell.requested_panel_size(panel, saved.bounds.size);
                let restore = displays::for_window(saved).map_or(saved.bounds, |screen| {
                    displays::fit(panel, saved.bounds.origin, requested, &screen)
                });
                window.set_bounds(frame(restore));
            }
        };
        nsh_core::element::cleanup(detach);
        effect(move || {
            let Some(state) = settings
                .state()
                .filter(|s| s.visible && !s.minimized)
                .filter(|_| {
                    shell.settings.get()
                        && !shell.lock.active.get()
                        && lifecycle() == Lifecycle::Active
                })
            else {
                detach();
                return;
            };
            let Some(preview) = self.preview() else {
                detach();
                return;
            };
            let panel = preview.panel();
            if active().is_some_and(|previous| previous != panel) {
                detach();
            }
            let (Some(window), Some(saved)) = (shell.window(panel), original[panel as usize])
            else {
                return;
            };
            let Some(display) = displays::for_window(state) else {
                detach();
                return;
            };
            let requested = match preview {
                PanelPreview::Launcher {
                    grid: (cols, rows), ..
                } => {
                    let (w, h) = launcher_layout::dimensions(cols, rows);
                    size(px(w), px(h))
                }
                PanelPreview::Clipboard { .. } => {
                    shell.requested_panel_size(panel, saved.bounds.size)
                }
            };
            let Some((host, bounds)) = beside(
                state.bounds,
                requested,
                display.visible_bounds,
                display.scale_factor,
            ) else {
                detach();
                return;
            };
            if host.left() != state.bounds.left() {
                settings.set_bounds(WindowFrame {
                    x: Some(host.left()),
                    ..Default::default()
                });
            }
            let opacity = |field: Signal<String>, min, saved| {
                field
                    .with(|v| v.trim().parse::<u8>().ok())
                    .filter(|n| (min..=100).contains(n))
                    .unwrap_or(saved)
            };
            shell.preview_opacity.set(Some((
                opacity(self.appearance.alpha, 30, shell.launcher_opacity.get()),
                opacity(
                    self.clips.opacity,
                    50,
                    shell.clips.prefs.with(|p| p.opacity),
                ),
            )));
            if active() != Some(panel)
                || untracked(|| window.state()).is_none_or(|s| s.bounds != bounds)
            {
                window.set_bounds(frame(bounds));
            }
            shell.panel_preview.set(Some(preview));
        });
    }
}

// Prefer the right, then the left. On smaller displays move the settings
// window only as far as needed to make room. Never cover a settings control.
fn beside(
    mut host: Bounds<Points>,
    requested: Size<Points>,
    area: Bounds<Points>,
    scale: f32,
) -> Option<(Bounds<Points>, Bounds<Points>)> {
    let gap = px(8.0);
    let width = requested.width.min(area.size.width - host.size.width - gap);
    let height = requested.height.min(area.size.height);
    if width < px(240.0) || height < px(276.0) {
        return None;
    }
    let right = area.right() - host.right() - gap;
    let left = host.left() - area.left() - gap;
    let x = if right >= width || (left < width && right >= left) {
        host.origin.x = host
            .origin
            .x
            .min(area.right() - host.size.width - gap - width);
        host.right() + gap
    } else {
        host.origin.x = host.origin.x.max(area.left() + gap + width);
        host.left() - gap - width
    };
    let bounds = Bounds::new(point(x, host.top()), size(width, height));
    Some((host, fit_to_pixels(bounds, area, scale)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switches_sides_and_never_covers_settings() {
        let rect = |x, y, w, h| Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
        let area = rect(-1920.0, 0.0, 1920.0, 1040.0);
        let panel = size(px(344.0), px(516.0));
        let host = rect(-1360.0, 220.0, 800.0, 600.0);
        let (unchanged, right) = beside(host, panel, area, 1.25).unwrap();
        assert_eq!(unchanged, host);
        assert_eq!(right.left(), host.right() + px(8.0));
        assert_eq!(right.top(), host.top());
        let host = rect(-840.0, 500.0, 800.0, 500.0);
        let (_, left) = beside(host, panel, area, 1.25).unwrap();
        assert_eq!(left.right() + px(8.0), host.left());
        assert!(left.bottom() <= area.bottom());
        let small = rect(0.0, 0.0, 1280.0, 680.0);
        let (moved, right) = beside(rect(240.0, 40.0, 800.0, 600.0), panel, small, 1.0).unwrap();
        assert_eq!(right.left(), moved.right() + px(8.0));
        assert_eq!(right.right(), small.right());
        assert!(beside(small, panel, small, 1.0).is_none());
    }

    #[test]
    fn only_the_selected_module_can_preview_its_draft() {
        with_preview(|ui| {
            assert!(ui.preview().is_none());
            ui.page.set(Page::Launcher);
            ui.appearance.grid.set((6, 5));
            ui.appearance.tab_animation.set(TabAnimation::SharedAxis);
            ui.appearance.tab_speed.set(TabSpeed::ThreeQuarters);
            assert!(matches!(
                ui.preview(),
                Some(PanelPreview::Launcher {
                    grid: (6, 5),
                    animation: TabAnimation::SharedAxis,
                    speed: TabSpeed::ThreeQuarters,
                    ..
                })
            ));
            assert_eq!(ui.shell.grid_shape.get(), (4, 6));
            ui.launch.config.update(|c| c.enabled = false);
            assert!(ui.preview().is_none());
            ui.page.set(Page::Clipboard);
            assert!(matches!(ui.preview(), Some(PanelPreview::Clipboard { .. })));
            ui.page.set(Page::About);
            assert!(ui.preview().is_none());
        });
    }
}
