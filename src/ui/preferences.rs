//! Shared settings window. Drafts outlive their individual page views.
use super::*;
use crate::gestures::{Config, Trigger, process_list};
use nsh_core::element::input;

mod appearance;
mod clipboard;
mod hotkey;
mod launch;
mod lock;
mod pickers;
mod preview;
pub(super) use preview::PanelPreview;
mod practice;
use pickers::{program_picker, target_picker};
mod rules;
mod save;
mod startup;
mod update;

pub(super) const FOOTER_HEIGHT: f32 = 60.0;
const WIDTH: f32 = 800.0;
const HEIGHT: f32 = 600.0;
const MIN_WIDTH: f32 = 560.0;
const MIN_HEIGHT: f32 = 440.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Page {
    General,
    Launcher,
    Clipboard,
    Gestures,
    Lock,
    About,
}

impl Page {
    fn title(self) -> &'static str {
        match self {
            Self::General => "常规",
            Self::Launcher => "启动面板",
            Self::Clipboard => "剪贴板",
            Self::Gestures => "鼠标手势",
            Self::Lock => "锁屏",
            Self::About => "关于 MT",
        }
    }
}

fn initial_size(area: Size<Points>) -> Size<Points> {
    let fit = |want: f32, available: Points| px(want.min((available.0 - 24.0).max(1.0)));
    size(fit(WIDTH, area.width), fit(HEIGHT, area.height))
}

#[cfg(test)]
#[test]
fn initial_settings_size_fits_the_work_area_in_logical_pixels() {
    let fit = |w, h| initial_size(size(px(w), px(h)));
    assert_eq!(fit(1920.0, 1032.0), size(px(800.0), px(600.0)));
    assert_eq!(fit(800.0, 560.0), size(px(776.0), px(536.0)));
    assert_eq!(fit(640.0, 480.0), size(px(616.0), px(456.0)));
}

