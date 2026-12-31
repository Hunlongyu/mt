//! The editor commits to the settings draft only. The running gesture service
//! keeps the previous rules until settings are applied or saved.
use super::pickers::options as picker;
use super::*;
use crate::gestures::{Action, Rule, arrows, record_path, similar_paths};
mod filter;
mod shortcut;

#[derive(Clone, Copy)]
pub(super) struct Rules {
    config: Signal<Config>,
    pub(super) editing: Signal<bool>,
    index: Stored<Option<usize>>,
    offset: Stored<Points>,
    action: Signal<Action>,
    path: Signal<String>,
    process: Signal<String>,
    filter: filter::Filter,
    shortcut: Signal<String>,
    target: Signal<String>,
    draw: Signal<bool>,
    pub(super) recording: Signal<bool>,
    error: Signal<&'static str>,
}

impl Rules {
    pub(super) fn new(config: Signal<Config>) -> Self {
        Self {
            config,
            editing: signal(false),
            index: stored(None),
            offset: stored(px(0.0)),
            action: signal(Action::Refresh),
            path: signal(String::new()),
            process: signal(String::new()),
            filter: filter::Filter::new(),
            shortcut: signal(String::new()),
            target: signal(String::new()),
            draw: signal(false),
            recording: signal(false),
            error: signal(""),
        }
    }

    pub(super) fn cancel_recording(self) -> bool {
        if !self.recording.get_untracked() {
            return false;
        }
        self.recording.set(false);
        self.error.set("");
        true
    }

    pub(super) fn list(self) -> impl IntoElement {
        view()
            .flex_1()
            .min_h(px(0.0))
            .window_drag(false)
            .child(dynamic(move || {
                if self.editing.get() {
                    self.editor()
                } else {
                    self.table()
                }
            }))
    }
}

// The heading and every row share the same column sizing. The commands keep
// their space even while the two icons are replaced by a delete confirmation.
fn columns(
    gesture: impl IntoElement,
    action: impl IntoElement,
    process: impl IntoElement,
    commands: impl IntoElement,
) -> View {
    view()
        .flex_row()
        .flex_shrink_0()
        .items_center()
        .gap_2()
        .px_3()
        .child(
            view()
                .flex_1()
                .min_w(px(70.0))
                .max_w(px(154.0))
                .child(gesture),
        )
        .child(
            view()
                .flex_1()
                .min_w(px(130.0))
                .max_w(px(186.0))
                .child(action),
        )
        .child(view().flex_1().flex_grow(1.5).min_w(px(0.0)).child(process))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_end()
                .flex_shrink_0()
                .w(px(104.0))
                .child(commands),
        )
}

impl Rules {
    fn edit(self, index: Option<usize>) {
        let initial = index.and_then(|i| self.config.with_untracked(|c| c.rules.get(i).cloned()));
        self.action
            .set(initial.as_ref().map_or(Action::Refresh, |r| r.action));
        self.path
            .set(initial.as_ref().map(|r| r.path.clone()).unwrap_or_default());
        let value = |kind| {
            initial
                .as_ref()
                .filter(|r| r.action == kind)
                .map(|r| r.value.clone())
                .unwrap_or_default()
        };
        self.shortcut.set(value(Action::Shortcut));
        self.target.set(value(Action::Open));
        self.cancel_recording();
        self.draw.set(initial.is_none());
        self.process
            .set(initial.map(|r| r.process).unwrap_or_default());
        self.error.set("");
        self.index.replace(index);
        self.editing.set(true);
    }

