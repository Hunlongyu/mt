use super::super::launcher::{HoverEffect, TabAnimation, TabMotion, TabSpeed};
use super::*;
use base64::prelude::*;
use nsh_base::{SliderValue, slider};
use std::sync::OnceLock;

#[derive(Clone, Copy)]
pub(super) struct Draft {
    theme: Signal<Appearance>,
    pub(super) grid: Signal<(u16, u16)>,
    applied_grid: Signal<(u16, u16)>,
    pub(super) hover: Signal<HoverEffect>,
    pub(super) tab_animation: Signal<TabAnimation>,
    pub(super) tab_speed: Signal<TabSpeed>,
    pub(super) alpha: Signal<String>,
    pub(super) error: Signal<&'static str>,
}

impl Draft {
    pub(super) fn new(shell: Shell) -> Self {
        let theme = signal(shell.appearance.get_untracked());
        let initial_grid = shell.grid_shape.get_untracked();
        Self {
            theme,
            grid: signal(initial_grid),
            applied_grid: signal(initial_grid),
            hover: signal(shell.hover_effect.get_untracked()),
            tab_animation: signal(shell.launcher_data.tab_animation.get_untracked()),
            tab_speed: signal(shell.launcher_data.tab_speed.get_untracked()),
            alpha: signal(shell.launcher_opacity.get_untracked().to_string()),
            error: signal(""),
        }
    }

    pub(super) fn preview_theme(self, shell: Shell) {
        effect(move || set_color_scheme(self.theme.get()));
        // Cancel restores the most recently applied theme, even after several applies.
        nsh_core::element::cleanup(move || set_color_scheme(shell.appearance.get_untracked()));
    }

    pub(super) fn changed(self, shell: Shell) -> bool {
        self.theme.get() != shell.appearance.get()
            || self.grid.get() != self.applied_grid.get()
            || self.hover.get() != shell.hover_effect.get()
            || self.tab_animation.get() != shell.launcher_data.tab_animation.get()
            || self.tab_speed.get() != shell.launcher_data.tab_speed.get()
            || self.alpha.get() != shell.launcher_opacity.get().to_string()
    }

    pub(super) fn opacity(self, clips: clipboard::Draft) -> Option<u8> {
        let parse = |value: Signal<String>, min| {
            value
                .get_untracked()
                .trim()
                .parse::<u8>()
                .ok()
                .filter(|n| (min..=100).contains(n))
        };
        let alpha = parse(self.alpha, 30);
        if alpha.is_none() {
            self.error.set("启动面板不透明度应为 30% 至 100%");
        } else if parse(clips.opacity, 50).is_none() {
            self.error.set("剪贴板不透明度应为 50% 至 100%");
            return None;
        } else {
            self.error.set("");
        }
        alpha
    }

    pub(super) fn change(
        self,
        opacity: u8,
        activation: crate::ui::activation::Activation,
        favicons: bool,
    ) -> launcher::SettingsChange {
        let grid = self.grid.get_untracked();
        launcher::SettingsChange {
            theme: self.theme.get_untracked(),
            hover: self.hover.get_untracked(),
            tab_animation: self.tab_animation.get_untracked(),
            tab_speed: self.tab_speed.get_untracked(),
            grid: (grid != self.applied_grid.get_untracked()).then_some(grid),
            opacity,
            activation,
            favicons,
        }
    }

    pub(super) fn applied(self, opacity: u8) {
        self.alpha.set(opacity.to_string());
        self.applied_grid.set(self.grid.get_untracked());
    }

    pub(super) fn general(
        self,
        clips: clipboard::Draft,
        startup: startup::Draft,
    ) -> impl IntoElement {
        scrolling(
            view()
                .gap_4()
                .child(section(
                    "主题",
                    view()
                        .flex_row()
                        .gap_3()
                        .child(theme_option(self.theme, Appearance::System, "跟随系统"))
                        .child(theme_option(self.theme, Appearance::Light, "浅色"))
                        .child(theme_option(self.theme, Appearance::Dark, "深色")),
                ))
                .child(section(
                    "面板不透明度",
                    group()
                        .child(self.slider("启动面板", self.alpha, 30.0))
                        .child(separator())
                        .child(self.slider("剪贴板与预览", clips.opacity, 50.0)),
                ))
                .child(section("启动与运行", startup.control())),
        )
    }

