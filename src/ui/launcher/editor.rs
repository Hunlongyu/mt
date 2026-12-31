use super::*;
use crate::platform::windows::launcher_picker;
use nsh_base::SelectItem;

mod item;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Form {
    Item(Option<usize>),
    Running(Option<usize>),
    Remove(usize),
    Group(Option<Id>),
    RemoveGroup(Id),
    Move(usize),
}

impl Launcher {
    pub(super) fn edit(self, form: Form) {
        self.cancel_drag();
        self.close_search();
        self.shell.editing.set(true);
        self.editor.set(Some(form));
    }

    pub(super) fn close_editor(self) {
        if self.editor.get_untracked().is_some() {
            self.editor.set(None);
            self.shell.editing.set(false);
        }
    }

    fn submit(self, form: Form, draft: item::Draft, destination: Id) -> Result<(), String> {
        let name = draft.name.get_untracked();
        match form {
            Form::Item(index) | Form::Running(index) => {
                let (path, options) = draft.values()?;
                let mut saved = None;
                self.catalog
                    .update(|c| saved = Some(c.save_with(index, &name, &path, options)));
                let slot = saved.unwrap()?;
                if index.is_none() {
                    let group = self.catalog.with_untracked(|c| c.active().name.clone());
                    self.shell
                        .notify(Panel::Launcher, format!("已添加到「{group}」"));
                }
                self.choose(slot.index, true);
            }
            Form::Remove(i) => self.catalog.update(|c| c.remove(i)),
            Form::Group(id) => {
                let mut result = Ok(());
                self.catalog.update(|c| result = c.save_group(id, &name));
                result?;
                if id.is_none() {
                    self.choose(0, true);
                }
            }
            Form::RemoveGroup(id) => {
                let mut focus = None;
                self.catalog.update(|c| focus = c.remove_group(id));
                if let Some(index) = focus {
                    self.choose(index, true);
                }
            }
            Form::Move(i) => self.transfer(
                self.catalog.with_untracked(|c| c.slot(i)),
                destination,
                None,
            ),
        }
        self.close_editor();
        Ok(())
    }
}

pub(super) fn window(ui: Launcher) -> impl IntoElement {
    dynamic(move || {
        let form = ui.editor.get()?;
        let mut attrs = frameless();
        attrs.resizable = Some(false);
        attrs.close_on_escape = Some(false);
        let (width, height) = match form {
            Form::Item(_) | Form::Running(_) => untracked(|| {
                let area = ui
                    .shell
                    .window(Panel::Launcher)
                    .and_then(|window| window.state())
                    .and_then(|s| s.display)
                    .and_then(desktop::display)
                    .map(|d| d.visible_bounds)
                    .or_else(work_area);
                area.map_or((486.0, 428.0), |b| {
                    (
                        (b.size.width.0 - 16.0).clamp(300.0, 486.0),
                        (b.size.height.0 - 16.0).clamp(230.0, 428.0),
                    )
                })
            }),
            Form::Group(_) => (370.0, 211.0),
            Form::Move(_) => (370.0, 186.0),
            _ => (370.0, 202.0),
        };
        Some(
            desktop::window()
                .id("launcher-editor")
                .title(launcher_picker::EDITOR)
                .parent("launcher")
                .kind(WindowKind::Dialog)
                .attributes(attrs)
                .modal(true)
                .default_size(size(px(width), px(height)))
                .default_position(WindowPosition::ParentCenter)
                .on_open_change(move |e| {
                    if !e.open {
                        ui.close_editor();
                    }
                })
                .content(move || content(ui, form)),
        )
    })
}

fn control(
    label: &'static str,
    value: Signal<String>,
    error: Signal<String>,
    first: bool,
) -> nsh_core::element::Input {
    let control = element_ref();
    if first {
        focus_on_open(control);
    }
    input()
        .label(label)
        .element_ref(&control)
        .h(px(36.0))
        .px(px(9.0))
        .rounded(RADIUS)
        .bg(CHROME)
        .text_color(INK)
        .text_size(px(13.0))
        .border_1()
        .border_color(LINE)
        .focus(|s| s.border_color(ACCENT))
        .max_length(if label == "名称" { 256 } else { 32767 })
        .auto_focus(first)
        .value(value)
        .on_change(move |s: &str| {
            value.set(s.to_owned());
            error.set(String::new());
        })
}

fn destination_picker(ui: Launcher, destination: Signal<Id>) -> impl IntoElement {
    let items = ui.catalog.with_untracked(|c| {
        c.groups
            .iter()
            .filter(|g| g.id != c.current && g.free().is_some())
            .map(|g| SelectItem::new(g.id.to_string(), g.name.clone()))
            .collect::<Vec<_>>()
    });
    crate::ui::menu_select(0.0)
        .items(items)
        .default_value(Some(destination.get_untracked().to_string().into()))
        .accessibility_label(Some("分类".into()))
        .trigger(
            view()
                .flex_row()
                .items_center()
                .window_drag(false)
                .h(px(36.0))
                .w_full()
                .px(px(9.0))
                .rounded(RADIUS)
                .border_1()
                .border_color(LINE)
                .bg(CHROME)
                .focus_visible(|s| s.border_color(ACCENT))
                .child(
                    text(move || {
                        ui.catalog.with(|c| {
                            c.group(destination.get())
                                .map(|g| g.name.clone())
                                .unwrap_or_default()
                        })
                    })
                    .truncate()
                    .flex_1(),
                )
                .child(glyph(icon!("chevron-down"), 16.0, MUTED)),
        )
        .on_change(move |value: &Option<SharedString>| {
            if let Some(id) = value.as_ref().and_then(|v| v.parse::<Id>().ok()) {
                destination.set(id);
            }
        })
}