    fn table(self) -> View {
        let deleting = signal(None::<usize>);
        let list = element_ref();
        let offset = self.offset.get();
        nsh_core::element::after_render(move || list.scroll_to(point(px(0.0), offset), false));
        let shown = computed(move || {
            let matches = self.filter.predicate();
            self.config.with(|c| {
                c.rules
                    .iter()
                    .enumerate()
                    .filter_map(|(i, r)| matches(r).then_some(i))
                    .collect::<Vec<_>>()
            })
        });
        let filters = self.filter.controls(move || {
            deleting.set(None);
            self.offset.replace(px(0.0));
            list.scroll_to(point(px(0.0), px(0.0)), false);
        });
        let add = button()
            .h(px(30.0))
            .px_2()
            .flex_row()
            .gap_1()
            .items_center()
            .rounded(RADIUS)
            .bg(TINT)
            .cursor_pointer()
            .hover(|s| s.bg(HOVER))
            .focus_visible(|s| s.border_1().border_color(ACCENT))
            .on_press(move || self.edit(None))
            .child(
                svg(ImageSrc::svg_markup(icon!("plus")))
                    .size(px(15.0))
                    .text_color(ACCENT),
            )
            .child(text("添加手势").text_size(px(13.0)).text_color(ON_TINT));
        let header = columns(
            text(move || shown.with(|rows| format!("手势 ({})", rows.len()))),
            text("执行动作"),
            text("适用程序"),
            add,
        )
        .h(px(44.0))
        .text_size(px(13.0))
        .text_color(MUTED)
        .border_b_1()
        .border_color(LINE);
        let table = view()
            .flex_1()
            .min_h(px(0.0))
            .bg(SURFACE)
            .rounded(RADIUS)
            .border_1()
            .border_color(LINE)
            .overflow_hidden()
            .child(header)
            .child(
                scroll()
                    .element_ref(&list)
                    .flex_1()
                    .min_h(px(0.0))
                    .on_scroll(move |e: &ScrollEvent| {
                        self.offset.replace(e.offset.y);
                    })
                    .child(dynamic(move || {
                        let indices = shown.get();
                        if indices.is_empty() {
                            let empty = self.config.with(|c| c.rules.is_empty());
                            return vec![
                                view().items_center().py_4().child(
                                    text(if empty {
                                        "还没有手势规则"
                                    } else {
                                        "没有符合筛选条件的手势"
                                    })
                                    .text_color(MUTED)
                                    .text_size(px(13.0)),
                                ),
                            ];
                        }
                        let last = indices.len() - 1;
                        indices
                            .into_iter()
                            .enumerate()
                            .filter_map(|(visible, index)| {
                                let rule = self.config.with(|c| c.rules.get(index).cloned())?;
                                let row = self.row(index, rule, deleting);
                                Some(if visible == last {
                                    row
                                } else {
                                    row.border_b_1().border_color(LINE)
                                })
                            })
                            .collect::<Vec<_>>()
                    })),
            );
        view()
            .flex_1()
            .min_h(px(0.0))
            .gap_2()
            .child(filters)
            .child(table)
    }

    fn row(self, index: usize, rule: Rule, deleting: Signal<Option<usize>>) -> View {
        let path = arrows(&rule.path);
        let label = rule.label();
        let process = if rule.process.is_empty() {
            "全局".to_owned()
        } else {
            rule.process
        };
        let confirming = move || deleting.get() == Some(index);
        // NSH expands truncated labels. Only an open action has extra information.
        let action = text(label).truncate().text_size(px(14.0));
        let action = if rule.action == Action::Open {
            action.tooltip(setting_tip(rule.value))
        } else {
            action
        };
        columns(
            text(path).truncate().text_color(ACCENT).text_size(px(18.0)),
            action,
            text(process)
                .truncate()
                .text_color(MUTED)
                .text_size(px(13.0)),
            dynamic(move || {
                let tools = view().flex_row().items_center().gap_1();
                if confirming() {
                    tools
                        .child(small_button("取消删除", icon!("x"), move || {
                            deleting.set(None)
                        }))
                        .child(
                            button()
                                .px_2()
                                .h(px(28.0))
                                .rounded(RADIUS)
                                .cursor_pointer()
                                .items_center()
                                .justify_center()
                                .hover(|s| s.bg(HOVER))
                                .focus_visible(|s| s.border_1().border_color(DANGER))
                                .on_press(move || {
                                    deleting.set(None);
                                    self.config.update(|c| {
                                        c.rules.remove(index);
                                    });
                                })
                                .child(text("确认删除").text_size(px(12.0)).text_color(DANGER)),
                        )
                } else {
                    tools
                        .child(small_button("编辑手势", icon!("pencil"), move || {
                            self.edit(Some(index))
                        }))
                        .child(small_button("删除手势", icon!("trash-2"), move || {
                            deleting.set(Some(index))
                        }))
                }
            }),
        )
        .h(px(35.0))
        .bg(move || if confirming() { TINT } else { SURFACE })
    }

