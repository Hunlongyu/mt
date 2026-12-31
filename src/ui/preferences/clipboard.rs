use super::*;
use crate::clips::{OPEN_KEYS, Prefs};
use nsh_base::SelectItem;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    General,
    Preview,
    History,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Confirmation {
    Restore,
    Cleanup,
    ClearAll,
}

#[derive(Clone, Copy)]
pub(super) struct Draft {
    original: Signal<Prefs>,
    config: Signal<Prefs>,
    // Keep partially typed numbers intact when switching tabs.
    pub(super) opacity: Signal<String>,
    display: Signal<String>,
    storage: Signal<String>,
    tab: Signal<Tab>,
    pub(super) error: Signal<String>,
    // Keep the originating button's action through the asynchronous write.
    pending: Signal<Option<(Prefs, AfterSave)>>,
    pub(super) recorder: hotkey::Recorder,
    confirming: Signal<Option<Confirmation>>,
}

impl Draft {
    pub(super) fn new(saved: Prefs) -> Self {
        let error = signal(String::new());
        Self {
            original: signal(saved.clone()),
            opacity: signal(saved.opacity.to_string()),
            display: signal(saved.display_limit.to_string()),
            storage: signal(saved.storage_limit.to_string()),
            config: signal(saved),
            tab: signal(Tab::General),
            error,
            pending: signal(None),
            recorder: hotkey::Recorder::new(error),
            confirming: signal(None),
        }
    }

    pub(super) fn reset(self, saved: Prefs) {
        self.cancel_action();
        self.error.set(String::new());
        self.opacity.set(saved.opacity.to_string());
        self.display.set(saved.display_limit.to_string());
        self.storage.set(saved.storage_limit.to_string());
        self.original.set(saved.clone());
        self.config.set(saved);
    }

    pub(super) fn refresh(self, shell: Shell) {
        let current = shell.clips.prefs.get_untracked();
        if current != self.original.get_untracked() && !self.changed() {
            self.reset(current);
        }
    }

    pub(super) fn cancel_action(self) -> bool {
        if self.recorder.cancel() {
            return true;
        }
        if self.confirming.get_untracked().is_some() {
            self.confirming.set(None);
            return true;
        }
        false
    }

    pub(super) fn values(self) -> Prefs {
        let mut prefs = self.config.get();
        prefs.opacity = self.opacity.get().trim().parse().unwrap_or_default();
        prefs.display_limit = self.display.get().trim().parse().unwrap_or_default();
        prefs.storage_limit = self.storage.get().trim().parse().unwrap_or_default();
        prefs
    }

    pub(super) fn changed(self) -> bool {
        self.values() != self.original.get()
    }

    pub(super) fn enable(self) -> View {
        module_enable(
            self.config,
            "启用剪贴板",
            |p| p.enabled,
            |p, on| p.enabled = on,
        )
    }

    pub(super) fn pending(self) -> bool {
        self.pending.with(Option::is_some)
    }

    pub(super) fn save(self, shell: Shell, after: AfterSave, finish: impl Fn(AfterSave)) {
        if !self.changed() {
            finish(after);
            return;
        }
        if self.pending.get_untracked().is_some() || shell.clips.saving.get_untracked() {
            return;
        }
        self.cancel_action();
        let mut prefs = self.values();
        let current = shell.clips.prefs.get_untracked();
        // A tray operation may have changed the pause state while editing.
        if prefs.paused == self.original.get_untracked().paused {
            prefs.paused = current.paused;
            self.config.update(|p| p.paused = current.paused);
        }
        if prefs.storage_limit == self.original.get_untracked().storage_limit
            && prefs.storage_limit != current.storage_limit
        {
            prefs.storage_limit = current.storage_limit;
            self.storage.set(current.storage_limit.to_string());
        }
        if prefs == current {
            self.reset(current);
            finish(after);
            return;
        }
        if let Some((tab, message)) = validation_error(&prefs, current) {
            self.tab.set(tab);
            self.error.set(message);
            return;
        }
        self.error.set(String::new());
        match shell.clips.configure(prefs.clone()) {
            Ok(()) => self.pending.set(Some((prefs, after))),
            Err(message) => self.error.set(message),
        }
    }

