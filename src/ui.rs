use crate::{launcher_layout, platform::windows::LeftPress};
use std::{rc::Rc, time::Duration};

use nsh_base::button;
use nsh_core::{
    desktop::{
        WindowAttributes, WindowFrame, WindowFrameStyle, WindowKind, WindowLevel, WindowPosition,
    },
    element::{ImageSrc, desktop},
    platform::Lifecycle,
    prelude::*,
};

macro_rules! icon {
    ($name:literal) => {
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/resources/icons/lucide/",
            $name,
            ".svg"
        ))
    };
}

fn switch_control(
    label: &'static str,
    checked: impl Fn() -> bool + Copy + 'static,
    change: impl Fn(bool) + 'static,
) -> nsh_base::SwitchElement {
    nsh_base::switch()
        .accessibility_label(Some(label.into()))
        .checked(checked)
        .track_style(move |s| {
            s.w(px(40.0))
                .h(px(22.0))
                .rounded_full()
                .p(px(3.0))
                .bg(move || if checked() { ACCENT } else { MUTED })
        })
        .thumb_style(move |s| {
            s.size(px(16.0))
                .rounded_full()
                .bg(SURFACE)
                .ml(move || px(if checked() { 18.0 } else { 0.0 }))
        })
        .on_change(move |on: &bool| change(*on))
}

fn menu_select(min_width: f32) -> nsh_base::SelectElement {
    nsh_base::select()
            .popup_style(move |s| {
             let s = s.bg(SURFACE).rounded(px(8.0)).p(px(4.0)).shadow_lg();
             if min_width > 0.0 { s.min_w(px(min_width)) } else { s }
        })
            .list_style(|s| s.max_h(px(300.0)))
            .item_style(|s| s.text_color(INK).text_size(px(13.0))
                .h(px(30.0)).px_2().rounded(RADIUS).justify_center())
            .item_class(Some("hover:bg-black/5 data-highlighted:bg-black/5 dark:hover:bg-white/10 dark:data-highlighted:bg-white/10".into()))
}

mod activation;
mod clipboard;
mod context_menu;
mod displays;
mod gestures;
mod hotkeys;
mod launcher;
mod notice;
mod preferences;
mod programs;
mod screen;
mod updates;

const INK: AdaptiveColor = AdaptiveColor::rgb(0x202632, 0xeef1f6);
const MUTED: AdaptiveColor = AdaptiveColor::rgb(0x606b7c, 0xb2bbcb);
const DIM: AdaptiveColor = AdaptiveColor::rgb(0x748093, 0xa7b1c2);
const SURFACE: AdaptiveColor = AdaptiveColor::rgb(0xffffff, 0x2d313a);
const CHROME: AdaptiveColor = AdaptiveColor::rgb(0xf4f6fa, 0x23262d);
const LINE: AdaptiveColor = AdaptiveColor::rgb(0xdee4ed, 0x464d59);
const HOVER: AdaptiveColor = AdaptiveColor::rgb(0xe8edf4, 0x3c424d);
const ACCENT: AdaptiveColor = AdaptiveColor::rgb(0x2367e8, 0x80afff);
const ON_TINT: AdaptiveColor = AdaptiveColor::rgb(0x235ecf, 0x8fb8fe);
const TINT: AdaptiveColor = AdaptiveColor::rgb(0xe8f0ff, 0x334562);
const GOLD: AdaptiveColor = AdaptiveColor::rgb(0xdf8d0c, 0xffc05c);
const CYAN: AdaptiveColor = AdaptiveColor::rgb(0x009dc4, 0x43e8ff);
const VIOLET: AdaptiveColor = AdaptiveColor::rgb(0x8054ed, 0xbc96ff);
const PINK: AdaptiveColor = AdaptiveColor::rgb(0xe93687, 0xff72bc);
const MINT: AdaptiveColor = AdaptiveColor::rgb(0x00ae80, 0x5df6b9);
const SUCCESS: AdaptiveColor = AdaptiveColor::rgb(0x087037, 0x65e593);
const DANGER: AdaptiveColor = AdaptiveColor::rgb(0xc63043, 0xff929e);
const RADIUS: Points = px(4.0);
const FONT: &str = "Segoe UI Variable Text";
const HEIGHT: f32 = 516.0;
const TAB_HEIGHT: f32 = 32.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
    Clipboard,
    Launcher,
    Settings,
}

