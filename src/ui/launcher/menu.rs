use super::runtime::Request;
use super::*;
use crate::platform::windows::launcher;
use editor::Form;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Popup {
    at: Point<Points>,
    target: Option<Target>,
    // Freeze the extra row while open so a refreshed window list cannot
    // shift "Edit" or "Run as administrator" under the pointer.
    open_again: Option<Id>,
    page: Page,
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Main,
    Effects,
    Manage(Option<usize>),
    Copy(usize),
}

#[derive(Clone, Copy)]
enum Info {
    Name,
    Path,
    Command,
}

impl Info {
    fn value(self, item: Item) -> String {
        match self {
            Self::Name => item.title,
            Self::Path => item.path,
            Self::Command => launcher::command(&item.path, &item.options.args),
        }
    }
}

#[derive(Clone, Copy)]
enum Action {
    Edit(Form),
    Insert(usize),
    Refresh(Option<usize>),
    Inspect,
    Open(usize),
    OpenAgain(usize),
    AlternatePrivilege(usize),
    Reveal(usize),
    Copy(usize, Info),
    Navigate(Page),
    Show(Panel),
    Search,
    SetEffect(HoverEffect),
}

use super::context_menu::Row;

impl HoverEffect {
    fn name(self) -> &'static str {
        match self {
            Self::Particles => "粒子",
            Self::Fill => "柔和底色",
        }
    }
}

impl Popup {
    fn rows(
        self,
        c: &Catalog,
        selected: HoverEffect,
        prefs: crate::clips::Prefs,
    ) -> Vec<Row<Action>> {
        use Action::*;
        if let Page::Manage(index) = self.page {
            let mut rows = Vec::new();
            if let Some(i) = index {
                rows.push(
                    Row::new(icon!("layers"), "移动到分类", "", Edit(Form::Move(i))).enabled(
                        c.groups
                            .iter()
                            .any(|g| g.id != c.current && g.free().is_some()),
                    ),
                );
                rows.push(Row::new(icon!("plus"), "在此插入空槽", "", Insert(i)));
                rows.push(Row::new(icon!("image"), "刷新此图标", "", Refresh(Some(i))));
            }
            rows.extend([
                Row::new(icon!("rotate-ccw"), "刷新全部图标", "", Refresh(None)),
                Row::new(icon!("search"), "检查失效项", "", Inspect),
                Row::new(icon!("arrow-left"), "返回", "", Navigate(Page::Main)).after_separator(),
            ]);
            return rows;
        }
        if let Page::Copy(i) = self.page {
            return vec![
                Row::new(icon!("text"), "复制名称", "", Copy(i, Info::Name)),
                Row::new(icon!("link"), "复制目标路径", "", Copy(i, Info::Path)),
                Row::new(
                    icon!("terminal"),
                    "复制完整命令",
                    "",
                    Copy(i, Info::Command),
                ),
                Row::new(icon!("arrow-left"), "返回", "", Navigate(Page::Main)).after_separator(),
            ];
        }
        if self.page == Page::Effects {
            let option = |effect: HoverEffect, icon| {
                let mark = if effect == selected {
                    icon!("check")
                } else {
                    icon
                };
                Row::new(mark, effect.name(), "", SetEffect(effect))
            };
            return vec![
                option(HoverEffect::Particles, icon!("star")),
                option(HoverEffect::Fill, icon!("layout-grid")),
                Row::new(icon!("arrow-left"), "返回", "", Navigate(Page::Main)).after_separator(),
            ];
        }
        let new_group = Edit(Form::Group(None));
        let slot = match self.target {
            Some(Target::Tab(id)) => {
                return vec![
                    Row::new(icon!("plus"), "新增分类", "", new_group),
                    Row::new(
                        icon!("pencil"),
                        "重命名分类",
                        "",
                        Edit(Form::Group(Some(id))),
                    ),
                    Row::new(
                        icon!("trash-2"),
                        "删除分类",
                        "",
                        Edit(Form::RemoveGroup(id)),
                    )
                    .enabled(c.groups.len() > 1),
                ];
            }
            Some(Target::Tile(i)) => {
                let Some(item) = c.item(c.slot(i)) else {
                    return self.empty_rows(Some(i), selected, prefs);
                };
                let mut rows = vec![Row::new(
                    icon!("external-link"),
                    if item.options.admin {
                        "打开（管理员）"
                    } else {
                        "打开"
                    },
                    "Enter",
                    Open(i),
                )];
                if self.open_again == Some(item.version) {
                    rows.push(Row::new(
                        icon!("app-window"),
                        "再打开一次",
                        "",
                        OpenAgain(i),
                    ));
                }
                rows.push(Row::new(
                    icon!("pencil"),
                    "编辑",
                    "F2",
                    Edit(Form::Item(Some(i))),
                ));
                if launcher::is_app(&item.path) {
                    let label = if item.options.admin {
                        "以普通权限打开"
                    } else {
                        "以管理员身份运行"
                    };
                    rows.push(Row::new(
                        icon!("shield-check"),
                        label,
                        "",
                        AlternatePrivilege(i),
                    ));
                }
                if matches!(launcher::parse(&item.path), Ok(launcher::Target::Path(_))) {
                    rows.push(Row::new(icon!("folder"), "打开所在位置", "", Reveal(i)));
                }
                rows.extend([
                    Row::new(icon!("copy"), "复制信息", "→", Navigate(Page::Copy(i))),
                    Row::new(
                        icon!("layers"),
                        "整理与图标",
                        "→",
                        Navigate(Page::Manage(Some(i))),
                    ),
                    Row::new(icon!("trash-2"), "删除", "Delete", Edit(Form::Remove(i)))
                        .after_separator(),
                ]);
                return rows;
            }
            None => c.active().free(),
        };
        self.empty_rows(slot, selected, prefs)
    }