    // Writes belong to the window, even if navigation unmounts this page.
    pub(super) fn watch_save(self, shell: Shell, finish: impl Fn(AfterSave) + 'static) {
        effect(move || {
            if let Some((submitted, after)) = self.pending.get()
                && !shell.clips.saving.get()
            {
                self.pending.set(None);
                if shell.clips.prefs.get_untracked() == submitted {
                    let unchanged = untracked(|| self.values()) == submitted;
                    if unchanged {
                        self.reset(submitted);
                        untracked(|| finish(after));
                    } else {
                        self.original.set(submitted);
                    }
                } else {
                    self.error.set(shell.clips.status.get_untracked());
                    shell.settings_page.set(Page::Clipboard);
                }
            }
        });
    }

    pub(super) fn page(self, shell: Shell) -> impl IntoElement {
        let status = computed(move || {
            if shell.clips.unavailable.get() {
                "剪贴板历史不可用"
            } else if shell.clips.saving.get() {
                "正在保存剪贴板设置…"
            } else if shell.clips.prefs.with(|p| p.enabled && p.paused) {
                "已暂停记录剪贴板"
            } else {
                ""
            }
        });
        view()
            .flex_1()
            .gap_3()
            .child(tab_header(
                "剪贴板设置",
                self.tab,
                move |tab| {
                    self.cancel_action();
                    self.tab.set(tab);
                },
                [
                    ("常规", Tab::General),
                    ("预览与打开", Tab::Preview),
                    ("历史数据", Tab::History),
                ],
            ))
            .child(when(
                move || !status.get().is_empty(),
                move || {
                    text(move || status.get())
                        .text_size(px(13.0))
                        .text_color(MUTED)
                },
            ))
            .child(dynamic(move || {
                scrolling(match self.tab.get() {
                    Tab::General => self.general(),
                    Tab::Preview => self.preview(),
                    Tab::History => self.history(shell),
                })
            }))
    }

    fn flag(self, label: &'static str, get: fn(&Prefs) -> bool, set: fn(&mut Prefs, bool)) -> View {
        setting(label, toggle(self.config, label, get, set))
    }