#[derive(Clone, Copy)]
struct Shell {
    #[cfg(test)]
    in_memory: bool,
    clipboard: Signal<bool>,
    clipboard_size: Stored<Size<Points>>,
    browsing: Signal<Option<crate::platform::windows::Foreground>>,
    launcher: Signal<bool>,
    launcher_data: launcher::Data,
    launcher_search: Signal<bool>,
    launcher_menu: Signal<bool>,
    outside_press: Signal<Option<LeftPress>>,
    external_drag: Signal<bool>,
    gestures: gestures::Controller,
    lock: screen::Controller,
    updates: updates::Controller,
    settings: Signal<bool>,
    panel_preview: Signal<Option<preferences::PanelPreview>>,
    preview_opacity: Signal<Option<(u8, u8)>>,
    saving_startup: Signal<bool>,
    recording_shortcut: Signal<bool>,
    settings_page: Signal<preferences::Page>,
    launcher_opacity: Signal<u8>,
    hover_effect: Signal<launcher::HoverEffect>,
    editing: Signal<bool>,
    clips: clipboard::Controller,
    appearance: Signal<Appearance>,
    grid_shape: Memo<(u16, u16)>,
    windows: Signal<[Option<desktop::WindowRef>; 3]>,
    caret_locator: Stored<crate::platform::windows::CaretLocator>,
    pending_caret: Stored<Option<Spawned<()>>>,
    notices: notice::Notices,
}

impl Shell {
    fn new(root: Result<Option<std::path::PathBuf>, String>) -> Self {
        #[cfg(test)]
        let in_memory = matches!(root, Ok(None));
        let launcher_data = launcher::Data::new(root.clone());
        let launcher = signal(false);
        effect(move || {
            if !launcher.get() {
                launcher_data.flush_navigation();
            }
        });
        let gestures = gestures::Controller::new(root.clone());
        let lock = screen::Controller::new(root.clone());
        let updates = updates::Controller::new(root.clone());
        let clips = clipboard::Controller::new(root);
        Self {
            #[cfg(test)]
            in_memory,
            clipboard: signal(false),
            clipboard_size: stored(size(px(344.0), px(HEIGHT))),
            browsing: signal(None),
            launcher,
            launcher_data,
            launcher_search: signal(false),
            launcher_menu: signal(false),
            outside_press: signal(None),
            external_drag: signal(false),
            gestures,
            lock,
            updates,
            settings: signal(false),
            panel_preview: signal(None),
            preview_opacity: signal(None),
            saving_startup: signal(false),
            recording_shortcut: signal(false),
            settings_page: signal(preferences::Page::General),
            launcher_opacity: launcher_data.opacity,
            hover_effect: launcher_data.hover,
            editing: signal(false),
            clips,
            appearance: launcher_data.theme,
            grid_shape: computed(move || launcher_data.shape()),
            windows: signal([None, None, None]),
            caret_locator: stored(crate::platform::windows::CaretLocator::new()),
            pending_caret: stored(None),
            notices: notice::Notices::new(),
        }
    }

    fn in_memory(self) -> bool {
        #[cfg(test)]
        {
            self.in_memory
        }
        #[cfg(not(test))]
        {
            false
        }
    }

    fn visible(self, panel: Panel) -> Signal<bool> {
        match panel {
            Panel::Clipboard => self.clipboard,
            Panel::Launcher => self.launcher,
            Panel::Settings => self.settings,
        }
    }

    fn previewing(self, panel: Panel) -> bool {
        self.panel_preview
            .get()
            .is_some_and(|preview| preview.panel() == panel)
    }

    fn window(self, panel: Panel) -> Option<desktop::WindowRef> {
        self.windows
            .with_untracked(|windows| windows[panel as usize].clone())
    }

    fn enabled(self, panel: Panel) -> bool {
        if self.lock.active.get_untracked() {
            return false;
        }
        match panel {
            Panel::Clipboard => self.clips.prefs.with_untracked(|p| p.enabled),
            Panel::Launcher => self.launcher_data.activation.with_untracked(|a| a.enabled),
            Panel::Settings => true,
        }
    }

    fn show(self, panel: Panel) {
        if !self.enabled(panel) || self.updates.installing.get_untracked() {
            return;
        }
        if panel == Panel::Launcher {
            self.outside_press.set(None);
        }
        if panel == Panel::Settings && !self.settings.get_untracked() {
            self.settings_page.set(preferences::Page::General);
        }
        self.cancel_caret();
        if self.browsing.get_untracked().is_some() {
            self.browsing.set(None);
            if panel != Panel::Clipboard {
                self.clipboard.set(false);
            }
        }
        if panel != Panel::Launcher {
            self.launcher_search.set(false);
        }
        self.notices.clear_detached();
        if self.visible(panel).get_untracked() {
            if let Some(window) = self.window(panel) {
                window.focus();
            }
        } else {
            self.visible(panel).set(true);
        }
    }

