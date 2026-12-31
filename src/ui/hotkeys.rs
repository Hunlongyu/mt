//! Global shortcuts belong to the long-lived app host, even when both
//! panels are hidden or the tray menu is rebuilt.
use super::*;
use crate::platform::windows::{
    Anchor, Foreground, Location, TextTarget, fit_to_pixels, mouse_anchor,
};

#[cfg(test)]
pub(super) const CLIPBOARD: &str = "Alt+C";
pub(super) const LAUNCHER: &str = "Alt+Space";

pub(super) fn same_key(left: &str, right: &str) -> bool {
    use nsh_core::desktop::Shortcut;
    Shortcut::parse(left, false)
        .is_ok_and(|key| Shortcut::parse(right, false).is_ok_and(|other| other == key))
}

#[derive(Clone, Copy)]
enum Action {
    Show(Panel),
    Lock,
}

#[derive(Clone, Copy)]
struct Binding {
    failed: Signal<Option<String>>,
    retry: Signal<usize>,
}

impl Binding {
    fn install(shell: Shell, action: Action) -> Self {
        let binding = Self {
            failed: signal(None),
            retry: signal(0),
        };
        // Each effect owns just its own accelerator and pending registration.
        // NSH releases both on key change, disable, retry or shutdown. Other
        // preference edits must not interrupt a working shortcut.
        let desired = computed(move || {
            // The Windows global binding would consume Alt+C / Alt+Space
            // before a settings recorder could capture either combination.
            if shell.settings.get() && shell.recording_shortcut.get() {
                return None;
            }
            let locked = shell.lock.active.get();
            shell.clips.prefs.with(|prefs| match action {
                // Temporarily release even Shift+letter chords while the
                // password prompt needs to receive upper-case characters.
                Action::Show(_) if locked => None,
                Action::Show(Panel::Clipboard) => {
                    prefs.enabled.then(|| (prefs.hotkey.clone(), None))
                }
                Action::Show(Panel::Launcher) => shell.launcher_data.activation.with(|a| {
                    a.enabled.then(|| {
                        (
                            a.hotkey.clone(),
                            a.conflicts(prefs).then_some("启动面板快捷键与剪贴板冲突"),
                        )
                    })
                }),
                Action::Lock => shell.lock.saved.with(|cfg| {
                    if !screen::available(cfg, shell.in_memory())
                        || (locked && cfg.requires_password())
                    {
                        return None;
                    }
                    let conflict = shell
                        .launcher_data
                        .activation
                        .with(|a| screen::conflict_message(cfg, a, prefs));
                    Some((cfg.hotkey.clone(), conflict))
                }),
                Action::Show(Panel::Settings) => None,
            })
        });
        effect(move || {
            let _ = binding.retry.get();
            let previous = binding.failed.get_untracked();
            binding.failed.set(None);
            let Some((key, conflict)) = desired.get() else {
                return;
            };
            // Registering the same chord twice replaces the first NSH
            // callback. Protect existing clipboard shortcuts on disk too.
            if let Some(reason) = conflict {
                shell.feedback(format!("{reason}，请在设置中修改"));
                return;
            }
            let retry = previous.as_ref() == Some(&key);
            let answer = desktop::register_global_shortcut(&key, move || match action {
                Action::Show(panel) => toggle(shell, panel),
                Action::Lock => shell.lock.toggle(shell),
            });
            drop(spawn(async move {
                if !answer.await {
                    shell.feedback(format!("{key} 注册失败，可在托盘重试"));
                    binding.failed.set(Some(key));
                } else if retry {
                    shell.feedback(format!("{key} 已启用"));
                }
            }));
        });
        binding
    }
}

#[derive(Clone, Copy)]
pub(super) struct Hotkeys([Binding; 3]);

impl Hotkeys {
    pub(super) fn install(shell: Shell) -> Self {
        Self(
            [
                Action::Show(Panel::Clipboard),
                Action::Show(Panel::Launcher),
                Action::Lock,
            ]
            .map(|action| Binding::install(shell, action)),
        )
    }

    pub(super) fn retry_item(self) -> Option<desktop::MenuItem> {
        let failed: Vec<_> = self.0.iter().filter_map(|b| b.failed.get()).collect();
        if failed.is_empty() {
            return None;
        }
        let title = format!("重新注册 {}", failed.join("、"));
        Some(desktop::MenuItem::new(title).on_select(move || {
            for binding in self.0 {
                if binding.failed.get_untracked().is_some() {
                    binding.retry.update(|n| *n = n.wrapping_add(1));
                }
            }
        }))
    }
}