    fn empty_rows(
        self,
        slot: Option<usize>,
        selected: HoverEffect,
        prefs: crate::clips::Prefs,
    ) -> Vec<Row<Action>> {
        use Action::*;
        let new_group = Edit(Form::Group(None));
        vec![
            Row::new(
                icon!("plus"),
                "添加启动项",
                "Insert",
                Edit(Form::Item(slot)),
            ),
            Row::new(
                icon!("app-window"),
                "从运行中的程序添加",
                "",
                Edit(Form::Running(slot)),
            ),
            Row::new(icon!("search"), "搜索所有分类", "Ctrl+F", Search),
            Row::new(icon!("folder"), "新增分类", "", new_group),
            Row::new(
                icon!("rotate-ccw"),
                "检查与刷新",
                "→",
                Navigate(Page::Manage(None)),
            ),
            Row::new(
                icon!("mouse-pointer-2"),
                "悬浮效果",
                selected.name(),
                Navigate(Page::Effects),
            ),
            Row::new(
                icon!("clipboard"),
                "剪贴板",
                prefs.hotkey,
                Show(Panel::Clipboard),
            )
            .enabled(prefs.enabled)
            .after_separator(),
            Row::new(icon!("settings"), "设置", "Ctrl+,", Show(Panel::Settings)),
        ]
    }
}

impl Launcher {
    pub(super) fn show_menu(self, target: Option<Target>, e: &ContextMenuEvent) {
        if self.shell.settings.get_untracked() {
            return;
        }
        self.cancel_drag();
        let open_again = if let Some(Target::Tile(i)) = target {
            self.choose(i, false);
            self.catalog.with_untracked(|c| {
                c.item(c.slot(i))
                    .filter(|item| self.icons.can_open_again(item))
                    .map(|item| item.version)
            })
        } else {
            None
        };
        self.menu_focus.set(0);
        self.menu.set(Some(Popup {
            at: e.page_position,
            target,
            open_again,
            page: Page::Main,
        }));
    }