    fn slider(self, label: &'static str, value: Signal<String>, min: f64) -> View {
        let change = move |s: String| {
            value.set(s);
            self.error.set("");
        };
        number_slider(label, value, min, 100.0, "%", change)
    }

    pub(super) fn launcher(self, shell: Shell) -> impl IntoElement {
        let inline = computed(move || !shell.previewing(Panel::Launcher));
        let preview = TabMotion::new();
        let replay = move || {
            if inline.get_untracked() {
                preview.play(
                    (0, 0),
                    self.tab_animation.get_untracked(),
                    self.tab_speed.get_untracked(),
                    148.0,
                );
            }
        };
        let animation = pickers::options(
            self.tab_animation,
            "分类切换动画",
            &[
                (TabAnimation::Push, "整页推移"),
                (TabAnimation::SharedAxis, "共享轴滑移"),
                (TabAnimation::Cover, "覆盖滑入"),
                (TabAnimation::Fade, "淡出淡入"),
                (TabAnimation::Indicator, "仅指示线"),
                (TabAnimation::None, "无动画"),
            ],
            replay,
        );
        let off = move || self.tab_animation.get() == TabAnimation::None;
        let speed = pickers::options(
            self.tab_speed,
            "动画速度",
            &[
                (TabSpeed::Half, "0.5×"),
                (TabSpeed::ThreeQuarters, "0.75×"),
                (TabSpeed::Normal, "1×"),
            ],
            replay,
        )
        .disabled(off);
        scrolling(
            view()
                .gap_4()
                .child(section(
                    "分类布局",
                    group()
                        .child(setting("列数", grid_count(self.grid, true)))
                        .child(separator())
                        .child(setting("行数", grid_count(self.grid, false)))
                        .child(separator())
                        .child(setting(
                            "分类切换动画",
                            view().w(px(148.0)).child(animation),
                        ))
                        .child(separator())
                        .child(setting(
                            "动画速度",
                            view()
                                .w(px(148.0))
                                .opacity(move || if off() { 0.5_f32 } else { 1.0 })
                                .child(speed),
                        ))
                        .child(separator())
                        .child(
                            view()
                                .flex_row()
                                .py_3()
                                .items_center()
                                .justify_between()
                                .child(
                                    view()
                                        .gap_1()
                                        .child(
                                            text(move || {
                                                let (x, y) = self.grid.get();
                                                format!("每个分类 {} 个位置", x * y)
                                            })
                                            .font_weight(FontWeight::SEMIBOLD),
                                        )
                                        .child(
                                            text("缩小网格时，放不下的项目会移到其他分类。")
                                                .text_size(px(12.0))
                                                .text_color(MUTED),
                                        ),
                                )
                                .child(when(inline, move || {
                                    dynamic(move || {
                                        let shape = self.grid.get();
                                        preview
                                            .viewport(move |_| grid_preview(shape))
                                            .w(px(148.0))
                                            .h(px(100.0))
                                    })
                                })),
                        ),
                ))
                .child(section(
                    "图标悬浮效果",
                    choices(
                        self.hover,
                        [
                            ("粒子", HoverEffect::Particles),
                            ("柔和底色", HoverEffect::Fill),
                        ],
                    ),
                )),
        )
    }
}

