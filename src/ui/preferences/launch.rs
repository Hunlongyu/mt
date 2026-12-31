use super::*;
use crate::ui::activation::Activation;
use appearance::{group, section, separator};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    General,
    Layout,
    Edges,
    Rules,
}

#[derive(Clone, Copy)]
pub(super) struct Draft {
    pub(super) config: Signal<Activation>,
    pub(super) error: Signal<String>,
    pub(super) recorder: hotkey::Recorder,
    tab: Signal<Tab>,
    pub(super) favicons: Signal<bool>,
    allowed: Signal<String>,
    excluded: Signal<String>,
}

impl Draft {
    pub(super) fn new(shell: Shell) -> Self {
        let saved = shell.launcher_data.activation.get_untracked();
        let error = signal(String::new());
        Self {
            allowed: signal(saved.allowlist.join(", ")),
            excluded: signal(saved.blocklist.join(", ")),
            config: signal(saved),
            favicons: signal(shell.launcher_data.favicons.get_untracked()),
            recorder: hotkey::Recorder::new(error),
            error,
            tab: signal(Tab::General),
        }
    }

    pub(super) fn changed(self, shell: Shell) -> bool {
        self.favicons.get() != shell.launcher_data.favicons.get()
            || shell.launcher_data.activation.with(|saved| {
                self.config.with(|draft| draft != saved)
                    || self.allowed.get() != saved.allowlist.join(", ")
                    || self.excluded.get() != saved.blocklist.join(", ")
            })
    }

    pub(super) fn checked(self, clips: clipboard::Draft) -> Option<Activation> {
        let result = validate(
            self.config.get_untracked(),
            &self.allowed.get_untracked(),
            &self.excluded.get_untracked(),
            &clips.values(),
        );
        match result {
            Ok(config) => {
                self.error.set(String::new());
                Some(config)
            }
            Err((tab, message)) => {
                self.tab.set(tab);
                self.error.set(message);
                None
            }
        }
    }

    pub(super) fn applied(self, config: Activation) {
        self.allowed.set(config.allowlist.join(", "));
        self.excluded.set(config.blocklist.join(", "));
        self.config.set(config);
    }

    pub(super) fn enable(self) -> View {
        module_enable(
            self.config,
            "启用启动面板",
            |c| c.enabled,
            |c, on| c.enabled = on,
        )
    }

    pub(super) fn page(self, ui: Settings) -> impl IntoElement {
        view()
            .flex_1()
            .gap_3()
            .child(tab_header(
                "启动面板设置",
                self.tab,
                move |tab| {
                    self.recorder.cancel();
                    self.tab.set(tab);
                },
                [
                    ("常规", Tab::General),
                    ("布局与外观", Tab::Layout),
                    ("边缘唤起", Tab::Edges),
                    ("应用规则", Tab::Rules),
                ],
            ))
            .child(dynamic(move || match self.tab.get() {
                Tab::General => scrolling(self.general(ui)).into_element(),
                Tab::Layout => ui.appearance.launcher(ui.shell).into_element(),
                Tab::Edges => scrolling(self.edges()).into_element(),
                Tab::Rules => scrolling(self.rules()).into_element(),
            }))
    }

    fn general(self, ui: Settings) -> View {
        let transfer = move |export| {
            if ui.changed() || ui.rules.editing.get_untracked() || ui.clips.pending() {
                ui.shell.notify(Panel::Settings, "请先应用或取消更改");
                return;
            }
            ui.shell.launcher_data.transfer(ui.shell, export);
        };
        let disabled = move || ui.clips.pending();
        view()
            .gap_4()
            .child(
                group()
                    .child(setting(
                        "唤起快捷键",
                        self.recorder.control(
                            move || self.config.with(|c| c.hotkey.clone()),
                            move |combo| self.config.update(|c| c.hotkey = combo),
                        ),
                    ))
                    .child(separator())
                    .child(setting(
                        "获取网站图标",
                        toggle(self.favicons, "获取网站图标", |v| *v, |v, on| *v = on),
                    ))
                    .child(hint("开启后，MT 会从网址所属站点下载图标。").pb_3()),
            )
            .child(section(
                "配置备份",
                view()
                    .gap_3()
                    .child(hint("包含启动项、分类和启动面板设置。"))
                    .child(
                        view()
                            .flex_row()
                            .gap_2()
                            .child(footer_button("导入配置", false, disabled, move || {
                                transfer(false)
                            }))
                            .child(footer_button("导出配置", false, disabled, move || {
                                transfer(true)
                            })),
                    ),
            ))
    }

    fn edges(self) -> View {
        let config = self.config;
        let row = move |left, middle, right| {
            view()
                .flex_row()
                .gap_2()
                .child(self.zone(left))
                .child(middle)
                .child(self.zone(right))
        };
        view()
            .gap_4()
            .child(
                group()
                    .child(setting(
                        "启用边缘唤起",
                        toggle(
                            config,
                            "启用边缘唤起",
                            |c| c.edge_enabled,
                            |c, on| c.edge_enabled = on,
                        ),
                    ))
                    .child(separator())
                    .child(setting(
                        "多显示器",
                        view().w(px(284.0)).child(select_choice(
                            move || config.with(|c| c.every_screen),
                            move |value| config.update(|c| c.every_screen = value),
                            [("仅桌面外缘", false), ("每屏含接缝", true)],
                        )),
                    )),
            )
            .child(section(
                "唤起位置",
                group()
                    .py_3()
                    .gap_2()
                    .child(row(0, self.zone(1), 2))
                    .child(row(
                        3,
                        view()
                            .flex_1()
                            .items_center()
                            .justify_center()
                            .child(hint("可多选"))
                            .into_element(),
                        4,
                    ))
                    .child(row(5, self.zone(6), 7)),
            ))
    }