    fn run(self, action: Action) {
        if !matches!(action, Action::Navigate(_)) {
            self.menu.set(None);
        }
        match action {
            Action::SetEffect(effect) => self.shell.hover_effect.set(effect),
            Action::Navigate(page) => {
                self.menu_focus.set(0);
                self.menu.update(|menu| {
                    if let Some(popup) = menu {
                        popup.page = page;
                    }
                });
            }
            Action::Open(i)
            | Action::OpenAgain(i)
            | Action::AlternatePrivilege(i)
            | Action::Reveal(i)
            | Action::Copy(i, _) => {
                if let Some(mut item) = self.catalog.with_untracked(|c| c.item(c.slot(i)).cloned())
                {
                    match action {
                        Action::OpenAgain(_) => self.request(Request::Open(
                            Box::new(item),
                            Vec::new(),
                            launcher::OpenMode::AlwaysLaunch,
                        )),
                        Action::AlternatePrivilege(_) => {
                            item.options.admin = !item.options.admin;
                            self.launch(item);
                        }
                        Action::Reveal(_) => self.request(Request::Reveal(item.path)),
                        Action::Copy(_, info) => self.request(Request::Copy(info.value(item))),
                        _ => self.launch(item),
                    }
                }
            }
            Action::Insert(i) => {
                self.catalog.update(|c| {
                    c.insert_blank(i);
                });
                self.choose(i, true);
            }
            Action::Refresh(index) => {
                let item =
                    index.and_then(|i| self.catalog.with_untracked(|c| c.item(c.slot(i)).cloned()));
                self.icons.reload(self, item.as_ref());
            }
            Action::Inspect => self.inspect_items(),
            Action::Search => self.open_search(""),
            Action::Show(panel) => {
                if panel == Panel::Settings {
                    self.close_search();
                }
                self.shell.summon(panel);
            }
            Action::Edit(form) => self.edit(form),
        }
    }

    pub(super) fn menu_key(self, key: &str) {
        let Some(popup) = self.menu.get_untracked() else {
            return;
        };
        if (key == "left" || key == "escape") && popup.page != Page::Main {
            self.run(Action::Navigate(Page::Main));
            return;
        }
        let rows = self.catalog.with_untracked(|c| {
            popup.rows(
                c,
                self.hover_effect.get_untracked(),
                self.shell.clips.prefs.get_untracked(),
            )
        });
        let navigation = key == "right";
        let key = if navigation { "enter" } else { key };
        if let Some(action) = context_menu::key(&rows, self.menu_focus, key, || self.menu.set(None))
            && (!navigation || matches!(action, Action::Navigate(_)))
        {
            self.run(action);
        }
    }
}

pub(super) fn popup(ui: Launcher) -> impl IntoElement {
    dynamic(move || {
        let popup = ui.menu.get()?;
        let rows = ui
            .catalog
            .with(|c| popup.rows(c, ui.hover_effect.get(), ui.shell.clips.prefs.get()));
        Some(context_menu::popup(
            popup.at,
            ui.size.get(),
            rows,
            ui.menu_focus,
            move |action| ui.run(action),
            move || ui.menu.set(None),
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_fields_keep_arguments_separate_and_privilege_out_of_the_command() {
        let mut catalog = Catalog::empty();
        let path = r"C:\My App\工具.exe";
        let slot = catalog
            .save_with(
                Some(0),
                "工具",
                path,
                model::Options {
                    args: r#"--name "hello world""#.into(),
                    work_dir: r"C:\Work".into(),
                    admin: true,
                    ..Default::default()
                },
            )
            .unwrap();
        let item = || catalog.item(slot).unwrap().clone();
        assert_eq!(Info::Name.value(item()), "工具");
        assert_eq!(Info::Path.value(item()), path);
        assert_eq!(
            Info::Command.value(item()),
            r#""C:\My App\工具.exe" --name "hello world""#
        );
    }
}