#[cfg(test)]
#[test]
fn tab_animation_is_a_draft_until_applied_and_cancel_keeps_the_last_apply() {
    with_preview(|ui| {
        let applied = ui.shell.launcher_data.tab_animation;
        assert_eq!(applied.get(), TabAnimation::Push);
        let speed = ui.shell.launcher_data.tab_speed;
        assert_eq!(speed.get(), TabSpeed::Half);
        ui.appearance.tab_speed.set(TabSpeed::Normal);
        assert!(ui.changed());
        assert_eq!(speed.get(), TabSpeed::Half);
        ui.appearance.tab_animation.set(TabAnimation::Indicator);
        assert!(ui.changed());
        assert_eq!(applied.get(), TabAnimation::Push);
        ui.save(AfterSave::StayOpen);
        assert_eq!(applied.get(), TabAnimation::Indicator);
        assert!(!ui.changed());
        assert_eq!(speed.get(), TabSpeed::Normal);
        ui.appearance.tab_speed.set(TabSpeed::Half);
        ui.appearance.tab_animation.set(TabAnimation::None);
        ui.close();
        assert_eq!(applied.get(), TabAnimation::Indicator);
        assert_eq!(speed.get(), TabSpeed::Normal);
    });
}

#[cfg(test)]
#[test]
fn apply_rebases_the_grid_and_cancel_only_discards_later_edits() {
    with_preview(|ui| {
        ui.page.set(Page::Launcher);
        assert!(!ui.changed());
        let original = ui.appearance.grid.get();
        ui.appearance.grid.set((5, 7));
        ui.appearance.hover.set(HoverEffect::Fill);
        assert!(ui.changed());
        ui.save(AfterSave::StayOpen);
        assert!(ui.shell.settings.get() && ui.page.get() == Page::Launcher);
        assert_eq!(ui.shell.grid_shape.get(), (5, 7));
        assert_eq!(ui.shell.hover_effect.get(), HoverEffect::Fill);
        assert!(!ui.changed());
        ui.appearance.grid.set(original);
        assert!(ui.changed());
        ui.save(AfterSave::StayOpen);
        assert_eq!(ui.shell.grid_shape.get(), original);
        assert!(!ui.changed());
        ui.appearance.hover.set(HoverEffect::Particles);
        ui.close();
        assert!(!ui.shell.settings.get());
        assert_eq!(ui.shell.hover_effect.get(), HoverEffect::Fill);
    });
}

#[cfg(test)]
#[test]
fn invalid_apply_does_not_commit_other_pages_and_save_still_closes() {
    with_preview(|ui| {
        ui.appearance.hover.set(HoverEffect::Fill);
        ui.clips.opacity.set("1".to_owned());
        ui.save(AfterSave::StayOpen);
        assert!(ui.shell.settings.get() && ui.changed());
        assert!(!ui.appearance.error.get().is_empty());
        assert_eq!(ui.shell.hover_effect.get(), HoverEffect::Particles);
        ui.clips.opacity.set("83".to_owned());
        ui.save(AfterSave::StayOpen);
        assert_eq!(ui.shell.clips.prefs.get().opacity, 83);
        assert_eq!(ui.shell.hover_effect.get(), HoverEffect::Fill);
        assert!(ui.shell.settings.get() && !ui.changed());
        ui.clips.opacity.set("76".to_owned());
        ui.save(AfterSave::Close);
        assert_eq!(ui.shell.clips.prefs.get().opacity, 76);
        assert!(!ui.shell.settings.get());
    });
}

fn grid_preview((cols, rows): (u16, u16)) -> View {
    let cell = (96.0 / f32::from(rows.max(cols))).min(16.0);
    view()
        .w(px(148.0))
        .h(px(100.0))
        .items_center()
        .justify_center()
        .children((0..rows).map(move |_| {
            view().flex_row().children((0..cols).map(move |_| {
                view().size(px(cell)).p(px(cell * 0.11)).child(
                    view()
                        .flex_1()
                        .rounded(px((cell * 0.16).min(2.5)))
                        .bg(ACCENT.opacity(0.68)),
                )
            }))
        }))
}