pub(super) fn window(shell: Shell) -> impl IntoElement {
    // Determine this once per opening. Moving between displays must never
    // recreate the window or discard an in-progress settings draft.
    let screen = untracked(|| {
        [Panel::Launcher, Panel::Clipboard]
            .into_iter()
            .filter(|&p| shell.visible(p).get())
            .find_map(|p| displays::for_window(shell.window(p)?.state()?))
            .or_else(|| {
                let anchor = crate::platform::windows::mouse_anchor()?;
                desktop::displays()
                    .into_iter()
                    .find(|d| d.visible_bounds == anchor.area)
            })
    });
    let initial = screen
        .as_ref()
        .map(|d| d.visible_bounds)
        .or_else(work_area)
        .map_or(size(px(WIDTH), px(HEIGHT)), |area| initial_size(area.size));
    let mut attrs = frameless();
    attrs.resizable = Some(true);
    attrs.smooth_wheel = Some(true);
    attrs.min_size = Some(Some(size(
        initial.width.min(px(MIN_WIDTH)),
        initial.height.min(px(MIN_HEIGHT)),
    )));
    attrs.close_on_escape = Some(false);
    let mut settings = desktop::window();
    if let Some(screen) = screen {
        settings = settings.display(screen.id);
    }
    settings
        .id("settings")
        .title("设置 - MT")
        .kind(panel_kind(Panel::Settings))
        .attributes(attrs)
        .restore_bounds(false)
        .default_size(initial)
        .default_position(WindowPosition::Center)
        .on_open_change(move |event| {
            if event.open || !untracked(|| transferring(shell)) {
                shell.settings.set(event.open);
            }
        })
        .content(move || {
            install_chrome();
            let window = desktop::current_window();
            shell
                .windows
                .update(|windows| windows[Panel::Settings as usize] = Some(window));
            view()
                .flex_1()
                .child(when(shell.settings, move || content(shell)))
                .child(notice::overlay(shell, Panel::Settings))
        })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AfterSave {
    StayOpen,
    Close,
}

#[derive(Clone, Copy)]
struct Settings {
    shell: Shell,
    page: Signal<Page>,
    compact: Signal<bool>,
    appearance: appearance::Draft,
    startup: startup::Draft,
    submitted: Signal<Vec<&'static str>>,
    automatic: Signal<bool>,
    launch: launch::Draft,
    lock: lock::Draft,
    clips: clipboard::Draft,
    gestures: Draft,
    tab: Signal<i32>,
    rules: rules::Rules,
}

#[derive(Clone, Copy)]
struct TooltipTheme(bool);

fn setting_tip(value: impl Into<String>) -> nsh_base::TooltipElement {
    let dark = use_context::<TooltipTheme>().is_some_and(|t| t.0);
    let system = |c: AdaptiveColor| if dark { c.dark } else { c.light };
    nsh_base::tooltip()
        .placement(Placement::Bottom)
        .bg(system(SURFACE))
        .border_1()
        .border_color(system(LINE))
        .rounded(px(8.0))
        .px(px(8.0))
        .py(px(5.0))
        .shadow_sm()
        .max_w(px(320.0))
        .child(
            text(value.into())
                .text_size(px(13.0))
                .text_color(system(INK)),
        )
}

fn transferring(shell: Shell) -> bool {
    shell.saving_startup.get()
        || shell.clips.saving.get()
        || shell.launcher_data.transferring()
        || shell.gestures.saving.get()
        || shell.lock.saving.get()
        || shell.updates.saving.get()
        || shell.updates.installing.get()
}

fn drafts(shell: Shell) -> Settings {
    let gestures = Draft::new(shell.gestures.saved.get_untracked());
    // A helper can exit while settings are open. Do not let a stale draft
    // request elevation again when saving an unrelated preference.
    let authorized = computed(move || shell.gestures.saved.with(|c| c.admin));
    let previous = stored(authorized.get_untracked());
    effect(move || {
        let active = authorized.get();
        if previous.replace(active) && !active {
            gestures.config.update(|c| c.admin = false);
        }
    });
    let ui = Settings {
        shell,
        page: shell.settings_page,
        compact: signal(false),
        appearance: appearance::Draft::new(shell),
        startup: startup::Draft::new(shell),
        submitted: signal(Vec::new()),
        automatic: signal(shell.updates.automatic.get_untracked()),
        launch: launch::Draft::new(shell),
        lock: lock::Draft::new(shell),
        clips: clipboard::Draft::new(shell.clips.prefs.get_untracked()),
        gestures,
        tab: signal(0),
        rules: rules::Rules::new(gestures.config),
    };
    ui.clips.watch_save(shell, move |after| ui.finish(after));
    ui
}

#[cfg(test)]
fn with_preview(check: impl FnOnce(Settings)) {
    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    let (owner, ui) = nsh_core::element::create_root(|| {
        let shell = Shell::new(Ok(None));
        shell.settings.set(true);
        drafts(shell)
    });
    check(ui);
    owner.dispose();
}

fn content(shell: Shell) -> impl IntoElement {
    provide_context(TooltipTheme(
        crate::platform::windows::system_uses_dark_theme(),
    ));
    let ui = drafts(shell);
    ui.appearance.preview_theme(shell);
    ui.attach_panel();
    // A tray command can switch pages without pressing a sidebar button.
    // Release captured shortcuts on every exit, including window teardown.
    effect(move || {
        let page = ui.page.get();
        if page != Page::Launcher {
            ui.launch.recorder.cancel();
        }
        if page != Page::Lock {
            ui.lock.recorder.cancel();
        }
        if page != Page::Clipboard {
            ui.clips.recorder.cancel();
        }
        if page != Page::Gestures || !ui.rules.editing.get() {
            ui.rules.cancel_recording();
        }
        shell.recording_shortcut.set(
            ui.launch.recorder.active()
                || ui.lock.recorder.active()
                || ui.clips.recorder.active()
                || ui.rules.recording.get(),
        );
    });
    nsh_core::element::cleanup(move || shell.recording_shortcut.set(false));
    on_key_with(
        "escape",
        KeyOptions {
            when: nsh_core::keymap::When::Always,
            ..Default::default()
        },
        move |_| {
            if untracked(|| transferring(shell)) {
                return;
            }
            if ui.launch.recorder.cancel()
                || ui.lock.recorder.cancel()
                || ui.clips.cancel_action()
                || ui.rules.cancel_recording()
            {
                return;
            }
            if ui.rules.editing.get_untracked() {
                if ui.page.get_untracked() == Page::Gestures {
                    ui.rules.editing.set(false);
                } else {
                    ui.page.set(Page::Gestures);
                }
            } else {
                ui.close();
            }
        },
    );
    view()
        .flex_1()
        .flex_row()
        .bg(CHROME)
        .text_color(INK)
        .window_drag(true)
        .font_family(FONT)
        .text_size(px(14.0))
        .capture_keys(move || {
            if transferring(shell) {
                KeyCapture::All
            } else {
                KeyCapture::None
            }
        })
        .on_layout(move |bounds: &Bounds<Points>| ui.compact.set(bounds.size.width.0 < 720.0))
        .child(ui.sidebar())
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .child(ui.header())
                .child(
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .px(move || px(if ui.compact.get() { 16.0 } else { 24.0 }))
                        .window_drag(false)
                        .child(dynamic(move || match ui.page.get() {
                            Page::General => {
                                ui.appearance.general(ui.clips, ui.startup).into_element()
                            }
                            Page::Launcher => ui.launch.page(ui).into_element(),
                            Page::Clipboard => ui.clips.page(shell).into_element(),
                            Page::Gestures => {
                                ui.gestures.page(ui.tab, ui.rules, shell).into_element()
                            }
                            Page::Lock => ui.lock.page().into_element(),
                            Page::About => update::about(ui).into_element(),
                        })),
                )
                .child(dynamic(move || {
                    ui.partial_report().map(|message| {
                        text(message)
                            .px_4()
                            .py_2()
                            .text_color(INK)
                            .bg(TINT)
                            .text_size(px(13.0))
                    })
                }))
                .child(when(
                    move || ui.page.get() != Page::Gestures || !ui.rules.editing.get(),
                    move || ui.footer(),
                )),
        )
        .child(when(
            move || transferring(shell),
            move || transfer_overlay(shell),
        ))
}