    fn editor(self) -> View {
        let index = self.index.get();
        let Self {
            action,
            path,
            process,
            error,
            ..
        } = self;
        let key_size = signal(px(56.0));
        let submit = move || {
            self.cancel_recording();
            let value = match action.get_untracked() {
                Action::Shortcut => self.shortcut.get_untracked(),
                Action::Open => self.target.get_untracked(),
                _ => String::new(),
            };
            let result = Rule::with_value(
                &path.get_untracked(),
                action.get_untracked(),
                &process.get_untracked(),
                &value,
            )
            .and_then(|rule| apply(self.config.get_untracked(), index, rule));
            match result {
                Ok(next) => {
                    let visible = untracked(|| {
                        self.filter.predicate()(&next.rules[index.unwrap_or_default()])
                    });
                    if !visible {
                        self.filter.reset();
                    }
                    if index.is_none() || !visible {
                        self.offset.replace(px(0.0));
                    }
                    self.config.set(next);
                    self.editing.set(false);
                }
                Err(message) => error.set(message),
            }
        };
        let note = computed(move || {
            self.config
                .with(|c| conflict(c, index, &path.get(), &process.get()))
        });
        let fields = view()
            .flex_1()
            .min_w(px(0.0))
            .gap_2()
            .child(text("适用程序").font_weight(FontWeight::SEMIBOLD))
            .child(program_picker(process, error))
            .child(
                text("留空时对所有程序生效")
                    .text_color(MUTED)
                    .text_size(px(13.0)),
            )
            .child(text("执行动作").mt_1().font_weight(FontWeight::SEMIBOLD))
            .child(picker(action, "执行动作", &Action::ALL, move || {
                self.cancel_recording();
                error.set("");
            }))
            .child(dynamic(move || match action.get() {
                Action::Shortcut => shortcut::control(self).into_element(),
                Action::Open => target_picker(self.target, error).into_element(),
                _ => view().into_element(),
            }));
        let form = view()
            .flex_shrink_0()
            .gap_3()
            .child(
                view()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        text(if index.is_some() {
                            "编辑手势"
                        } else {
                            "添加手势"
                        })
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(17.0)),
                    )
                    .child(view().w(px(192.0)).child(tab_header(
                        "方向录入方式",
                        self.draw,
                        move |draw| {
                            self.draw.set(draw);
                            error.set("");
                        },
                        [("方向键", false), ("直接绘制", true)],
                    ))),
            )
            .child(
                view()
                    .h(px(52.0))
                    .px_3()
                    .rounded(RADIUS)
                    .border_1()
                    .border_color(LINE)
                    .bg(SURFACE)
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        text(move || {
                            path.with(|p| {
                                if p.is_empty() {
                                    if self.draw.get() {
                                        "按住左键画出手势".to_owned()
                                    } else {
                                        "依次点击下方的方向键".to_owned()
                                    }
                                } else {
                                    arrows(p)
                                }
                            })
                        })
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_color(move || {
                            if path.with(String::is_empty) {
                                MUTED
                            } else {
                                ACCENT
                            }
                        })
                        .text_size(move || match path.with(String::len) {
                            0 => px(14.0),
                            1..=12 => px(22.0),
                            _ => px(18.0),
                        }),
                    )
                    .child(
                        text(move || path.with(|p| format!("{}/15", p.len())))
                            .text_color(MUTED)
                            .text_size(px(13.0)),
                    )
                    .child(small_button(
                        "撤销上一个方向",
                        icon!("undo-2"),
                        move || {
                            path.update(|p| {
                                p.pop();
                            });
                            error.set("");
                        },
                    )),
            )
            .child(
                view()
                    .flex_row()
                    .gap(px(16.0))
                    .items_center()
                    .child(dynamic(move || {
                        if !self.draw.get() {
                            return direction_pad(path, error, key_size);
                        }
                        let hint = view()
                            .items_center()
                            .gap_1()
                            .child(text("按住左键绘制").text_size(px(14.0)).text_color(MUTED))
                            .child(
                                text("松开后替换上方方向")
                                    .text_size(px(12.0))
                                    .text_color(MUTED),
                            );
                        view()
                            .flex_shrink_0()
                            .w(move || px(key_size.get().0 * 3.0 + 12.0))
                            .h(move || px(key_size.get().0 * 3.0 + 12.0))
                            .child(practice::surface(
                                self.config,
                                hint,
                                move |sample| match sample.and_then(|(points, scale)| {
                                    let threshold = self
                                        .config
                                        .with_untracked(|c| c.effective_threshold(scale));
                                    record_path(points, threshold)
                                        .ok_or("未识别方向，请画得更长或更清晰")
                                }) {
                                    Ok(next) => {
                                        path.set(next);
                                        error.set("");
                                    }
                                    Err(message) => error.set(message),
                                },
                            ))
                    }))
                    .child(fields),
            );
        view()
            .flex_1()
            .min_h(px(0.0))
            .gap_3()
            .on_layout(move |bounds: &Bounds<Points>| {
                // Keep both fields beside the keypad. Only the form scrolls
                // if the viewport cannot fit even the compact keypad.
                let width = (bounds.size.width.0 * 0.4 - 12.0) / 3.0;
                let height = (bounds.size.height.0 - 182.0) / 3.0;
                key_size.set(px(width.min(height).clamp(54.0, 76.0).floor()));
            })
            .child(scroll().flex_1().min_h(px(0.0)).child(form))
            .child(
                view()
                    .flex_shrink_0()
                    .flex_row()
                    .items_center()
                    .border_t_1()
                    .border_color(LINE)
                    .py_3()
                    .gap_2()
                    .child(
                        text(move || {
                            if error.get().is_empty() {
                                note.get()
                            } else {
                                error.get().to_owned()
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
                        || false,
                        move || {
                            self.cancel_recording();
                            self.editing.set(false);
                        },
                    ))
                    .child(footer_button("确定", true, || false, submit)),
            )
    }
}