pub(super) fn number_slider(
    label: &'static str,
    value: Signal<String>,
    min: f64,
    max: f64,
    unit: &'static str,
    change: impl Fn(String) + Copy + 'static,
) -> View {
    setting(
        label,
        view()
            .flex_row()
            .items_center()
            .gap_2()
            .child(
                slider()
                    .min(min)
                    .max(max)
                    .step(1.0)
                    .accessibility_label(Some(label.into()))
                    .value(move || {
                        Some(SliderValue::Single(
                            value
                                .get()
                                .trim()
                                .parse::<u16>()
                                .map_or(min, f64::from)
                                .clamp(min, max),
                        ))
                    })
                    .track_style(|s| s.w(px(196.0)).h(px(30.0)).px_3().justify_center())
                    .indicator_style(|s| s.h(px(4.0)).rounded_full().bg(LINE))
                    .range_style(|s| s.rounded_full().bg(ACCENT))
                    .thumb_style(|s| {
                        s.size(px(16.0))
                            .rounded_full()
                            .border_2()
                            .border_color(ACCENT)
                            .bg(SURFACE)
                    })
                    .on_change(move |v: &SliderValue| change((v.end() as u8).to_string())),
            )
            .child(
                input()
                    .label(label)
                    .w(px(51.0))
                    .h(px(32.0))
                    .px_2()
                    .bg(CHROME)
                    .border_1()
                    .border_color(LINE)
                    .focus(|s| s.border_color(ACCENT))
                    .rounded(RADIUS)
                    .value(value)
                    .max_length(3)
                    .on_change(move |s: &str| change(s.to_owned())),
            )
            .child(text(unit).text_color(MUTED)),
    )
}

pub(super) fn section(title: &'static str, body: impl IntoElement) -> View {
    view()
        .gap_2()
        .child(text(title).font_weight(FontWeight::SEMIBOLD))
        .child(body)
}

pub(super) fn group() -> View {
    view().rounded(RADIUS).bg(SURFACE).px_4()
}
pub(super) fn separator() -> View {
    view().h(px(1.0)).bg(LINE)
}

fn theme_option(
    state: Signal<Appearance>,
    mode: Appearance,
    label: &'static str,
) -> impl IntoElement {
    let selected = move || state.get() == mode;
    button()
        .flex_1()
        .rounded(RADIUS)
        .bg(SURFACE)
        .border_2()
        .border_color(move || if selected() { ACCENT } else { SURFACE })
        .p_2()
        .gap_2()
        .selected(selected)
        .cursor_pointer()
        .focus_visible(|s| s.border_color(INK))
        .hover(|s| s.bg(HOVER))
        .on_press(move || state.set(mode))
        .child(
            view()
                .flex_row()
                .rounded(RADIUS)
                .overflow_hidden()
                .h(px(88.0))
                .child(thumbnail(mode == Appearance::Dark, true))
                .child(thumbnail(mode != Appearance::Light, false)),
        )
        .child(
            view()
                .flex_row()
                .px_1()
                .gap_1()
                .items_center()
                .justify_between()
                .child(
                    text(label)
                        .text_size(px(13.0))
                        .text_color(move || if selected() { ON_TINT } else { INK }),
                )
                .child(
                    svg(ImageSrc::svg_markup(icon!("check")))
                        .size(px(16.0))
                        .text_color(ACCENT)
                        .opacity(move || if selected() { 1.0_f32 } else { 0.0 }),
                ),
        )
}