fn transfer_overlay(shell: Shell) -> View {
    let target = element_ref();
    view()
        .absolute()
        .inset(px(0.0))
        .bg(INK.opacity(0.24))
        .window_drag(false)
        .element_ref(&target)
        .focusable(true)
        .on_layout(move |_: &Bounds<Points>| target.focus_in_place())
        .on_press(|_: &PressEvent| {})
        .on_context_menu(|_: &ContextMenuEvent| {})
        .items_center()
        .justify_center()
        .child(
            view()
                .px_4()
                .py_3()
                .bg(SURFACE)
                .rounded(px(8.0))
                .child(text(move || {
                    if shell.updates.installing.get() {
                        "正在准备重启…"
                    } else {
                        "正在处理配置…"
                    }
                })),
        )
}

impl Settings {
    fn close(self) {
        if !self.clips.pending() && !untracked(|| transferring(self.shell)) {
            self.shell.hide(Panel::Settings);
        }
    }

    fn sidebar(self) -> View {
        view()
            .w(move || px(if self.compact.get() { 60.0 } else { 168.0 }))
            .flex_shrink_0()
            .bg(SURFACE)
            .border_r_1()
            .border_color(LINE)
            .px_2()
            .pb_3()
            .gap_1()
            .child(
                view()
                    .h(px(60.0))
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .pl(move || px(if self.compact.get() { 8.0 } else { 12.0 }))
                    .child(appearance::logo(28.0))
                    .child(when(
                        move || !self.compact.get(),
                        || {
                            text("设置")
                                .text_size(px(17.0))
                                .font_weight(FontWeight::SEMIBOLD)
                        },
                    )),
            )
            .child(self.link(Page::General, icon!("settings")))
            .child(self.link(Page::Launcher, icon!("layout-grid")))
            .child(self.link(Page::Clipboard, icon!("clipboard")))
            .child(self.link(Page::Gestures, icon!("mouse-pointer-2")))
            .child(self.link(Page::Lock, icon!("monitor-off")))
            .child(view().flex_1())
            .child(self.link(Page::About, icon!("info")))
    }