    fn zone(self, index: usize) -> AnyElement {
        let label = [
            "左上角",
            "上边缘",
            "右上角",
            "左边缘",
            "右边缘",
            "左下角",
            "下边缘",
            "右下角",
        ][index];
        let selected = move || self.config.with(|c| c.zones[index]);
        button()
            .flex_1()
            .h(px(38.0))
            .flex_row()
            .items_center()
            .justify_center()
            .gap_1()
            .rounded(RADIUS)
            .cursor_pointer()
            .selected(selected)
            .accessibility_label(Some(label.into()))
            .bg(move || if selected() { TINT } else { CHROME })
            .hover(|s| s.bg(HOVER))
            .focus_visible(|s| s.border_1().border_color(ACCENT))
            .on_press(move || {
                self.config.update(|c| c.zones[index] = !c.zones[index]);
                self.error.set(String::new());
            })
            .child(when(selected, || {
                svg(ImageSrc::svg_markup(icon!("check")))
                    .size(px(14.0))
                    .text_color(ON_TINT)
            }))
            .child(text(label).text_color(move || if selected() { ON_TINT } else { INK }))
            .into_element()
    }

    fn rules(self) -> View {
        let clear = move || self.error.set(String::new());
        view()
            .gap_4()
            .child(hint("以下规则只影响边缘唤起，不影响快捷键和托盘。"))
            .child(group().child(setting(
                "全屏时暂停边缘唤起",
                toggle(
                    self.config,
                    "全屏时暂停边缘唤起",
                    |c| c.suppress_fullscreen,
                    |c, on| c.suppress_fullscreen = on,
                ),
            )))
            .child(process_field("排除的程序", self.excluded, clear))
            .child(process_field(
                "仅在以下程序中启用（留空则不限）",
                self.allowed,
                clear,
            ))
            .child(hint(
                "多个程序文件名用逗号分隔。填写允许名单后，排除名单不生效。",
            ))
    }
}

fn hint(value: &'static str) -> View {
    view().child(text(value).text_size(px(13.0)).text_color(MUTED))
}

fn validate(
    mut config: Activation,
    allowed: &str,
    excluded: &str,
    clips: &crate::clips::Prefs,
) -> Result<Activation, (Tab, String)> {
    let parse = |s| process_list(s).map_err(|msg| (Tab::Rules, msg.to_owned()));
    config.allowlist = parse(allowed)?;
    config.blocklist = parse(excluded)?;
    let no_zone = config.edge_enabled && !config.zones.contains(&true);
    config
        .validate()
        .map_err(|message| (if no_zone { Tab::Edges } else { Tab::General }, message))?;
    if config.conflicts(clips) {
        return Err((Tab::General, "启动面板与剪贴板的快捷键不能相同".into()));
    }
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clips::Prefs;

    #[test]
    fn compare_both_drafts_so_the_shortcuts_can_be_swapped() {
        let mut launcher = Activation::default();
        let mut clips = Prefs::default();
        std::mem::swap(&mut launcher.hotkey, &mut clips.hotkey);
        clips.validate().unwrap();
        validate(launcher.clone(), "", "", &clips).unwrap();
        clips.hotkey.clone_from(&launcher.hotkey);
        assert_eq!(
            validate(launcher.clone(), "", "", &clips).unwrap_err().0,
            Tab::General
        );
        clips.enabled = false;
        validate(launcher, "", "", &clips).unwrap();
    }

    #[test]
    fn apply_keeps_the_current_tab_and_accepts_normalized_rules() {
        with_preview(|ui| {
            ui.page.set(Page::Launcher);
            ui.launch.tab.set(Tab::Rules);
            ui.launch.allowed.set(" Editor.EXE，editor.exe".to_owned());
            ui.save(AfterSave::StayOpen);
            assert_eq!(ui.launch.tab.get(), Tab::Rules);
            assert!(ui.shell.settings.get() && ui.page.get() == Page::Launcher);
            assert_eq!(ui.launch.allowed.get(), "editor.exe");
            assert!(!ui.changed());
        });
    }

    #[test]
    fn invalid_process_names_and_empty_edges_select_the_right_tab() {
        let clips = Prefs::default();
        let mut launcher = Activation {
            edge_enabled: true,
            zones: [false; 8],
            ..Default::default()
        };
        assert_eq!(
            validate(launcher.clone(), "", "", &clips).unwrap_err().0,
            Tab::Edges
        );
        launcher.zones[0] = true;
        launcher.zones[7] = true;
        assert_eq!(
            validate(launcher.clone(), "", r"C:\game.exe", &clips)
                .unwrap_err()
                .0,
            Tab::Rules
        );
        let saved = validate(
            launcher.clone(),
            " Editor.EXE，editor.exe",
            "game.exe",
            &clips,
        )
        .unwrap();
        assert_eq!(saved.zones, launcher.zones);
        assert_eq!(saved.allowlist, ["editor.exe"]);
        assert_eq!(saved.blocklist, ["game.exe"]);
    }
}