    fn hide(self, panel: Panel) {
        self.cancel_caret();
        if panel == Panel::Clipboard {
            self.browsing.set(None);
        }
        let other = match panel {
            Panel::Clipboard => Panel::Launcher,
            Panel::Launcher => Panel::Clipboard,
            Panel::Settings => {
                self.settings.set(false);
                return;
            }
        };
        if self.visible(other).get_untracked() && !self.settings.get_untracked() {
            self.show(other);
        }
        self.visible(panel).set(false);
    }

    fn dismiss_launcher(self) {
        if self.outside_press.get_untracked().is_some() {
            return;
        }
        if self.launcher.get_untracked()
            && !self.in_memory()
            && self.launcher_data.load_error().is_none()
            && let Some(press) = LeftPress::capture()
        {
            self.outside_press.set(Some(press));
            self.launcher_search.set(false);
        } else {
            self.launcher.set(false);
        }
    }

    // Explorer deactivates MT before DragEnter. Raising the launcher on
    // mouse-down would flash it over the very window the user just clicked.
    async fn await_drop(self, press: LeftPress) {
        while LeftPress::held() {
            if !self.external_drag.get_untracked() && press.moved() {
                self.external_drag.set(true);
            }
            timer(Duration::from_millis(16)).await;
            if self.outside_press.get_untracked() != Some(press) {
                return;
            }
        }
        if self.external_drag.get_untracked() {
            // OLE may deliver Drop just after the physical button release.
            timer(Duration::from_millis(70)).await;
        }
        if self.outside_press.get_untracked() == Some(press) {
            batch(|| {
                self.outside_press.set(None);
                self.launcher.set(false);
            });
        }
    }

    fn reopen(self) {
        if !self.enabled(Panel::Launcher)
            || self.updates.installing.get_untracked()
            || self.settings.get_untracked()
            || self.editing.get_untracked()
            || self.launcher_menu.get_untracked()
            || self.launcher_search.get_untracked()
        {
            return;
        }
        // Closing the last visible notification can deactivate the app.
        // Finish that transition before asking NSH to focus the launcher.
        if self.notices.has_detached() {
            self.notices.clear_detached();
            nsh_core::element::after_render(move || {
                drop(spawn(async move {
                    if run_on_main_thread(|| ()).await.is_ok() {
                        self.reopen();
                    }
                }));
            });
            return;
        }
        batch(|| {
            self.clipboard.set(false);
            self.summon(Panel::Launcher);
        });
    }
}

#[cfg(test)]
#[test]
fn reopen_only_summons_the_launcher_and_respects_busy_states() {
    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    let (owner, shell) = nsh_core::element::create_root(|| Shell::new(Ok(None)));
    shell.clipboard.set(true);
    for busy in [
        shell.lock.active,
        shell.settings,
        shell.editing,
        shell.updates.installing,
        shell.launcher_menu,
        shell.launcher_search,
    ] {
        busy.set(true);
        shell.reopen();
        assert!(shell.clipboard.get() && !shell.launcher.get());
        busy.set(false);
    }
    let activation = shell.launcher_data.activation;
    activation.update(|a| a.enabled = false);
    shell.reopen();
    assert!(shell.clipboard.get() && !shell.launcher.get());
    activation.update(|a| a.enabled = true);
    shell.reopen();
    assert!(shell.launcher.get() && !shell.clipboard.get());
    owner.dispose();
}