    fn link(self, page: Page, glyph: &'static str) -> impl IntoElement {
        let selected = move || self.page.get() == page;
        let color = move || if selected() { ON_TINT } else { INK };
        button()
            .h(px(40.0))
            .flex_row()
            .items_center()
            .gap_3()
            .pl(px(13.0))
            .rounded(RADIUS)
            .selected(selected)
            .accessibility_label(Some(page.title().into()))
            .tooltip(
                setting_tip(page.title())
                    .disabled(move || !self.compact.get())
                    .placement(Placement::Right)
                    .offset(px(12.0)),
            )
            .bg(move || if selected() { TINT } else { SURFACE })
            .hover(|s| s.bg(move || if selected() { TINT } else { HOVER }))
            .focus_visible(|s| s.border_1().border_color(ACCENT))
            .on_press(move || {
                self.launch.recorder.cancel();
                self.lock.recorder.cancel();
                self.clips.cancel_action();
                self.clips.refresh(self.shell);
                self.page.set(page);
            })
            .child(
                svg(ImageSrc::svg_markup(glyph))
                    .size(px(18.0))
                    .text_color(color),
            )
            .child(when(
                move || !self.compact.get(),
                move || text(page.title()).text_color(color),
            ))
            .child(when(
                move || {
                    page == Page::About && self.shell.updates.has_update() && !self.compact.get()
                },
                || text("新版本").text_size(px(12.0)).text_color(ACCENT),
            ))
    }

    fn header(self) -> View {
        view()
            .h(px(60.0))
            .flex_shrink_0()
            .flex_row()
            .items_center()
            .gap_3()
            .pl(move || px(if self.compact.get() { 16.0 } else { 24.0 }))
            .pr_3()
            .child(
                text(move || self.page.get().title())
                    .flex_1()
                    .text_size(px(21.0))
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(when(
                move || self.page.get() == Page::Launcher,
                move || self.launch.enable(),
            ))
            .child(when(
                move || self.page.get() == Page::Clipboard,
                move || self.clips.enable(),
            ))
            .child(when(
                move || self.page.get() == Page::Gestures && !self.rules.editing.get(),
                move || self.gestures.enable(),
            ))
            .child(when(
                move || self.page.get() == Page::Lock,
                move || self.lock.enable(),
            ))
            .child(small_button("关闭", icon!("x"), move || self.close()))
    }

    fn footer(self) -> View {
        let busy =
            move || self.clips.pending() || self.shell.clips.busy.get() || transferring(self.shell);
        let error = computed(move || match self.page.get() {
            Page::General => self.appearance.error.get().to_string(),
            Page::Launcher => self.launch.error.get(),
            Page::Clipboard => self.clips.error.get(),
            Page::Lock => self
                .shell
                .lock
                .load_error
                .map(str::to_owned)
                .unwrap_or_else(|| self.lock.error.get()),
            Page::Gestures => {
                let error = self.gestures.error.get();
                if error.is_empty() {
                    self.shell.gestures.load_error.get().to_string()
                } else {
                    error.to_owned()
                }
            }
            Page::About => self.shell.updates.error.get().to_owned(),
        });
        view()
            .flex_row()
            .items_center()
            .flex_shrink_0()
            .h(px(FOOTER_HEIGHT))
            .px(move || px(if self.compact.get() { 16.0 } else { 24.0 }))
            .gap_2()
            .child(
                text(move || {
                    let message = error.get();
                    if !message.is_empty() {
                        message
                    } else if self.clips.pending() {
                        "正在保存…".into()
                    } else if self.rules.editing.get() {
                        "请先完成手势编辑".into()
                    } else if self.changed() {
                        "有未保存的更改".into()
                    } else {
                        String::new()
                    }
                })
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(13.0))
                .text_color(move || {
                    if error.get().is_empty() {
                        MUTED
                    } else {
                        DANGER
                    }
                }),
            )
            .child(footer_button(
                "取消",
                false,
                move || self.clips.pending(),
                move || self.close(),
            ))
            .child(footer_button(
                "应用",
                false,
                move || busy() || !self.changed(),
                move || self.save(AfterSave::StayOpen),
            ))
            .child(footer_button("保存", true, busy, move || {
                self.save(AfterSave::Close)
            }))
    }
}