fn toggle(shell: Shell, panel: Panel) {
    if shell.editing.get_untracked() || shell.settings.get_untracked() {
        return;
    }
    let visible = shell.visible(panel).get_untracked();
    let state = shell.window(panel).and_then(|win| win.state());
    // The launcher search field takes focus in a separate owned window.
    let search = panel == Panel::Launcher && shell.launcher_search.get_untracked();
    let browsing = panel == Panel::Clipboard && shell.browsing.get_untracked().is_some();
    if visible && (browsing || search || state.as_ref().is_some_and(|s| s.focused)) {
        shell.hide(panel);
        return;
    }
    if panel == Panel::Clipboard {
        if shell.cancel_caret() {
            return;
        }
        if !visible
            && shell.clips.prefs.with_untracked(|p| p.suppress_fullscreen)
            && Foreground::is_fullscreen()
        {
            return;
        }
    }
    shell.summon(panel);
}

impl Shell {
    pub(super) fn cancel_caret(self) -> bool {
        if let Some(task) = self.pending_caret.replace(None) {
            task.cancel();
            return true;
        }
        false
    }

    /// Position a hidden panel before showing it. Keep its position when
    /// focusing it again while MT is active.
    pub(super) fn summon(self, panel: Panel) {
        if !self.enabled(panel) {
            return;
        }
        self.cancel_caret();
        if panel == Panel::Settings
            || (self.visible(panel).get_untracked() && lifecycle() == Lifecycle::Active)
        {
            self.show(panel);
            return;
        }
        let mouse = mouse_anchor();
        if panel == Panel::Clipboard
            && let Some(target) = TextTarget::capture()
        {
            if let Some(caret) = target.native_anchor() {
                if target.is_current() {
                    self.show_at(panel, Some(caret));
                }
                return;
            }
            let query = self.caret_locator.with(|locator| locator.query(&target));
            let task = spawn(async move {
                let anchor = query.await.or(mouse);
                self.pending_caret.replace(None);
                if target.is_current()
                    && !self.editing.get_untracked()
                    && !self.settings.get_untracked()
                {
                    self.show_at(panel, anchor);
                }
            });
            self.pending_caret.replace(Some(task));
            return;
        }
        self.show_at(panel, mouse);
    }

    pub(super) fn show_at(self, panel: Panel, anchor: Option<Anchor>) {
        if !self.enabled(panel) {
            return;
        }
        if let Some(anchor) = anchor
            && let Some(window) = self.window(panel)
            && let Some(state) = window.state()
        {
            let center = self.clips.prefs.with_untracked(|p| p.center_fallback);
            let requested = self.requested_panel_size(panel, state.bounds.size);
            window.set_bounds(panel_frame(panel, anchor, requested, center));
        }
        if panel == Panel::Clipboard
            && let Some(target) = Foreground::capture()
        {
            // Keep the external input and its suggestion popup alive for
            // the entire browsing session, even on mouse fallback.
            self.launcher_search.set(false);
            self.launcher.set(false);
            self.browsing.set(Some(target));
            self.clipboard.set(true);
        } else {
            self.show(panel);
        }
    }

    pub(super) fn requested_panel_size(self, panel: Panel, current: Size<Points>) -> Size<Points> {
        // The previous monitor or a settings preview may have constrained
        // the last native bounds. Fit from the user's size each time.
        match panel {
            Panel::Clipboard => self.clipboard_size.get(),
            Panel::Launcher => {
                let (cols, rows) = self.grid_shape.get_untracked();
                let (w, h) = launcher_layout::dimensions(cols, rows);
                size(px(w), px(h))
            }
            Panel::Settings => current,
        }
    }
}