fn conflict(config: &Config, editing: Option<usize>, path: &str, process: &str) -> String {
    if path.is_empty() {
        return String::new();
    }
    let process = process.trim().to_lowercase();
    let others = config
        .rules
        .iter()
        .enumerate()
        .filter(|(i, _)| Some(*i) != editing)
        .map(|(_, r)| r);
    if let Some(existing) = others
        .clone()
        .find(|r| r.process == process && r.path == path)
    {
        return format!(
            "该范围已有 {}「{}」，请选择其他方向",
            arrows(path),
            existing.action.label()
        );
    }
    if process.is_empty() {
        let count = others
            .clone()
            .filter(|r| !r.process.is_empty() && r.path == path)
            .count();
        if count > 0 {
            return format!("{count} 个程序已有同方向规则，在这些程序中会覆盖全局手势");
        }
    } else {
        if let Some(reason) = config.restriction(&process) {
            return format!("{reason}，保存后手势仍不生效");
        }
        if let Some(global) = others
            .clone()
            .find(|r| r.process.is_empty() && r.path == path)
        {
            return format!(
                "该程序将覆盖全局手势 {}「{}」",
                arrows(path),
                global.action.label()
            );
        }
    }
    let near = others
        .filter(|r| r.process == process || r.process.is_empty())
        .filter(|r| r.path != path && similar_paths(path, &r.path))
        .min_by_key(|r| {
            (
                !path.starts_with(&r.path) && !r.path.starts_with(path),
                r.process != process,
            )
        });
    if let Some(rule) = near {
        let overlap = path.starts_with(&rule.path) || rule.path.starts_with(path);
        let cause = if overlap {
            "起始方向相同"
        } else {
            "方向相近"
        };
        return format!(
            "与 {}「{}」{}，请试画确认",
            arrows(&rule.path),
            rule.action.label(),
            cause
        );
    }
    String::new()
}