fn footer_button(
    label: &'static str,
    primary: bool,
    busy: impl Fn() -> bool + Copy + 'static,
    press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .w(px(80.0))
        .flex_shrink_0()
        .h(px(36.0))
        .rounded(RADIUS)
        .items_center()
        .justify_center()
        .bg(if primary { ACCENT } else { SURFACE })
        .disabled(busy)
        .opacity(move || if busy() { 0.5_f32 } else { 1.0 })
        .hover(|s| s.opacity(0.85))
        .focus_visible(|s| s.border_1().border_color(INK))
        .on_press(press)
        .child(text(label).text_color(if primary { SURFACE } else { INK }))
}

fn scrolling(body: impl IntoElement) -> impl IntoElement {
    scroll()
        .flex_1()
        .min_h(px(0.0))
        .window_drag(false)
        .child(view().flex_shrink_0().pb_2().child(body))
}

fn tab_header<T: Copy + Eq + 'static, const N: usize>(
    name: &'static str,
    state: Signal<T>,
    pick: impl Fn(T) + Copy + 'static,
    options: [(&'static str, T); N],
) -> impl IntoElement {
    use nsh_core::geometry::Axis;

    let track = AdaptiveColor::new(LINE.light, SURFACE.dark);
    let indicator = AdaptiveColor::new(SURFACE.light, HOVER.dark);
    let hover = AdaptiveColor::new(CHROME.light, HOVER.dark).opacity(0.55);
    nsh_base::tabs()
        .orientation(Some(Axis::Horizontal))
        .accessibility_label(Some(name.into()))
        .flex_row()
        .flex_shrink_0()
        .h(px(36.0))
        .p(px(3.0))
        .gap(px(3.0))
        .rounded(RADIUS)
        .bg(track)
        .indicator_style(move |s| {
            s.top(px(3.0))
                .bottom(px(3.0))
                .rounded(RADIUS)
                .bg(indicator)
                .shadow_sm()
        })
        .children(options.map(|(label, value)| {
            let selected = move || state.get() == value;
            nsh_base::tab()
                .selected(selected)
                .flex_1()
                .items_center()
                .justify_center()
                .rounded(RADIUS)
                .text_color(MUTED)
                .selected_style(|s| s.text_color(ON_TINT).font_weight(FontWeight::SEMIBOLD))
                .hover(move |s| {
                    s.bg(move || {
                        if selected() {
                            AdaptiveColor::TRANSPARENT
                        } else {
                            hover
                        }
                    })
                })
                .focus_visible(|s| s.border_1().border_color(ACCENT))
                .on_press(move || pick(value))
                .child(text(label))
        }))
}

fn small_button(
    label: &'static str,
    icon: &'static str,
    press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .size(px(28.0))
        .rounded(RADIUS)
        .items_center()
        .justify_center()
        .hover(|s| s.bg(HOVER))
        .focus_visible(|s| s.border_1().border_color(ACCENT))
        .accessibility_label(Some(label.into()))
        .on_press(press)
        .child(
            svg(ImageSrc::svg_markup(icon))
                .size(px(16.0))
                .text_color(INK),
        )
}

#[derive(Clone, Copy)]
struct Draft {
    config: Signal<Config>,
    trigger: Signal<Trigger>,
    threshold: Signal<String>,
    timeout: Signal<String>,
    allowed: Signal<String>,
    excluded: Signal<String>,
    error: Signal<&'static str>,
}

impl Draft {
    fn changed(self, saved: Signal<Config>) -> bool {
        saved.with(|old| {
            self.config.with(|c| c != old)
                || self.trigger.get() != old.trigger
                || self.threshold.get() != old.threshold.to_string()
                || self.timeout.get() != old.timeout_ms.to_string()
                || self.allowed.get() != old.allowed.join(", ")
                || self.excluded.get() != old.excluded.join(", ")
        })
    }

    fn new(saved: Config) -> Self {
        let draft = Self {
            threshold: signal(saved.threshold.to_string()),
            timeout: signal(saved.timeout_ms.to_string()),
            trigger: signal(saved.trigger),
            allowed: signal(saved.allowed.join(", ")),
            excluded: signal(saved.excluded.join(", ")),
            config: signal(saved),
            error: signal(""),
        };
        // Keep the rule editor and practice area in sync with valid, unsaved
        // scope edits. The raw strings are validated again on Save.
        effect(move || {
            let allowed = process_list(&draft.allowed.get());
            let excluded = process_list(&draft.excluded.get());
            let trigger = draft.trigger.get();
            draft.config.update(|config| {
                if let Ok(names) = allowed {
                    config.allowed = names;
                }
                if let Ok(names) = excluded {
                    config.excluded = names;
                }
                config.trigger = trigger;
            });
        });
        draft
    }

    fn reset(self, saved: Config) {
        batch(|| {
            self.threshold.set(saved.threshold.to_string());
            self.timeout.set(saved.timeout_ms.to_string());
            self.allowed.set(saved.allowed.join(", "));
            self.excluded.set(saved.excluded.join(", "));
            self.trigger.set(saved.trigger);
            self.config.set(saved);
        });
    }

    fn checked(self, tab: Signal<i32>) -> Option<Config> {
        let result = (|| {
            let mut config = self.config.get_untracked();
            config.trigger = self.trigger.get_untracked();
            config.threshold = self
                .threshold
                .get_untracked()
                .trim()
                .parse()
                .unwrap_or_default();
            config.timeout_ms = self
                .timeout
                .get_untracked()
                .trim()
                .parse()
                .unwrap_or(u32::MAX);
            let parse =
                |s: Signal<String>| process_list(&s.get_untracked()).inspect_err(|_| tab.set(2));
            config.allowed = parse(self.allowed)?;
            config.excluded = parse(self.excluded)?;
            if let Err(message) = config.validate() {
                tab.set(if config.rules.is_empty() { 0 } else { 1 });
                return Err(message);
            }
            Ok(config)
        })();
        match result {
            Ok(config) => Some(config),
            Err(message) => {
                self.error.set(message);
                None
            }
        }
    }

    fn enable(self) -> View {
        const LABEL: &str = "启用鼠标手势";
        let control = toggle(
            self.config,
            LABEL,
            |c| c.enabled,
            |c, on| {
                c.enabled = on;
                if !on {
                    c.admin = false;
                }
            },
        );
        module_switch(LABEL, control)
    }

    fn page(self, tab: Signal<i32>, rules: rules::Rules, shell: Shell) -> impl IntoElement {
        let status = computed(move || {
            let saved = shell.gestures.saved.with(|c| c.enabled);
            let enabled = self.config.with(|c| c.enabled);
            match (saved, enabled) {
                (false, false) => "",
                (false, true) => "应用或保存后启用鼠标手势",
                (true, false) => "应用或保存后关闭鼠标手势",
                (true, true) => "关闭设置后恢复鼠标手势",
            }
        });
        view()
            .flex_1()
            .gap_3()
            .child(when(
                move || !rules.editing.get(),
                move || {
                    tab_header(
                        "鼠标手势设置",
                        tab,
                        move |i| tab.set(i),
                        [
                            ("手势规则", 0),
                            ("触发与反馈", 1),
                            ("生效范围", 2),
                            ("试画", 3),
                        ],
                    )
                },
            ))
            .child(when(
                move || !rules.editing.get() && !status.get().is_empty(),
                move || {
                    text(move || status.get())
                        .text_size(px(13.0))
                        .text_color(MUTED)
                },
            ))
            .child(dynamic(move || match tab.get() {
                0 => rules.list().into_element(),
                1 => scrolling(self.feedback()).into_element(),
                2 => scrolling(self.scope()).into_element(),
                _ => practice::pad(self.config).into_element(),
            }))
    }

    fn feedback(self) -> impl IntoElement {
        let config = self.config;
        view()
            .flex_shrink_0()
            .gap_3()
            .child(text("触发键").text_color(MUTED).text_size(px(13.0)))
            .child(select_choice(
                move || self.trigger.get(),
                move |trigger| {
                    self.trigger.set(trigger);
                    self.error.set("");
                    if trigger != Trigger::Right {
                        config.update(|c| c.admin = false);
                    }
                },
                [
                    ("右键", Trigger::Right),
                    ("中键", Trigger::Middle),
                    ("侧键 M4", Trigger::X1),
                    ("侧键 M5", Trigger::X2),
                ],
            ))
            .child(
                view()
                    .bg(SURFACE)
                    .rounded(RADIUS)
                    .px_3()
                    .child(setting(
                        "方向分段阈值",
                        self.number(self.threshold, "像素", true),
                    ))
                    .child(setting(
                        "停顿取消（0 为关闭）",
                        self.number(self.timeout, "毫秒", false),
                    ))
                    .child(setting(
                        "按屏幕缩放调整距离",
                        toggle(
                            config,
                            "按屏幕缩放调整距离",
                            |c| c.dpi_aware,
                            |c, v| c.dpi_aware = v,
                        ),
                    ))
                    .child(setting(
                        "严格识别删除、关闭和打开目标",
                        toggle(
                            config,
                            "严格识别敏感动作",
                            |c| c.strict,
                            |c, v| c.strict = v,
                        ),
                    )),
            )
            .child(
                view()
                    .bg(SURFACE)
                    .rounded(RADIUS)
                    .px_3()
                    .child(setting(
                        "显示轨迹",
                        toggle(config, "显示轨迹", |c| c.trail, |c, v| c.trail = v),
                    ))
                    .child(setting(
                        "显示动作名称",
                        toggle(
                            config,
                            "显示动作名称",
                            |c| c.show_name,
                            |c, v| c.show_name = v,
                        ),
                    )),
            )
            .child(
                text("按住 Ctrl、Alt、Shift 或 Win 再按触发键，可临时跳过手势。")
                    .text_color(MUTED)
                    .text_size(px(13.0)),
            )
    }

    fn number(
        self,
        value: Signal<String>,
        unit: &'static str,
        threshold: bool,
    ) -> impl IntoElement {
        view()
            .flex_row()
            .items_center()
            .gap_2()
            .child(
                input()
                    .w(px(86.0))
                    .h(px(32.0))
                    .px_2()
                    .bg(CHROME)
                    .text_color(INK)
                    .rounded(RADIUS)
                    .border_1()
                    .border_color(LINE)
                    .focus(|s| s.border_color(ACCENT))
                    .max_length(5)
                    .value(value)
                    .on_change(move |s: &str| {
                        value.set(s.to_owned());
                        self.error.set("");
                        if let Ok(n) = s.trim().parse::<u32>() {
                            if threshold && (5..=200).contains(&n) {
                                self.config.update(|c| c.threshold = n);
                            } else if !threshold && (n == 0 || (200..=10000).contains(&n)) {
                                self.config.update(|c| c.timeout_ms = n);
                            }
                        }
                    }),
            )
            .child(text(unit).text_color(MUTED).text_size(px(13.0)))
    }

    fn scope(self) -> impl IntoElement {
        let field = move |label: &'static str, state: Signal<String>| {
            view()
                .gap_2()
                .child(text(label))
                .child(pickers::list_picker(state, self.error))
        };
        view()
            .flex_shrink_0()
            .gap_4()
            .child(view().bg(SURFACE).rounded(RADIUS).px_3().child(setting(
                "全屏程序中禁用",
                toggle(
                    self.config,
                    "全屏程序中禁用",
                    |c| c.suppress_fullscreen,
                    |c, v| c.suppress_fullscreen = v,
                ),
            )))
            .child(when(
                move || self.trigger.get() == Trigger::Right,
                move || self.admin_option(),
            ))
            .child(field("排除的程序", self.excluded))
            .child(field("仅在以下程序中启用（留空则不限）", self.allowed))
            .child(
                text("多个文件名用逗号分隔。排除名单优先。")
                    .text_size(px(13.0))
                    .text_color(MUTED),
            )
    }

    fn admin_option(self) -> View {
        const LABEL: &str = "本次允许操作管理员窗口";
        let control = dynamic(move || {
            if self.config.with(|c| c.enabled) {
                toggle(self.config, LABEL, |c| c.admin, |c, v| c.admin = v).into_element()
            } else {
                text("请先启用鼠标手势")
                    .text_size(px(13.0))
                    .text_color(MUTED)
                    .into_element()
            }
        });
        view()
            .gap_2()
            .child(view().bg(SURFACE).rounded(RADIUS).px_3().child(setting(LABEL, control)))
            .child(
                text("应用或保存时需确认 UAC。仅对前台管理员窗口开放部分内置动作，不含自定义快捷键和打开目标。")
                    .text_color(MUTED)
                    .text_size(px(13.0)),
            )
    }
}