fn panel_frame(
    panel: Panel,
    Anchor {
        target,
        area,
        scale,
    }: Anchor,
    requested: Size<Points>,
    center_fallback: bool,
) -> WindowFrame {
    let mut width = px(requested.width.0.round()).min(area.size.width);
    let mut height = px(requested.height.0.round()).min(area.size.height);
    if panel == Panel::Launcher {
        let (cols, rows) = launcher_layout::shape(requested.width.0, requested.height.0);
        let (w, h) = launcher_layout::dimensions(cols, rows);
        let (w, h) = launcher_layout::fit(w.min(area.size.width.0), h.min(area.size.height.0));
        (width, height) = (px(w), px(h));
    }
    let origin = match target {
        Location::Mouse(p) if panel == Panel::Launcher => {
            point(p.x - width * 0.5, p.y - height * 0.5)
        }
        Location::Mouse(_) if center_fallback => point(
            area.center().x - width * 0.5,
            area.center().y - height * 0.5,
        ),
        Location::Mouse(p) => p,
        Location::Caret(line) => beside_caret(line, area, size(width, height)),
    };
    // A complete frame lets NSH select the destination monitor before
    // showing a hidden HWND, without borrowing its previous physical size.
    let bounds = fit_to_pixels(Bounds::new(origin, size(width, height)), area, scale);
    WindowFrame {
        x: Some(bounds.left()),
        y: Some(bounds.top()),
        width: Some(bounds.size.width),
        height: Some(bounds.size.height),
        ..Default::default()
    }
}