#[component]
pub fn App() -> impl IntoElement {
    use crate::platform::windows::instance;
    let shell = Shell::new(instance::data_root().map(Some));
    effect(move || {
        let (launcher, clipboard) = shell.preview_opacity.get().unwrap_or_else(|| {
            (
                shell.launcher_opacity.get(),
                shell.clips.prefs.with(|prefs| prefs.opacity),
            )
        });
        crate::platform::windows::set_panel_opacity(launcher, clipboard);
        drop(run_on_main_thread(crate::platform::windows::style_windows));
    });
    let shortcuts = hotkeys::Hotkeys::install(shell);
    if let Some(message) = shell.lock.load_error {
        shell.feedback(message);
    }
    activation::bind(shell);
    displays::bind(shell);
    shell.updates.bind(shell);
    effect(move || {
        let windows = shell.windows.get();
        if windows[Panel::Clipboard as usize].is_some()
            && windows[Panel::Launcher as usize].is_some()
        {
            nsh_core::element::after_render(|| {
                drop(run_on_main_thread(
                    crate::platform::windows::update_install::ready,
                ));
            });
        }
    });
    shell.gestures.bind(shell);
    effect(move || set_color_scheme(shell.appearance.get()));
    effect(move || update_tray(shell, shortcuts));
    desktop::on_reopen(move || shell.reopen());
    // The OS can signal us before NSH has created the launcher. Start consuming
    // requests only once it can be positioned, under this window's lifetime.
    let launcher_ready = computed(move || {
        shell.windows.get()[Panel::Launcher as usize]
            .as_ref()
            .is_some_and(|window| window.state().is_some())
    });
    effect(move || {
        if launcher_ready.get() {
            drop(run_on_main_thread(crate::platform::windows::style_windows));
            drop(spawn(async move {
                loop {
                    instance::reopened().await;
                    shell.reopen();
                }
            }));
        }
    });
    // App-level activation keeps both panels alive while focus moves to
    // the sibling panel, a search field, a context menu or an editor.
    // Scope the release timer to this press, not the lifecycle notification
    // which observed it. Foreground changes can re-run that effect mid-drag.
    effect(move || {
        shell.external_drag.set(false);
        if !shell.launcher.get() || shell.settings.get() || shell.editing.get() {
            shell.outside_press.set(None);
        } else if let Some(press) = shell.outside_press.get() {
            drop(spawn(shell.await_drop(press)));
        }
    });
    let was_active = std::cell::Cell::new(false);
    effect(move || {
        let active = lifecycle() == Lifecycle::Active;
        if active && crate::platform::windows::Foreground::current().is_some_and(|w| w.ours()) {
            shell.outside_press.set(None);
        }
        if was_active.replace(active)
            && !active
            && shell.browsing.get_untracked().is_none()
            && (shell.launcher.get_untracked() || shell.clipboard.get_untracked())
            && !shell.settings.get_untracked()
            && !shell.editing.get_untracked()
        {
            batch(move || {
                shell.clipboard.set(false);
                shell.dismiss_launcher();
                shell.notices.clear_detached();
            });
        }
    });

    on_key("ctrl+,", move |_| {
        if !shell.editing.get_untracked() {
            shell.show(Panel::Settings);
        }
    });

    view()
        .child(panel_window(shell, Panel::Launcher))
        .child(panel_window(shell, Panel::Clipboard))
        .child(when(shell.settings, move || preferences::window(shell)))
        .child(notice::detached(shell))
}

fn update_tray(shell: Shell, shortcuts: hotkeys::Hotkeys) {
    use desktop::MenuItem;
    let locked = shell.lock.active.get() || shell.updates.installing.get();
    let lock = shell.lock.saved.get();
    let can_lock = lock.enabled && !shell.in_memory() && !locked && !shell.lock.saving.get();
    let prefs = shell.clips.prefs.get();
    let paused = prefs.paused;
    let mut items = vec![
        MenuItem::new("剪贴板")
            .disabled(!prefs.enabled || locked)
            .on_select(move || shell.summon(Panel::Clipboard)),
        MenuItem::new("启动面板")
            .disabled(!shell.launcher_data.activation.with(|a| a.enabled) || locked)
            .on_select(move || shell.summon(Panel::Launcher)),
        MenuItem::new("立即锁屏")
            .disabled(!can_lock || lock.paused || shell.recording_shortcut.get())
            .on_select(move || shell.lock.toggle(shell)),
    ];
    if let Some(retry) = shortcuts.retry_item() {
        items.push(retry);
    }
    items.extend([
        MenuItem::separator(),
        MenuItem::new(if paused {
            "恢复剪贴板记录"
        } else {
            "暂停剪贴板记录"
        })
        .disabled(!prefs.enabled || shell.clips.saving.get() || locked)
        .on_select(move || shell.clips.pause(shell, !paused)),
        MenuItem::new(if lock.paused {
            "恢复锁屏"
        } else {
            "暂停锁屏"
        })
        .disabled(!can_lock)
        .on_select(move || shell.lock.pause(shell, !lock.paused)),
        MenuItem::separator(),
        MenuItem::new("设置")
            .disabled(locked)
            .on_select(move || shell.show(Panel::Settings)),
        MenuItem::new(if shell.updates.has_update() {
            "关于 · 有新版本"
        } else {
            "关于"
        })
        .disabled(locked)
        .on_select(move || {
            shell.show(Panel::Settings);
            shell.settings_page.set(preferences::Page::About);
        }),
        MenuItem::separator(),
        MenuItem::new("退出")
            .disabled(shell.updates.installing.get())
            .on_select(desktop::quit),
    ]);
    desktop::set_tray(
        desktop::tray()
            .tooltip("MT")
            .on_click(move |_| shell.summon(Panel::Launcher))
            .menu(items),
    );
}

