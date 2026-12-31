use super::*;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Popup {
    at: Point<Points>,
    clip: Option<usize>,
}

#[derive(Clone, Copy)]
enum Command {
    Confirm(usize, bool),
    Preview(usize),
    Open(usize),
    Edit(usize, Action),
    Search,
    Back,
    TogglePause,
    Help,
    Show(Panel),
}

use super::context_menu::Row;

impl Board {
    pub(super) fn open_menu(self, clip: Option<usize>, at: Point<Points>) {
        if !untracked(|| self.interactive()) {
            return;
        }
        self.stop_wheel();
        self.clear_preview();
        self.focus_list();
        if let Some(item) = clip {
            self.history.update(|h| h.selected = Some(item));
        }
        self.menu_focus.set(0);
        self.menu.set(Some(Popup { at, clip }));
    }

    fn menu_rows(self, popup: Popup) -> Vec<Row<Command>> {
        use Command::*;
        let Some(item) = popup.clip.and_then(|id| self.history.with(|h| h.clip(id))) else {
            let launcher = self.shell.launcher_data.activation.get();
            return vec![
                if self.history.with(History::searching) {
                    Row::new(icon!("arrow-left"), "退出搜索", "Esc", Back)
                } else {
                    Row::new(icon!("search"), "搜索历史内容", "Ctrl+F", Search)
                },
                if self.shell.clips.prefs.get().paused {
                    Row::new(icon!("play"), "恢复记录", "", TogglePause)
                } else {
                    Row::new(icon!("pause"), "暂停记录", "", TogglePause)
                },
                Row::new(icon!("keyboard"), "快捷键", "H", Help),
                Row::new(
                    icon!("layout-grid"),
                    "启动面板",
                    launcher.hotkey,
                    Show(Panel::Launcher),
                )
                .enabled(launcher.enabled)
                .after_separator(),
                Row::new(icon!("settings"), "设置", "S", Show(Panel::Settings)),
            ];
        };
        let id = item.id;
        let prefs = self.shell.clips.prefs.get();
        let mut rows = vec![Row::new(
            icon!("clipboard-paste"),
            if prefs.paste_on_confirm {
                "回贴"
            } else {
                "复制"
            },
            "Enter",
            Confirm(id, false),
        )];
        if !matches!(item.content, Content::Photo(_) | Content::Formats) {
            rows.push(Row::new(
                icon!("text"),
                if prefs.paste_on_confirm {
                    "纯文本回贴"
                } else {
                    "复制纯文本"
                },
                "Shift+Enter",
                Confirm(id, true),
            ));
        }
        if let Some(action) = item.open_action() {
            rows.push(Row::new(icon!("link"), action, prefs.open_key, Open(id)));
        }
        rows.push(Row::new(
            icon!("eye"),
            "预览",
            if prefs.space_preview { "Space" } else { "" },
            Preview(id),
        ));
        let edit = |icon, key, action| {
            Row::new(
                icon,
                card::action_label(action, &item),
                key,
                Edit(id, action),
            )
        };
        rows.extend([
            edit(icon!("star"), "F", Action::Favorite).after_separator(),
            edit(icon!("pin"), "T", Action::Pin),
            edit(icon!("trash-2"), "Delete", Action::Remove),
        ]);
        rows
    }

    fn execute(self, command: Command) {
        self.menu.set(None);
        if !untracked(|| self.interactive()) {
            return;
        }
        match command {
            Command::Confirm(id, plain) => self.confirm(id, plain),
            Command::Open(id) => self.open_target(id),
            Command::Preview(id) => self.show_preview(id),
            Command::Edit(id, action) => self.edit(id, action),
            Command::Search => self.start_search(),
            Command::Back => self.end_search(),
            Command::TogglePause => self
                .shell
                .clips
                .pause(self.shell, !self.shell.clips.prefs.get_untracked().paused),
            Command::Help => self.open_help(),
            Command::Show(panel) => self.shell.summon(panel),
        }
    }

    pub(super) fn menu_key(self, menu: Popup, key: &str) {
        let rows = self.menu_rows(menu);
        if let Some(command) =
            context_menu::key(&rows, self.menu_focus, key, || self.menu.set(None))
        {
            self.execute(command);
        }
    }

    pub(super) fn popup(self) -> impl IntoElement {
        dynamic(move || {
            let popup = self.menu.get()?;
            Some(context_menu::popup(
                popup.at,
                self.viewport.get(),
                self.menu_rows(popup),
                self.menu_focus,
                move |command| self.execute(command),
                move || self.menu.set(None),
            ))
        })
    }
}