/// Prefer a corner just outside the text line. If the screen is too short
/// for either vertical placement, keep the caret clear by moving alongside it.
fn beside_caret(line: Bounds<Points>, area: Bounds<Points>, panel: Size<Points>) -> Point<Points> {
    let gap = px(4.0);
    let below = line.bottom() + gap;
    let above = line.top() - gap - panel.height;
    let x = if line.left() + panel.width <= area.right() {
        line.left()
    } else {
        line.right() - panel.width
    };
    if below + panel.height <= area.bottom() {
        return point(x, below);
    }
    if above >= area.top() {
        return point(x, above);
    }
    let y = line.center().y - panel.height * 0.5;
    let right = line.right() + gap;
    let left = line.left() - gap - panel.width;
    if right + panel.width <= area.right() {
        return point(right, y);
    }
    if left >= area.left() {
        return point(left, y);
    }
    // No side can hold the entire window. Minimize the vertical overlap.
    point(
        x,
        if line.center().y > area.center().y {
            above
        } else {
            below
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::desktop::{Key, Shortcut};

    fn anchor(target: Location, area: Bounds<Points>) -> Anchor {
        Anchor {
            target,
            area,
            scale: 1.0,
        }
    }

    #[test]
    fn browsing_keeps_activation_and_pointer_focus_with_the_caller() {
        let browsing = panel_attributes(Panel::Clipboard, true);
        assert_eq!(browsing.activate, Some(false));
        assert_eq!(browsing.focusable, Some(false));
        assert_eq!(browsing.level, Some(WindowLevel::Floating));

        let search = panel_attributes(Panel::Clipboard, false);
        assert_eq!(search.activate, Some(true));
        assert_eq!(search.focusable, Some(true));
        assert_eq!(search.level, Some(WindowLevel::Normal));
        for browsing in [false, true] {
            let launcher = panel_attributes(Panel::Launcher, browsing);
            assert_eq!(launcher.focusable, Some(true));
            assert_eq!(launcher.level, Some(WindowLevel::Normal));
        }
    }

    #[test]
    fn panels_stay_off_the_taskbar_in_browsing_and_search() {
        for (panel, passive) in [
            (Panel::Launcher, false),
            (Panel::Clipboard, false),
            (Panel::Clipboard, true),
        ] {
            let kind = panel_kind(panel);
            assert_eq!(kind, WindowKind::Panel);
            let mut attrs = WindowAttributes::for_kind(kind);
            attrs.merge(&panel_attributes(panel, passive));
            assert_eq!(attrs.taskbar, Some(false));
            assert_eq!(attrs.focusable, Some(!passive));
            assert_eq!(attrs.resizable, Some(true));
            assert_eq!(attrs.level == Some(WindowLevel::Floating), passive);
        }
        assert_eq!(panel_kind(Panel::Settings), WindowKind::Dialog);
    }

    #[test]
    fn default_keys_map_to_their_panels_without_extra_modifiers() {
        let prefs = crate::clips::Prefs::default();
        assert_eq!(prefs.hotkey, CLIPBOARD);
        for (label, key) in [
            (prefs.hotkey.as_str(), Key::Char('c')),
            (LAUNCHER, Key::Space),
            (crate::screen_lock::DEFAULT_HOTKEY, Key::Char('l')),
        ] {
            assert_eq!(
                Shortcut::parse(label, false).unwrap(),
                Shortcut {
                    alt: true,
                    ..Shortcut::key(key)
                }
            );
        }
    }

    #[test]
    fn hidden_launcher_centers_on_pointer_and_avoids_taskbar() {
        let area = Bounds::new(point(px(-1280.0), px(40.0)), size(px(1280.0), px(900.0)));
        let at = |x, y| {
            panel_frame(
                Panel::Launcher,
                anchor(Location::Mouse(point(px(x), px(y))), area),
                size(px(320.0), px(516.0)),
                true,
            )
        };
        let center = at(-560.0, 450.0);
        assert_eq!((center.x, center.y), (Some(px(-720.0)), Some(px(192.0))));
        let top = at(-1280.0, 0.0);
        assert_eq!((top.x, top.y), (Some(area.left()), Some(area.top())));
        let bottom = at(-1.0, 940.0);
        assert_eq!((bottom.x, bottom.y), (Some(px(-320.0)), Some(px(424.0))));
    }

    #[test]
    fn clipboard_aligns_either_corner_above_or_below_the_input_line() {
        let area = Bounds::new(point(px(1916.0), px(1080.0)), size(px(1536.0), px(864.0)));
        let at = |x, y| {
            let caret = Bounds::new(point(px(x), px(y)), size(px(2.0), px(20.0)));
            let frame = panel_frame(
                Panel::Clipboard,
                anchor(Location::Caret(caret), area),
                size(px(380.0), px(540.0)),
                true,
            );
            (frame.x.unwrap().0, frame.y.unwrap().0)
        };
        assert_eq!(at(2000.0, 1100.0), (2000.0, 1124.0));
        assert_eq!(at(2000.0, 1800.0), (2000.0, 1256.0));
        assert_eq!(at(3440.0, 1100.0), (3062.0, 1124.0));
        assert_eq!(at(3440.0, 1800.0), (3062.0, 1256.0));
    }

    #[test]
    fn clipboard_crosses_fractional_dpi_screens_without_drift_or_clipping() {
        let mut requested = size(px(345.0), px(517.0));
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 1.0] {
            let area = Bounds::new(point(px(-1720.0), px(-960.0)), size(px(1600.0), px(900.0)));
            let caret = Bounds::new(
                point(
                    area.left() + px(31.0 / scale),
                    area.top() + px(97.0 / scale),
                ),
                size(px(1.0 / scale), px(23.0 / scale)),
            );
            let at = |target| {
                panel_frame(
                    Panel::Clipboard,
                    Anchor {
                        target,
                        area,
                        scale,
                    },
                    requested,
                    false,
                )
            };
            let frame = at(Location::Caret(caret));
            let pixels = |v: Points| (v.0 * scale).round();
            assert_eq!(pixels(frame.x.unwrap() - area.left()), 31.0);
            assert_eq!(pixels(frame.y.unwrap() - area.top()), 120.0 + 4.0 * scale);
            assert_eq!(pixels(frame.width.unwrap()), (345.0 * scale).round());
            assert_eq!(pixels(frame.height.unwrap()), (517.0 * scale).round());
            let edge = at(Location::Mouse(point(area.right(), area.bottom())));
            assert_eq!(
                pixels(edge.x.unwrap() - area.left()) + pixels(edge.width.unwrap()),
                1600.0 * scale
            );
            assert_eq!(
                pixels(edge.y.unwrap() - area.top()) + pixels(edge.height.unwrap()),
                900.0 * scale
            );
            requested = size(frame.width.unwrap(), frame.height.unwrap());
        }
    }

    #[test]
    fn short_screen_prefers_the_right_then_the_left_of_the_caret() {
        let area = Bounds::new(point(px(-1280.0), px(40.0)), size(px(1280.0), px(800.0)));
        let at = |x| {
            let line = Bounds::new(point(px(x), px(422.0)), size(px(2.0), px(24.0)));
            let frame = panel_frame(
                Panel::Clipboard,
                anchor(Location::Caret(line), area),
                size(px(344.0), px(516.0)),
                false,
            );
            (frame.x.unwrap().0, frame.y.unwrap().0)
        };
        assert_eq!(at(-690.0), (-684.0, 176.0));
        assert_eq!(at(-120.0), (-468.0, 176.0));
    }

    #[test]
    fn clipboard_mouse_fallback_places_top_left_at_the_pointer_then_clamps() {
        let area = Bounds::new(point(px(0.0), px(0.0)), size(px(1600.0), px(900.0)));
        let at = |x, y| {
            let frame = panel_frame(
                Panel::Clipboard,
                anchor(Location::Mouse(point(px(x), px(y))), area),
                size(px(344.0), px(516.0)),
                false,
            );
            (frame.x.unwrap().0, frame.y.unwrap().0)
        };
        assert_eq!(at(720.0, 150.0), (720.0, 150.0));
        assert_eq!(at(1500.0, 700.0), (1256.0, 384.0));
    }

    #[test]
    fn clipboard_centers_only_the_mouse_fallback_on_its_work_area() {
        let area = Bounds::new(point(px(-1280.0), px(40.0)), size(px(1280.0), px(900.0)));
        let frame = panel_frame(
            Panel::Clipboard,
            anchor(Location::Mouse(point(px(-1100.0), px(60.0))), area),
            size(px(344.0), px(516.0)),
            true,
        );
        assert_eq!((frame.x, frame.y), (Some(px(-812.0)), Some(px(232.0))));
    }

    #[test]
    fn launcher_recovers_its_grid_after_a_small_or_fractional_dpi_screen() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let (owner, shell) = nsh_core::element::create_root(|| Shell::new(Ok(None)));
        let full = size(px(320.0), px(516.0));
        let mut current = full;
        for (scale, w, h, expected) in [
            (1.0, 250.0, 440.0, size(px(244.0), px(436.0))),
            (1.25, 1536.0, 864.0, full),
            (1.5, 300.0, 400.0, size(px(244.0), px(356.0))),
            (1.0, 1920.0, 1032.0, full),
        ] {
            let area = Bounds::new(point(px(-w), px(0.0)), size(px(w), px(h)));
            let frame = panel_frame(
                Panel::Launcher,
                Anchor {
                    target: Location::Mouse(area.center()),
                    area,
                    scale,
                },
                shell.requested_panel_size(Panel::Launcher, current),
                false,
            );
            current = size(frame.width.unwrap(), frame.height.unwrap());
            assert_eq!(current, expected);
            assert_eq!(shell.grid_shape.get(), (4, 6));
        }
        owner.dispose();
    }

    #[test]
    fn clipboard_recovers_user_size_after_a_small_screen_or_preview() {
        use crate::platform::windows::launcher_resize::SizeChange;
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let (owner, shell) = nsh_core::element::create_root(|| Shell::new(Ok(None)));
        let small = size(px(280.0), px(400.0));
        let large = size(px(1680.0), px(960.0));
        let fit = |current, room, scale| {
            let area = Bounds::new(point(px(-1680.0), px(40.0)), room);
            let frame = panel_frame(
                Panel::Clipboard,
                Anchor {
                    target: Location::Mouse(area.center()),
                    area,
                    scale,
                },
                shell.requested_panel_size(Panel::Clipboard, current),
                false,
            );
            size(frame.width.unwrap(), frame.height.unwrap())
        };
        let full = size(px(344.0), px(516.0));
        assert_eq!(fit(full, small, 1.25), small);
        assert_eq!(fit(small, large, 1.5), full);
        // Narrowing the clipboard on a short screen must not also shrink its height.
        shell.remember_clipboard_size(SizeChange {
            width: Some(252),
            height: None,
        });
        assert_eq!(fit(small, large, 1.5), size(px(252.0), px(516.0)));
        shell.remember_clipboard_size(SizeChange {
            width: None,
            height: Some(330),
        });
        assert_eq!(fit(small, large, 1.0), size(px(252.0), px(330.0)));
        owner.dispose();
    }

    #[test]
    fn oversized_launcher_fits_before_placement() {
        let area = Bounds::new(point(px(50.0), px(-400.0)), size(px(300.0), px(400.0)));
        let frame = panel_frame(
            Panel::Launcher,
            anchor(Location::Mouse(area.center()), area),
            size(px(784.0), px(612.0)),
            false,
        );
        assert_eq!(frame.x, Some(px(78.0)));
        assert_eq!(frame.y, Some(px(-378.0)));
        assert_eq!(frame.width, Some(px(244.0)));
        assert_eq!(frame.height, Some(px(356.0)));
    }
}