fn motion(ms: u64) -> Duration {
    if reduce_motion() {
        Duration::ZERO
    } else {
        Duration::from_millis(ms)
    }
}

fn reveal() -> MotionSpec {
    MotionSpec::new(KeyframeTiming::new(165.0).easing(Easing::Bezier(0.18, 0.8, 0.25, 1.0)))
        .values(MotionChannel::Opacity, [0.4, 1.0])
        .values(MotionChannel::TranslateY, [-5.0, 0.0])
}

fn indicator(
    center: impl Fn() -> Option<f32> + 'static,
    duration_ms: impl Fn() -> f32 + Copy + 'static,
) -> impl IntoElement {
    let position = computed(center);
    // Removing the filter hides the underline. The next selection starts
    // under its own label rather than sliding in from the left edge.
    when(
        move || position.get().is_some(),
        move || {
            view()
                .absolute()
                .left(px(0.0))
                .bottom(px(0.0))
                .w(px(29.0))
                .h(px(3.0))
                .rounded_t(px(3.0))
                .bg(ACCENT)
                .pointer_events(nsh_core::PointerEvents::None)
                .translate_x(move || {
                    DefiniteLength::from(px(position.get().unwrap_or_default() - 14.5))
                })
                .transition_transform()
                .duration(duration_ms)
                .ease_bezier(0.18, 0.8, 0.25, 1.0)
        },
    )
}

fn install_chrome() {
    let window = desktop::current_window();
    let visible = computed(move || window.state().is_some_and(|s| s.visible));
    effect(move || {
        if visible.get() {
            drop(run_on_main_thread(crate::platform::windows::style_windows));
        }
    });
}

fn frameless() -> WindowAttributes {
    let mut attrs = WindowAttributes::default();
    attrs.frame = Some(WindowFrameStyle::None);
    attrs.shadow = Some(true);
    attrs.minimizable = Some(false);
    attrs.maximizable = Some(false);
    attrs
}

fn work_area() -> Option<Bounds<Points>> {
    let displays = desktop::displays();
    displays
        .iter()
        .find(|d| d.primary)
        .or(displays.first())
        .map(|d| d.visible_bounds)
}

fn panel_kind(panel: Panel) -> WindowKind {
    // Create a Windows tool window from the outset. Removing a normal window's
    // taskbar button after Show can briefly flash it on each invocation.
    match panel {
        Panel::Launcher | Panel::Clipboard => WindowKind::Panel,
        Panel::Settings => WindowKind::Dialog,
    }
}

fn panel_attributes(panel: Panel, browsing: bool) -> WindowAttributes {
    let passive = panel == Panel::Clipboard && browsing;
    let mut attrs = frameless();
    let (w, h) = if panel == Panel::Launcher {
        launcher_layout::dimensions(launcher_layout::MIN, launcher_layout::MIN)
    } else {
        (240.0, 240.0)
    };
    attrs.min_size = Some(Some(size(px(w), px(h))));
    attrs.activate = Some(panel == Panel::Clipboard && !passive);
    attrs.focusable = Some(!passive);
    attrs.level = Some(if passive {
        WindowLevel::Floating
    } else {
        WindowLevel::Normal
    });
    attrs
}