    fn choice<T: Copy + Eq + 'static, const N: usize>(
        self,
        label: &'static str,
        get: fn(&Prefs) -> T,
        set: fn(&mut Prefs, T),
        items: [(&'static str, T); N],
    ) -> View {
        setting(
            label,
            view().w(px(226.0)).child(select_choice(
                move || self.config.with(get),
                move |v| self.config.update(|p| set(p, v)),
                items,
            )),
        )
    }

    fn general(self) -> View {
        view().flex_shrink_0().gap_3().child(
            group()
                .child(setting("唤起快捷键", self.hotkey()))
                .child(self.flag("暂停记录", |p| p.paused, |p, v| p.paused = v))
                .child(self.flag(
                    "确认后自动粘贴",
                    |p| p.paste_on_confirm,
                    |p, v| p.paste_on_confirm = v,
                ))
                .child(self.flag(
                    "回贴到管理员窗口时请求 UAC",
                    |p| p.admin_paste,
                    |p, v| p.admin_paste = v,
                ))
                .child(self.flag(
                    "全屏时暂停唤起",
                    |p| p.suppress_fullscreen,
                    |p, v| p.suppress_fullscreen = v,
                ))
                .child(self.choice(
                    "无插入光标时",
                    |p| p.center_fallback,
                    |p, v| p.center_fallback = v,
                    [("鼠标附近", false), ("屏幕居中", true)],
                )),
        )
    }

    fn preview(self) -> View {
        view()
            .flex_shrink_0()
            .gap_3()
            .child(
                group()
                    .child(self.flag("悬停预览", |p| p.hover_preview, |p, v| p.hover_preview = v))
                    .child(self.flag("空格预览", |p| p.space_preview, |p, v| p.space_preview = v))
                    .child(self.choice(
                        "预览位置",
                        |p| p.preview_left,
                        |p, v| p.preview_left = v,
                        [("面板左侧", true), ("面板右侧", false)],
                    )),
            )
            .child(text("链接与文件").text_color(MUTED).text_size(px(13.0)))
            .child(
                group()
                    .child(setting("打开按键", self.open_key()))
                    .child(self.choice(
                        "鼠标打开方式",
                        |p| match p.open_mouse.as_str() {
                            "middle" => "middle",
                            "right" => "right",
                            _ => "none",
                        },
                        |p, v| p.open_mouse = v.to_owned(),
                        [("中键", "middle"), ("右键", "right"), ("禁用", "none")],
                    )),
            )
    }

    fn open_key(self) -> impl IntoElement {
        let mut items = vec![SelectItem::new("none", "禁用")];
        items.extend(
            OPEN_KEYS
                .chars()
                .map(|c| SelectItem::new(c.to_string(), c.to_string())),
        );
        let current = self.config.with_untracked(|p| p.open_key.clone());
        let selected = if current.is_empty() {
            "none".into()
        } else {
            current.into()
        };
        crate::ui::menu_select(0.0)
            .items(items)
            .default_value(Some(selected))
            .accessibility_label(Some("打开按键".into()))
            .trigger(
                view()
                    .flex_row()
                    .items_center()
                    .window_drag(false)
                    .h(px(32.0))
                    .w(px(110.0))
                    .px_2()
                    .rounded(RADIUS)
                    .border_1()
                    .border_color(LINE)
                    .bg(CHROME)
                    .focus_visible(|s| s.border_color(ACCENT))
                    .child(
                        text(move || {
                            self.config.with(|p| {
                                if p.open_key.is_empty() {
                                    "禁用".to_owned()
                                } else {
                                    p.open_key.clone()
                                }
                            })
                        })
                        .flex_1(),
                    )
                    .child(
                        svg(ImageSrc::svg_markup(icon!("chevron-down")))
                            .size(px(16.0))
                            .text_color(MUTED),
                    ),
            )
            .on_change(move |value: &Option<SharedString>| {
                if let Some(v) = value {
                    self.config.update(|p| {
                        p.open_key = if v.as_str() == "none" {
                            String::new()
                        } else {
                            v.to_string()
                        };
                    });
                }
            })
    }

    fn number(self, label: &'static str, value: Signal<String>, unit: &'static str) -> View {
        setting(
            label,
            view()
                .flex_row()
                .items_center()
                .gap_2()
                .child(
                    field(label)
                        .w(px(86.0))
                        .value(value)
                        .on_change(move |s: &str| {
                            value.set(s.to_owned());
                            self.error.set(String::new());
                        }),
                )
                .child(text(unit).text_size(px(13.0)).text_color(MUTED)),
        )
    }

    fn hotkey(self) -> impl IntoElement {
        self.recorder.control(
            move || self.config.with(|p| p.hotkey.clone()),
            move |combo| self.config.update(|p| p.hotkey = combo),
        )
    }

    fn history(self, shell: Shell) -> View {
        shell.clips.inspect_storage();
        let history = view()
            .flex_shrink_0()
            .gap_3()
            .child(
                group()
                    .child(self.number("显示条数", self.display, "条"))
                    .child(self.number("存储上限", self.storage, "条"))
                    .child(self.flag(
                        "遮蔽敏感内容",
                        |p| p.mask_sensitive,
                        |p, v| p.mask_sensitive = v,
                    )),
            )
            .child(
                text("超出上限时清理最早的记录，保留收藏和置顶。")
                    .text_size(px(13.0))
                    .text_color(MUTED),
            );
        let busy = move || {
            shell.clips.unavailable.get() || shell.clips.busy.get() || shell.clips.saving.get()
        };
        history
            .child(group().child(dynamic(move || {
                let row = view().h(px(50.0)).flex_row().items_center().gap_2();
                if self.confirming.get() == Some(Confirmation::Restore) {
                    row.child(text("合并去重后按存储上限保留。").flex_1())
                        .child(action("确认恢复", TINT, ON_TINT, busy, move || {
                            self.confirming.set(None);
                            shell.clips.restore_backup();
                        }))
                        .child(action(
                            "取消",
                            CHROME,
                            INK,
                            || false,
                            move || self.confirming.set(None),
                        ))
                } else {
                    row.child(text("本机加密备份").flex_1())
                        .child(action("立即备份", CHROME, INK, busy, move || {
                            self.confirming.set(None);
                            shell.clips.backup();
                        }))
                        .child(action("合并恢复", CHROME, INK, busy, move || {
                            self.confirming.set(Some(Confirmation::Restore));
                        }))
                }
            })))
            .child(
                text(move || shell.clips.storage.get())
                    .text_size(px(13.0))
                    .text_color(MUTED),
            )
            .child(
                text(move || {
                    let status = shell.clips.status.get();
                    if status.is_empty() {
                        "每日自动更新，仅限本机当前 Windows 账户恢复。".to_owned()
                    } else {
                        status
                    }
                })
                .text_size(px(13.0))
                .text_color(MUTED),
            )
            .child(group().child(dynamic(move || {
                let row = view().h(px(58.0)).flex_row().items_center().gap_2();
                if self.confirming.get() == Some(Confirmation::Cleanup)
                    && let Some(plan) = shell.clips.cleanup_plan.get()
                {
                    let label = if plan.count == 0 {
                        "暂无普通记录可清理".into()
                    } else {
                        format!("删除 {} 条普通记录，无法撤销。", plan.count)
                    };
                    row.child(
                        view()
                            .flex_1()
                            .child(text(label).text_size(px(13.0)).text_color(DANGER))
                            .child(
                                text("保留收藏、置顶和本机备份。")
                                    .text_size(px(13.0))
                                    .text_color(MUTED),
                            ),
                    )
                    .child(action(
                        "确认清理",
                        DANGER,
                        SURFACE,
                        move || plan.count == 0 || busy(),
                        move || {
                            self.confirming.set(None);
                            shell.clips.clear_ordinary(plan);
                        },
                    ))
                    .child(action(
                        "取消",
                        CHROME,
                        INK,
                        || false,
                        move || self.confirming.set(None),
                    ))
                } else {
                    row.child(text("保留收藏、置顶和本机备份").flex_1())
                        .child(action("清理普通记录", CHROME, INK, busy, move || {
                            shell.clips.plan_cleanup();
                            self.confirming.set(Some(Confirmation::Cleanup));
                        }))
                }
            })))
            .child(group().child(dynamic(move || {
                if self.confirming.get() == Some(Confirmation::ClearAll) {
                    view()
                        .h(px(50.0))
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .child(
                            text("含收藏、置顶和本机备份，无法撤销。")
                                .flex_1()
                                .text_color(DANGER),
                        )
                        .child(action("确认清空", DANGER, SURFACE, busy, move || {
                            self.confirming.set(None);
                            shell.clips.clear();
                        }))
                        .child(action(
                            "取消",
                            CHROME,
                            INK,
                            || false,
                            move || self.confirming.set(None),
                        ))
                } else {
                    setting(
                        "全部历史记录",
                        action("清空历史", CHROME, DANGER, busy, move || {
                            self.confirming.set(Some(Confirmation::ClearAll));
                        }),
                    )
                }
            })))
    }
}

fn validation_error(prefs: &Prefs, mut saved: Prefs) -> Option<(Tab, String)> {
    let error = prefs.validate().err()?;
    // Check the two history fields together so a second invalid tab cannot
    // route the user away from the error being displayed.
    saved.display_limit = prefs.display_limit;
    saved.storage_limit = prefs.storage_limit;
    if let Err(message) = saved.validate() {
        return Some((Tab::History, message));
    }
    saved.open_key.clone_from(&prefs.open_key);
    saved.open_mouse.clone_from(&prefs.open_mouse);
    if let Err(message) = saved.validate() {
        return Some((Tab::Preview, message));
    }
    Some((Tab::General, error))
}

fn group() -> View {
    view().rounded(RADIUS).bg(SURFACE).px_3()
}

fn field(label: &'static str) -> nsh_core::element::Input {
    input()
        .h(px(32.0))
        .px_2()
        .rounded(RADIUS)
        .border_1()
        .border_color(LINE)
        .focus(|s| s.border_color(ACCENT))
        .bg(CHROME)
        .text_color(INK)
        .label(label)
}

fn action(
    label: &'static str,
    background: AdaptiveColor,
    color: AdaptiveColor,
    disabled: impl Fn() -> bool + Copy + 'static,
    press: impl Fn() + 'static,
) -> impl IntoElement {
    button()
        .h(px(34.0))
        .min_w(px(72.0))
        .px_3()
        .items_center()
        .justify_center()
        .rounded(RADIUS)
        .bg(background)
        .opacity(move || if disabled() { 0.5_f32 } else { 1.0 })
        .disabled(disabled)
        .hover(|s| s.opacity(0.86))
        .focus_visible(|s| s.border_1().border_color(ACCENT))
        .on_press(press)
        .child(text(label).text_color(color))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delayed_apply_keeps_newer_edits_and_does_not_turn_into_save() {
        with_preview(|ui| {
            ui.page.set(Page::Clipboard);
            ui.clips.tab.set(Tab::History);
            ui.clips.opacity.set("82".into());
            let submitted = ui.clips.values();
            ui.shell.clips.saving.set(true);
            ui.clips
                .pending
                .set(Some((submitted.clone(), AfterSave::StayOpen)));
            ui.save(AfterSave::Close);
            ui.clips.opacity.set("71".into());
            ui.shell.clips.prefs.set(submitted);
            ui.shell.clips.saving.set(false);
            assert!(!ui.clips.pending() && ui.changed());
            assert_eq!(ui.clips.opacity.get(), "71");
            assert_eq!(ui.shell.clips.prefs.get().opacity, 82);
            ui.save(AfterSave::StayOpen);
            assert!(ui.shell.settings.get() && !ui.changed());
            assert!(ui.page.get() == Page::Clipboard && ui.clips.tab.get() == Tab::History);
            assert_eq!(ui.shell.clips.prefs.get().opacity, 71);
        });
    }

    #[test]
    fn cancelling_history_confirmation_leaves_the_settings_draft_alone() {
        with_preview(|ui| {
            ui.clips.tab.set(Tab::History);
            ui.clips.storage.set("2500".into());
            ui.clips.confirming.set(Some(Confirmation::Cleanup));
            assert!(ui.clips.cancel_action());
            assert!(!ui.clips.cancel_action());
            assert_eq!(ui.clips.storage.get(), "2500");
            assert!(ui.clips.changed());
            assert!(!ui.shell.clips.busy.get());
        });
    }

    #[test]
    fn errors_follow_the_invalid_tab_without_mutating_saved_values() {
        let mut edit = Prefs {
            display_limit: 0,
            opacity: 49,
            ..Default::default()
        };
        let error = |prefs: &Prefs| validation_error(prefs, Prefs::default()).map(|(t, _)| t);
        assert!(error(&edit) == Some(Tab::History));
        edit.display_limit = edit.storage_limit + 1;
        assert!(error(&edit) == Some(Tab::History));
        edit.display_limit = edit.storage_limit;
        assert!(error(&edit) == Some(Tab::General));
        edit.opacity = 50;
        edit.open_key = "D".into();
        assert!(error(&edit) == Some(Tab::Preview));
        edit.open_key.clear();
        assert!(error(&edit).is_none());
    }
}