fn process_field(
    label: &'static str,
    state: Signal<String>,
    clear_error: impl Fn() + 'static,
) -> View {
    view().gap_2().child(text(label)).child(
        input()
            .label(label)
            .h(px(36.0))
            .px_3()
            .rounded(RADIUS)
            .bg(SURFACE)
            .border_1()
            .border_color(LINE)
            .focus(|s| s.border_color(ACCENT))
            .text_color(INK)
            .placeholder("例如 game.exe, player.exe")
            .value(state)
            .on_change(move |s: &str| {
                state.set(s.to_owned());
                clear_error();
            }),
    )
}

fn setting(label: &'static str, control: impl IntoElement) -> View {
    view()
        .h(px(50.0))
        .flex_row()
        .items_center()
        .justify_between()
        .child(text(label))
        .child(control)
}

fn module_enable<T: Clone + 'static>(
    config: Signal<T>,
    label: &'static str,
    field: fn(&T) -> bool,
    set: fn(&mut T, bool),
) -> View {
    module_switch(label, toggle(config, label, field, set))
}

fn module_switch(label: &'static str, control: nsh_base::SwitchElement) -> View {
    view()
        .flex_row()
        .items_center()
        .gap_2()
        .window_drag(false)
        .child(text(label).text_color(MUTED).text_size(px(13.0)))
        .child(control)
}