fn apply(mut draft: Config, index: Option<usize>, rule: Rule) -> Result<Config, &'static str> {
    if let Some(i) = index {
        *draft.rules.get_mut(i).ok_or("手势规则已不存在")? = rule;
    } else {
        draft.rules.insert(0, rule);
    }
    draft.validate()?;
    Ok(draft)
}

fn direction_pad(
    path: Signal<String>,
    error: Signal<&'static str>,
    key_size: Signal<Points>,
) -> View {
    let pad = [
        [
            ('7', "左上", icon!("arrow-up-left")),
            ('8', "上", icon!("arrow-up")),
            ('9', "右上", icon!("arrow-up-right")),
        ],
        [
            ('4', "左", icon!("arrow-left")),
            ('5', "清空", ""),
            ('6', "右", icon!("arrow-right")),
        ],
        [
            ('1', "左下", icon!("arrow-down-left")),
            ('2', "下", icon!("arrow-down")),
            ('3', "右下", icon!("arrow-down-right")),
        ],
    ];
    view().flex_shrink_0().gap(px(6.0)).children(pad.map(|row| {
        view()
            .flex_row()
            .gap(px(6.0))
            .children(row.map(|(digit, label, icon)| {
                button()
                    .w(move || key_size.get())
                    .h(move || key_size.get())
                    .rounded(RADIUS)
                    .bg(SURFACE)
                    .cursor_pointer()
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(HOVER))
                    .focus_visible(|s| s.border_1().border_color(ACCENT))
                    .accessibility_label(Some(label.into()))
                    .on_press(move || {
                        error.set("");
                        path.update(|p| {
                            if digit == '5' {
                                p.clear();
                            } else if p.ends_with(digit) {
                                error.set("连续相同的方向会合并");
                            } else if p.len() == 15 {
                                error.set("最多可选择 15 个方向");
                            } else {
                                p.push(digit);
                            }
                        });
                    })
                    .child(if digit == '5' {
                        text(label)
                            .text_color(MUTED)
                            .text_size(px(13.0))
                            .into_element()
                    } else {
                        svg(ImageSrc::svg_markup(icon))
                            .size(px(23.0))
                            .text_color(INK)
                            .into_element()
                    })
            }))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflicts_distinguish_duplicates_overrides_and_shorter_actions() {
        let config = Config::default();
        let refresh = config.rules.iter().position(|r| r.path == "39");
        assert!(conflict(&config, None, "39", "").contains("已有"));
        assert!(conflict(&config, None, "39", "chrome.exe").contains("覆盖"));
        assert!(conflict(&config, None, "26", "Chrome.EXE").contains("已有"));
        assert!(conflict(&config, refresh, "39", "").contains("删除"));
        assert!(conflict(&config, None, "", "").is_empty());
        let close = config
            .rules
            .iter()
            .position(|r| r.path == "26" && r.process.is_empty());
        assert!(conflict(&config, close, "26", "").contains("2 个程序"));
        let mut config = config;
        config.allowed.push("allowed.exe".into());
        assert!(conflict(&config, None, "39", "other.exe").contains("允许名单"));
        config.excluded.push("other.exe".into());
        assert!(conflict(&config, None, "39", "other.exe").contains("排除名单"));
        assert!(conflict(&config, None, "39", "allowed.exe").contains("刷新"));
    }

    #[test]
    fn rule_edits_validate_before_replacing_a_draft() {
        let saved = Config::default();
        let refresh = Rule::new("39", Action::NoOp, " Chrome.EXE ").unwrap();
        let draft = apply(saved.clone(), None, refresh.clone()).unwrap();
        assert_eq!(draft.rules[0], refresh);
        assert_eq!(saved.rules.len() + 1, draft.rules.len());
        assert!(apply(draft.clone(), None, refresh).is_err());
        let duplicate = Rule::new("26", Action::Refresh, "chrome.exe").unwrap();
        assert!(apply(draft.clone(), Some(0), duplicate).is_err());
        let replacement = Rule::new("39", Action::Back, "chrome.exe").unwrap();
        let changed = apply(draft.clone(), Some(0), replacement).unwrap();
        assert_eq!(changed.rules[0].action, Action::Back);
        assert_eq!(draft.rules[0].action, Action::NoOp);
    }
}