fn panel_window(shell: Shell, panel: Panel) -> impl IntoElement {
    let clipboard = panel == Panel::Clipboard;
    let preview = computed(move || shell.previewing(panel));
    let (cols, rows) = shell.grid_shape.get_untracked();
    let (launcher_width, launcher_height) = launcher_layout::dimensions(cols, rows);
    let (id, title, width, height) = if clipboard {
        ("clipboard", "剪贴板 - MT", 344.0, HEIGHT)
    } else {
        ("launcher", "启动面板 - MT", launcher_width, launcher_height)
    };
    let mut window = desktop::window()
        .id(id)
        .title(title)
        .kind(panel_kind(panel))
        .restore_bounds(false)
        .attributes(move || {
            let mut attrs = panel_attributes(panel, clipboard && shell.browsing.get().is_some());
            if preview.get() {
                attrs.activate = Some(false);
                attrs.focusable = Some(false);
                attrs.resizable = Some(false);
                attrs.level = Some(WindowLevel::Normal);
            } else if !clipboard && shell.external_drag.get() {
                attrs.level = Some(WindowLevel::Floating);
            }
            attrs
        })
        .default_size(size(px(width), px(height)));
    if let Some(area) = work_area() {
        let w = area.size.width.0;
        let h = area.size.height.0;
        let (width, height) = if clipboard {
            (width, height.min(h - 32.0).max(240.0))
        } else {
            launcher_layout::fit(width.min(w), height.min(h))
        };
        let x = (w - width) * 0.5;
        let origin = point(
            area.origin.x + px(x.clamp(0.0, (w - width).max(0.0)).round()),
            area.origin.y + px(((h - height) * 0.5).round()),
        );
        window = window
            .default_position(WindowPosition::At(origin))
            .default_size(size(px(width), px(height)));
    }
    window.on_close_press(|_| desktop::quit()).content(move || {
        install_chrome();
        let win = desktop::current_window();
        // NSH rebuilds the extended styles when focusability or level changes.
        // Restore our whole-window opacity after the new style commits.
        effect(move || {
            if clipboard {
                shell.browsing.get();
            } else {
                shell.external_drag.get();
            }
            if preview.get() || shell.visible(panel).get_untracked() {
                nsh_core::element::after_render(|| {
                    drop(run_on_main_thread(crate::platform::windows::style_windows));
                });
            }
        });
        if clipboard {
            win.on_focus_change(move |focused| {
                if focused {
                    shell.launcher_search.set(false);
                }
            });
        }
        shell
            .windows
            .update(|windows| windows[panel as usize] = Some(win.clone()));
        let entrance = nsh_core::element::motion().entering(reveal());
        let visible = shell.visible(panel);
        let initial = std::cell::Cell::new(true);
        effect(move || {
            let attached = preview.get();
            let showing = attached || (visible.get() && !shell.settings.get());
            // Hiding, instead of destroying, keeps the selection, edits,
            // fixed slots and scroll position in their original owners.
            // NSH accepts Hide before the first frame. Keep both owners
            // alive so clipboard capture and initial positioning still work.
            if initial.replace(false) && showing {
                return;
            }
            if attached {
                entrance.reset();
                win.show();
            } else if showing {
                drop(entrance.play(reveal()));
                if clipboard && shell.browsing.get_untracked().is_some() {
                    win.show();
                } else {
                    win.focus();
                }
            } else {
                win.hide();
            }
        });
        let content = if clipboard {
            clipboard::panel(shell).into_element()
        } else {
            launcher::panel(shell).into_element()
        };
        view()
            .flex_1()
            .bg(SURFACE)
            .text_color(INK)
            .font_family(FONT)
            .text_size(px(14.0))
            .child(
                view()
                    .flex_1()
                    .bind_motion(&entrance)
                    .pointer_events(move || {
                        if clipboard && preview.get() {
                            nsh_core::PointerEvents::BoxOnly
                        } else {
                            nsh_core::PointerEvents::Auto
                        }
                    })
                    .child(content),
            )
            .child(notice::overlay(shell, panel))
    })
}

impl Shell {
    /// Fit the window to this display without changing the catalog's grid.
    fn fit_launcher_window(self, cols: u16, rows: u16) {
        let Some((window, state)) = self
            .window(Panel::Launcher)
            .and_then(|window| untracked(|| window.state()).map(|state| (window, state)))
        else {
            return;
        };
        window.set_bounds(launcher_frame(state, cols, rows));
    }
}

fn launcher_frame(state: nsh_core::desktop::WindowState, cols: u16, rows: u16) -> WindowFrame {
    let area = displays::for_window(state).map(|d| d.visible_bounds);
    let mut frame = WindowFrame::default();
    let (mut w, mut h) = launcher_layout::dimensions(cols, rows);
    if let Some(bounds) = area {
        (w, h) = launcher_layout::fit(w.min(bounds.size.width.0), h.min(bounds.size.height.0));
        frame.x = Some(
            state
                .bounds
                .origin
                .x
                .min(bounds.right() - px(w + 8.0))
                .max(bounds.left()),
        );
        frame.y = Some(
            state
                .bounds
                .origin
                .y
                .min(bounds.bottom() - px(h + 8.0))
                .max(bounds.top()),
        );
    }
    frame.width = Some(px(w));
    frame.height = Some(px(h));
    frame
}
