//! Settings share option lists and file pickers. A settings draft
//! can outlive the page that requested a list or opened a file dialog.
use super::*;
use crate::platform::windows::{
    launcher,
    launcher_picker::{GesturePick, pick_for_gesture},
};
use nsh_base::SelectItem;

pub(super) fn options<T: Copy + Eq + 'static>(
    current: Signal<T>,
    label: &'static str,
    items: &'static [(T, &'static str)],
    changed: impl Fn() + 'static,
) -> nsh_base::SelectElement {
    let selected = items
        .iter()
        .position(|(a, _)| *a == current.get_untracked())
        .unwrap_or_default();
    let caption = move || {
        current.with(|v| {
            items
                .iter()
                .find(|(t, _)| t == v)
                .map_or("", |(_, name)| *name)
        })
    };
    crate::ui::menu_select(0.0)
        .items(
            items
                .iter()
                .enumerate()
                .map(|(i, (_, name))| SelectItem::new(i.to_string(), *name))
                .collect::<Vec<_>>(),
        )
        .default_value(Some(selected.to_string().into()))
        .accessibility_label(Some(label.into()))
        .trigger(
            view()
                .flex_row()
                .items_center()
                .window_drag(false)
                .h(px(36.0))
                .w_full()
                .px_2()
                .rounded(RADIUS)
                .border_1()
                .border_color(LINE)
                .bg(SURFACE)
                .focus_visible(|s| s.border_color(ACCENT))
                .child(text(caption).flex_1().truncate().text_size(px(13.0)))
                .child(
                    svg(ImageSrc::svg_markup(icon!("chevron-down")))
                        .size(px(16.0))
                        .text_color(MUTED),
                ),
        )
        .on_change(move |value: &Option<SharedString>| {
            if let Some((picked, _)) = value
                .as_ref()
                .and_then(|v| v.parse::<usize>().ok())
                .and_then(|i| items.get(i))
            {
                current.set(*picked);
                changed();
            }
        })
}

pub(super) fn program_picker(
    value: Signal<String>,
    error: Signal<&'static str>,
) -> impl IntoElement {
    program_field(value, error, false)
}

pub(super) fn list_picker(value: Signal<String>, error: Signal<&'static str>) -> impl IntoElement {
    program_field(value, error, true)
}

pub(super) fn target_picker(
    value: Signal<String>,
    error: Signal<&'static str>,
) -> impl IntoElement {
    let field = Field::new(value, error, false);
    field
        .row("打开目标", "路径或 HTTP(S) 网址")
        .child(field.browse(GesturePick::File, "选择程序或文件", icon!("file-text")))
        .child(field.browse(GesturePick::Folder, "选择文件夹", icon!("folder")))
}

fn program_field(value: Signal<String>, error: Signal<&'static str>, list: bool) -> View {
    let field = Field::new(value, error, list);
    let hint = if list {
        "例如 game.exe, player.exe"
    } else {
        "例如 chrome.exe"
    };
    field
        .row(
            if list {
                "程序名单"
            } else {
                "程序文件名"
            },
            hint,
        )
        .child(field.programs())
        .child(field.browse(GesturePick::Program, "选择程序文件", icon!("folder")))
}

fn append_program(current: &str, name: &str) -> Result<String, &'static str> {
    if name.contains([',', '，', ';', '；', '\n']) {
        return Err("名单内的程序名不能包含分隔符");
    }
    process_list(&format!("{current},{name}")).map(|names| names.join(", "))
}

#[derive(Clone, Copy)]
struct Field {
    value: Signal<String>,
    error: Signal<&'static str>,
    busy: Signal<bool>,
    list: bool,
}

impl Field {
    fn new(value: Signal<String>, error: Signal<&'static str>, list: bool) -> Self {
        Self {
            value,
            error,
            busy: signal(false),
            list,
        }
    }

    fn choose(self, name: String) {
        let result = if self.list {
            self.value
                .with_untracked(|current| append_program(current, &name))
        } else {
            Ok(name)
        };
        match result {
            Ok(next) => {
                self.value.set(next);
                self.error.set("");
            }
            Err(message) => self.error.set(message),
        }
    }