// Each half uses the same tokens as the panel it previews. The system
// thumbnail shows both appearances, independently of the active theme.
fn thumbnail(dark: bool, left: bool) -> View {
    let palette = |color: AdaptiveColor| if dark { color.dark } else { color.light };
    let frame = view().flex_1().bg(palette(TINT)).py_3();
    let window = view().flex_1().bg(palette(SURFACE)).py_2().gap_1();
    if left {
        frame.pl_3().child(
            window
                .pl_2()
                .rounded_l(RADIUS)
                .child(
                    view()
                        .flex_row()
                        .gap_1()
                        .child(view().size(px(6.0)).rounded_full().bg(palette(ACCENT)))
                        .child(view().size(px(6.0)).rounded_full().bg(palette(LINE))),
                )
                .child(
                    view()
                        .mt_1()
                        .h(px(8.0))
                        .rounded_l(px(2.0))
                        .bg(palette(ACCENT)),
                )
                .child(view().h(px(8.0)).rounded_l(px(2.0)).bg(palette(LINE)))
                .child(view().h(px(8.0)).rounded_l(px(2.0)).bg(palette(LINE))),
        )
    } else {
        frame.pr_3().child(
            window
                .pr_2()
                .rounded_r(RADIUS)
                .child(view().h(px(6.0)))
                .child(
                    view()
                        .mt_1()
                        .h(px(8.0))
                        .rounded_r(px(2.0))
                        .bg(palette(ACCENT)),
                )
                .child(view().h(px(8.0)).rounded_r(px(2.0)).bg(palette(LINE)))
                .child(
                    view()
                        .mr_3()
                        .h(px(8.0))
                        .rounded_r(px(2.0))
                        .bg(palette(LINE)),
                ),
        )
    }
}

const SETTINGS_LOGO: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/settings-logo.png"));

pub(super) fn logo(side: f32) -> impl IntoElement {
    static SOURCE: OnceLock<ImageSrc> = OnceLock::new();
    let source = SOURCE.get_or_init(|| {
        format!(
            "data:image/png;base64,{}",
            BASE64_STANDARD.encode(SETTINGS_LOGO)
        )
        .into()
    });
    image(source.clone()).size(px(side))
}

#[cfg(test)]
#[test]
fn settings_logo_decodes_as_a_transparent_256px_icon() {
    let logo = ::image::load_from_memory_with_format(SETTINGS_LOGO, ::image::ImageFormat::Png)
        .expect("设置图标必须是有效的 PNG");
    assert_eq!((logo.width(), logo.height()), (256, 256));
    assert!(logo.color().has_alpha());
}

pub(super) fn identity() -> impl IntoElement {
    group()
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_3()
                .py_4()
                .child(logo(48.0))
                .child(
                    view()
                        .gap_1()
                        .child(
                            text("MT")
                                .text_size(px(18.0))
                                .font_weight(FontWeight::SEMIBOLD),
                        )
                        .child(text(concat!("版本 ", env!("CARGO_PKG_VERSION"))).text_color(MUTED)),
                ),
        )
        .child(separator())
        .child(setting("开源许可", text("MIT").text_color(MUTED)))
}

fn grid_count(grid: Signal<(u16, u16)>, columns: bool) -> impl IntoElement {
    let count = move || {
        let (cols, rows) = grid.get();
        if columns { cols } else { rows }
    };
    let step = move |delta: i16, label: &'static str, glyph: &'static str| {
        let next = move || {
            count()
                .saturating_add_signed(delta)
                .clamp(launcher_layout::MIN, launcher_layout::MAX)
        };
        button()
            .w(px(36.0))
            .items_center()
            .justify_center()
            .accessibility_label(Some(label.into()))
            .disabled(move || count() == next())
            .rounded(RADIUS)
            .hover(|s| s.bg(HOVER))
            .focus_visible(|s| s.border_1().border_color(ACCENT))
            .on_press(move || {
                let (cols, rows) = grid.get_untracked();
                if columns {
                    grid.set((next(), rows))
                } else {
                    grid.set((cols, next()))
                }
            })
            .child(
                svg(ImageSrc::svg_markup(glyph))
                    .size(px(16.0))
                    .text_color(INK),
            )
    };
    view()
        .flex_row()
        .w(px(148.0))
        .h(px(36.0))
        .p_1()
        .rounded(RADIUS)
        .bg(CHROME)
        .child(step(
            -1,
            if columns {
                "减少一列"
            } else {
                "减少一行"
            },
            icon!("chevron-left"),
        ))
        .child(
            view()
                .flex_1()
                .justify_center()
                .items_center()
                .child(text(move || count().to_string())),
        )
        .child(step(
            1,
            if columns {
                "增加一列"
            } else {
                "增加一行"
            },
            icon!("chevron-right"),
        ))
}