fn toggle<T: Clone + 'static>(
    config: Signal<T>,
    label: &'static str,
    field: fn(&T) -> bool,
    set: fn(&mut T, bool),
) -> nsh_base::SwitchElement {
    switch_control(
        label,
        move || config.with(field),
        move |on| config.update(|c| set(c, on)),
    )
}

fn choices<T: Copy + Eq + 'static, const N: usize>(
    state: Signal<T>,
    items: [(&'static str, T); N],
) -> impl IntoElement {
    select_choice(move || state.get(), move |v| state.set(v), items)
}

fn select_choice<T: Copy + Eq + 'static, const N: usize>(
    current: impl Fn() -> T + Copy + 'static,
    select: impl Fn(T) + Copy + 'static,
    items: [(&'static str, T); N],
) -> impl IntoElement {
    view()
        .flex_row()
        .h(px(38.0))
        .gap_1()
        .p_1()
        .rounded(RADIUS)
        .bg(SURFACE)
        .children(items.map(|(label, value)| {
            let selected = move || current() == value;
            button()
                .flex_1()
                .items_center()
                .justify_center()
                .rounded(RADIUS)
                .cursor_pointer()
                .selected(selected)
                .transition_colors()
                .duration(|| motion(160).as_millis() as f32)
                .bg(move || if selected() { TINT } else { SURFACE })
                .hover(|s| s.bg(HOVER))
                .focus_visible(|s| s.border_1().border_color(ACCENT))
                .on_press(move || select(value))
                .child(text(label).text_color(move || if selected() { ACCENT } else { INK }))
        }))
}