fn content(ui: Launcher, form: Form) -> impl IntoElement {
    install_chrome();
    let error = signal(String::new());
    let (draft, editing, count, target) = ui.catalog.with_untracked(|catalog| {
        let app = match form {
            Form::Item(Some(i)) | Form::Remove(i) => catalog.item(catalog.slot(i)),
            _ => None,
        };
        let group = match form {
            Form::Group(Some(id)) | Form::RemoveGroup(id) => catalog.group(id),
            _ => None,
        };
        let name = signal(
            app.map(|a| a.title.clone())
                .or_else(|| group.map(|g| g.name.clone()))
                .unwrap_or_default(),
        );
        let draft = item::Draft::new(
            #[cfg(test)]
            ui.shell.in_memory(),
            app,
            name,
            error,
        );
        let target = if matches!(form, Form::Move(_)) {
            catalog
                .groups
                .iter()
                .find(|g| g.id != catalog.current && g.free().is_some())
                .map(|g| g.id)
                .unwrap_or(catalog.current)
        } else {
            catalog.current
        };
        let count = group.map_or(0, |g| g.slots.iter().flatten().count());
        (draft, app.is_some() || group.is_some(), count, target)
    });
    let name = draft.name;
    let destination = signal(target);
    let submit = move || {
        if !draft.picking.get_untracked()
            && let Err(message) = ui.submit(form, draft, destination.get_untracked())
        {
            error.set(message);
        }
    };
    on_key_with(
        "escape",
        KeyOptions {
            when: When::Always,
            ..Default::default()
        },
        move |_| {
            if !draft.picking.get_untracked() {
                ui.close_editor();
            }
        },
    );
    on_key_with(
        "enter",
        KeyOptions {
            when: When::Always,
            ..Default::default()
        },
        move |_| submit(),
    );

    let mut fields = view().flex_1().min_h(px(0.0)).gap(px(12.0));
    let (title, cancel, accept) = match form {
        Form::Item(_) | Form::Running(_) => {
            fields = fields.child(draft.fields(!matches!(form, Form::Running(_))));
            (
                if editing {
                    "编辑启动项"
                } else {
                    "添加启动项"
                },
                "取消",
                "保存",
            )
        }
        Form::Group(_) => {
            fields = fields.child(
                view()
                    .gap(px(5.0))
                    .child(text("名称").text_size(px(13.0)).text_color(MUTED))
                    .child(control("名称", name, error, true)),
            );
            (
                if editing {
                    "重命名分类"
                } else {
                    "新增分类"
                },
                "取消",
                "保存",
            )
        }
        Form::Remove(_) => {
            fields = fields
                .child(text(format!("移除「{}」？", name.get_untracked())).number_of_lines(2))
                .child(text("原文件会保留。").text_color(MUTED));
            ("删除启动项", "否", "是")
        }
        Form::RemoveGroup(_) => {
            fields = fields
                .child(text(format!("删除「{}」？", name.get_untracked())).number_of_lines(2));
            if count != 0 {
                fields = fields
                    .child(text(format!("{count} 个启动项将移到其他分类。")).text_color(MUTED));
            }
            ("删除分类", "取消", "删除")
        }
        Form::Move(_) => {
            fields = fields.child(destination_picker(ui, destination));
            ("移动到分类", "取消", "移动")
        }
    };

    let mut header = view()
        .flex_row()
        .items_center()
        .justify_between()
        .mb(px(18.0))
        .child(
            text(title)
                .text_size(px(18.0))
                .font_weight(FontWeight::SEMIBOLD),
        );
    if !editing && matches!(form, Form::Item(_) | Form::Running(_)) {
        header = header.child(draft.programs(ui, matches!(form, Form::Running(_))));
    }
    view()
        .flex_1()
        .bg(SURFACE)
        .text_color(INK)
        .font_family(FONT)
        .text_size(px(14.0))
        .p(px(24.0))
        .window_drag(true)
        .child(header)
        .child(fields)
        .child(when(
            move || !error.get().is_empty(),
            move || {
                text(move || error.get())
                    .text_size(px(12.0))
                    .text_color(DANGER)
            },
        ))
        .child(
            view()
                .flex_row()
                .justify_end()
                .gap(px(9.0))
                .h(px(33.0))
                .flex_shrink_0()
                .child(
                    button()
                        .disabled(draft.picking)
                        .rounded(RADIUS)
                        .bg(CHROME)
                        .w(px(74.0))
                        .cursor_pointer()
                        .items_center()
                        .justify_center()
                        .hover(|s| s.bg(HOVER))
                        .focus_visible(|s| s.border_1().border_color(ACCENT))
                        .on_press(move || ui.close_editor())
                        .child(text(cancel).text_size(px(13.0))),
                )
                .child(
                    button()
                        .disabled(draft.picking)
                        .rounded(RADIUS)
                        .bg(ACCENT)
                        .w(px(74.0))
                        .cursor_pointer()
                        .items_center()
                        .justify_center()
                        .hover(|s| s.opacity(0.9))
                        .focus_visible(|s| s.border_1().border_color(INK))
                        .on_press(submit)
                        .child(text(accept).text_size(px(13.0)).text_color(SURFACE)),
                ),
        )
}