    fn row(self, label: &'static str, hint: &'static str) -> View {
        view()
            .flex_row()
            .items_center()
            .gap_1()
            .window_drag(false)
            .child(
                input()
                    .label(label)
                    .placeholder(hint)
                    .flex_1()
                    .min_w(px(0.0))
                    .h(px(36.0))
                    .px_2()
                    .rounded(RADIUS)
                    .border_1()
                    .border_color(LINE)
                    .focus(|s| s.border_color(ACCENT))
                    .bg(SURFACE)
                    .text_color(INK)
                    .text_size(px(13.0))
                    .value(self.value)
                    .on_change(move |s: &str| {
                        self.value.set(s.to_owned());
                        self.error.set("");
                    }),
            )
    }

    fn browse(
        self,
        kind: GesturePick,
        label: &'static str,
        icon: &'static str,
    ) -> impl IntoElement {
        let owner = Owner::current();
        button()
            .size(px(36.0))
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .rounded(RADIUS)
            .bg(SURFACE)
            .focus_visible(|s| s.border_1().border_color(ACCENT))
            .hover(|s| s.bg(HOVER))
            .accessibility_label(Some(label.into()))
            .tooltip(super::setting_tip(label))
            .disabled(self.busy)
            .on_press(move || {
                if self.busy.get_untracked() {
                    return;
                }
                let initial = self.value.get_untracked();
                self.busy.set(true);
                owner.run(|| {
                    drop(spawn(async move {
                        let answer = pick_for_gesture(kind, initial.clone()).await;
                        // Ignore a late selection after page disposal or a draft change.
                        if !self.busy.try_set(false) || self.value.try_get() != Some(initial) {
                            return;
                        }
                        match answer {
                            Ok(Some(path)) => self.choose(path),
                            Ok(None) => {}
                            Err(message) => self.error.set(message),
                        }
                    }))
                });
            })
            .child(
                svg(ImageSrc::svg_markup(icon))
                    .size(px(17.0))
                    .text_color(INK),
            )
    }

    fn programs(self) -> impl IntoElement {
        let label = "从运行中的程序选择";
        programs::picker(190.0, launcher::running_programs, |names| {
            names
                .into_iter()
                .map(|name| SelectItem::new(name.clone(), name))
                .collect()
        })
        .accessibility_label(Some(label.into()))
        .disabled(self.busy)
        .trigger(
            view()
                .w(px(46.0))
                .h(px(36.0))
                .flex_row()
                .window_drag(false)
                .items_center()
                .justify_center()
                .rounded(RADIUS)
                .bg(SURFACE)
                .focus_visible(|s| s.border_1().border_color(ACCENT))
                .hover(|s| s.bg(HOVER))
                .tooltip(super::setting_tip(label))
                .child(
                    svg(ImageSrc::svg_markup(icon!("app-window")))
                        .size(px(16.0))
                        .text_color(INK),
                )
                .child(
                    svg(ImageSrc::svg_markup(icon!("chevron-down")))
                        .size(px(14.0))
                        .text_color(MUTED),
                ),
        )
        .on_change(move |value: &Option<SharedString>| {
            if let Some(name) = value {
                self.choose(name.to_string());
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adding_to_a_process_list_normalizes_and_deduplicates_names() {
        let first = append_program("EDITOR.EXE；game.exe", "Game.EXE").unwrap();
        assert_eq!(first, "editor.exe, game.exe");
        assert_eq!(
            append_program(&first, "New.exe").unwrap(),
            "editor.exe, game.exe, new.exe"
        );
        assert!(append_program("bad/path", "app.exe").is_err());
        assert!(append_program("", "a,b.exe").is_err());
        let full = (0..64)
            .map(|i| format!("app{i}.exe"))
            .collect::<Vec<_>>()
            .join(", ");
        assert!(append_program(&full, "new.exe").is_err());
        assert_eq!(append_program(&full, "App4.exe").unwrap(), full);
    }
}
