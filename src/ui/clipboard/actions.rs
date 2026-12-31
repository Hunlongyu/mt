use super::*;

use crate::platform::windows::{BrowseInput, Foreground};
use nsh_core::keymap::{OverFocused, When};

fn open_keys() -> impl Iterator<Item = &'static str> {
    const LETTERS: &str = "abcdefghijklmnopqrstuvwxyz";
    crate::clips::OPEN_KEYS.bytes().map(|ch| {
        let idx = usize::from(ch - b'A');
        &LETTERS[idx..=idx]
    })
}

const KEYS: &[&str] = &[
    "escape",
    "ctrl+f",
    "/",
    "up",
    "down",
    "home",
    "end",
    "left",
    "right",
    "tab",
    "shift+tab",
    "enter",
    "shift+enter",
    "space",
    "ctrl+d",
    "ctrl+p",
    "shift+1",
    "shift+2",
    "shift+3",
    "shift+4",
    "shift+5",
    "d",
    "delete",
    "t",
    "f",
    "h",
    "s",
    "1",
    "2",
    "3",
    "4",
    "5",
];

#[cfg(test)]
#[test]
fn browse_keys_are_distinct_from_the_resident_shortcuts() {
    use nsh_core::desktop::Shortcut;
    let mut keys = std::collections::HashSet::new();
    for key in KEYS.iter().copied().chain(open_keys()).chain([
        "ctrl+,",
        hotkeys::CLIPBOARD,
        hotkeys::LAUNCHER,
    ]) {
        assert!(keys.insert(Shortcut::parse(key, false).unwrap()), "{key}");
    }
}

fn edit_action(key: &str) -> Option<Action> {
    match key {
        "f" | "ctrl+d" => Some(Action::Favorite),
        "t" | "ctrl+p" => Some(Action::Pin),
        "d" | "delete" => Some(Action::Remove),
        _ => None,
    }
}

#[test]
fn bookmark_shortcut_does_not_delete_the_record() {
    assert_eq!(edit_action("ctrl+d"), Some(Action::Favorite));
    assert_eq!(edit_action("ctrl+p"), Some(Action::Pin));
    assert_eq!(edit_action("d"), Some(Action::Remove));
}

fn repeats(key: &str) -> bool {
    matches!(key, "up" | "down" | "left" | "right")
}

const SHORTCUTS: [(&str, &str); 11] = [
    ("选择记录", "↑ / ↓"),
    ("回贴", "Enter"),
    ("纯文本回贴", "Shift + Enter"),
    ("确认前五条", "1 – 5"),
    ("切换类型", "← / →"),
    ("搜索", "Ctrl + F"),
    ("收藏", "F / Ctrl + D"),
    ("置顶", "T / Ctrl + P"),
    ("删除", "D / Delete"),
    ("按住预览", "Space"),
    ("滚动预览", "Ctrl + 滚轮 / 鼠标侧键"),
];

impl Board {
    pub(super) fn bind_keys(self) {
        // Arrow navigation, confirmation and Escape keep working while the
        // query has focus. Text editing and IME keep their other keys.
        for key in KEYS.iter().copied().chain(open_keys()) {
            let options = KeyOptions {
                when: match key {
                    "escape" | "ctrl+f" | "up" | "down" | "enter" | "shift+enter" => When::Always,
                    _ => When::NotEditing,
                },
                repeat: repeats(key),
                over_focused: OverFocused::Pointer,
                ..Default::default()
            };
            on_key_with(key, options, move |k| self.key(k));
        }

        // This effect owns both the temporary accelerators and the watcher.
        // NSH removes them on hide, search, or a switch to another panel.
        effect(move || {
            if !self.interactive() {
                return;
            }
            let Some(target) = self.shell.browsing.get() else {
                return;
            };
            let repeat = stored(None::<(&'static str, Instant)>);
            let prefs = self.shell.clips.prefs.get();
            let open = open_keys().find(|k| k.eq_ignore_ascii_case(&prefs.open_key));
            for key in KEYS
                .iter()
                .copied()
                .chain(["ctrl+,"])
                .chain(open)
                .filter(|k| *k != "space" || prefs.space_preview)
            {
                drop(desktop::register_global_shortcut(key, move || {
                    if !target.is_current() || self.shell.browsing.get_untracked() != Some(target) {
                        return;
                    }
                    repeat.replace(
                        repeats(key).then(|| (key, Instant::now() + Duration::from_millis(400))),
                    );
                    self.key(key);
                }));
            }
            let mut input = BrowseInput::new();
            let mut restoring = (!target.is_current()).then(Instant::now);
            drop(spawn(async move {
                loop {
                    timer(Duration::from_millis(16)).await;
                    // On leaving search, Windows can still report MT or no
                    // foreground for a few frames. Never wait on a third app.
                    let current = Foreground::capture();
                    if current.is_none()
                        && restoring
                            .is_some_and(|since| since.elapsed() < Duration::from_millis(120))
                    {
                        continue;
                    }
                    restoring = None;
                    if current != Some(target) || input.pressed_outside() {
                        self.shell.hide(Panel::Clipboard);
                        return;
                    }
                    // RegisterHotKey sends one press, without key-up or repeats.
                    if self.held.get() && !BrowseInput::held("space") {
                        self.clear_preview();
                    }
                    if let Some((key, next)) = repeat.get() {
                        let now = Instant::now();
                        if !BrowseInput::held(key) {
                            repeat.replace(None);
                        } else if now >= next {
                            repeat.replace(Some((key, now + Duration::from_millis(40))));
                            self.key(key);
                        }
                    }
                }
            }));
        });
    }

    fn key(self, key: &str) {
        if !untracked(|| self.interactive()) {
            return;
        }
        self.stop_wheel();
        if key == "ctrl+," {
            self.shell.show(Panel::Settings);
            return;
        }
        if let Some(menu) = self.menu.get_untracked() {
            self.menu_key(menu, key);
            return;
        }
        if self.help.get_untracked() {
            if matches!(key, "escape" | "enter" | "space") {
                self.close_help();
            }
            return;
        }
        let searching = self.history.with_untracked(History::searching);
        match key {
            "escape"
                if self.preview.get_untracked().is_some()
                    || self.requested_preview.get().is_some() =>
            {
                self.clear_preview()
            }
            "escape" if searching => self.end_search(),
            "escape" => self.shell.hide(Panel::Clipboard),
            "ctrl+f" | "/" => self.start_search(),
            "h" => self.open_help(),
            "s" => self.shell.show(Panel::Settings),
            "left" | "right" | "tab" | "shift+tab" if !searching => {
                self.cycle(matches!(key, "right" | "tab"))
            }
            "home" | "end" | "up" | "down" => {
                self.history.update(|h| {
                    let i = h.selected_index().unwrap_or_default();
                    h.select_index(match key {
                        "home" => 0,
                        "end" => usize::MAX,
                        "up" => i.saturating_sub(1),
                        _ => i + 1,
                    });
                });
                self.reveal_selected();
            }
            "1" | "2" | "3" | "4" | "5" | "shift+1" | "shift+2" | "shift+3" | "shift+4"
            | "shift+5" => {
                let index = usize::from(key.as_bytes()[key.len() - 1] - b'1');
                if let Some(item) = self
                    .history
                    .with_untracked(|h| h.visible().get(index).cloned())
                {
                    self.confirm(item.id, key.starts_with("shift+"));
                }
            }
            _ => {
                if let Some(id) = self.selected() {
                    match key {
                        "enter" | "shift+enter" => self.confirm(id, key == "shift+enter"),
                        "space" if self.shell.clips.prefs.get_untracked().space_preview => {
                            // Key up is delivered to the focused view, even if
                            // the first interaction after showing was Space.
                            self.focus_list();
                            self.held.replace(true);
                            self.show_preview(id);
                        }
                        key if !key.is_empty()
                            && key.eq_ignore_ascii_case(
                                &self.shell.clips.prefs.get_untracked().open_key,
                            ) =>
                        {
                            self.open_target(id)
                        }
                        _ => {
                            if let Some(action) = edit_action(key) {
                                self.edit(id, action)
                            }
                        }
                    }
                }
            }
        }
    }

    pub(super) fn open_target(self, id: usize) {
        if !untracked(|| self.interactive()) {
            return;
        }
        if self
            .history
            .with_untracked(|h| h.clip(id)?.open_action())
            .is_none()
        {
            return;
        }
        self.clear_preview();
        self.history.update(|h| h.selected = Some(id));
        if self.send(ClipCommand::Open(id)) {
            self.shell.hide(Panel::Clipboard);
        }
    }

    pub(super) fn confirm(self, id: usize, plain: bool) {
        if !untracked(|| self.interactive()) {
            return;
        }
        self.clear_preview();
        if self.history.with_untracked(|h| h.index(id).is_some()) {
            self.history.update(|h| h.selected = Some(id));
            self.write_selection(id, plain);
        }
    }

    fn write_selection(self, id: usize, plain: bool) {
        let prefs = self.shell.clips.prefs.get_untracked();
        if !prefs.enabled || self.writing.get() {
            return;
        }
        let sequence = crate::platform::windows::clipboard::confirmation_sequence();
        // An untargeted invocation is copy-only.
        let browsing = self.shell.browsing.get_untracked();
        let target = if prefs.paste_on_confirm {
            browsing.or(self.return_target.get())
        } else {
            None
        };
        if let Some(target) = target
            && !target.is_current()
            && (browsing.is_some() || !target.request_resume())
        {
            self.shell
                .notify(Panel::Clipboard, "原窗口已切换，已取消回贴");
            return;
        }
        self.writing.replace(true);
        self.return_target.replace(None);
        self.shell.hide(Panel::Clipboard);
        let at = Instant::now();
        self.owner.run(|| {
            drop(spawn(async move {
                // Release the panel's temporary accelerators before Ctrl+V.
                timer(Duration::from_millis(30)).await;
                if let Some(target) = target {
                    while !target.is_current()
                        && Foreground::capture().is_none()
                        && at.elapsed() < Duration::from_millis(150)
                    {
                        timer(Duration::from_millis(12)).await;
                    }
                    if !target.is_current() || self.shell.clipboard.get_untracked() {
                        self.writing.replace(false);
                        self.shell.feedback("原窗口已切换，已取消回贴");
                        return;
                    }
                }
                if !self.send(ClipCommand::Confirm {
                    id,
                    plain,
                    target,
                    at,
                    sequence,
                }) {
                    self.writing.replace(false);
                }
            }))
        });
    }

    pub(super) fn edit(self, id: usize, action: Action) {
        if !untracked(|| self.interactive()) {
            return;
        }
        self.stop_wheel();
        self.clear_preview();
        self.focus_list();
        animate_rows(210);
        self.send(ClipCommand::Edit(id, action));
    }

    pub(super) fn open_help(self) {
        self.clear_preview();
        self.focus_list();
        self.help.set(true);
    }

    fn close_help(self) {
        self.help.set(false);
        if untracked(|| self.interactive()) && self.history.with_untracked(History::searching) {
            self.input.focus();
        } else {
            self.focus_list();
        }
    }

    pub(super) fn help_content(self) -> impl IntoElement {
        let prefs = self.shell.clips.prefs.get_untracked();
        let mut keys = SHORTCUTS;
        if !prefs.paste_on_confirm {
            keys[1].0 = "复制";
            keys[2].0 = "复制纯文本";
        }
        let keys = keys
            .into_iter()
            .filter(move |(_, key)| prefs.space_preview || *key != "Space");
        let entrance = nsh_core::element::motion().entering(reveal());
        view()
            .absolute()
            .inset(px(0.0))
            .p(px(10.0))
            .justify_center()
            .bg(INK.opacity(0.24))
            .on_context_menu(|_: &ContextMenuEvent| {})
            .child(
                scroll()
                    .max_h_full()
                    .scrollbar(false)
                    .rounded(px(8.0))
                    .bg(SURFACE)
                    .bind_motion(&entrance)
                    .child(
                        view()
                            .p(px(22.0))
                            .child(
                                text("剪贴板快捷键")
                                    .text_size(px(18.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .mb(px(18.0)),
                            )
                            .children(keys.map(|(label, key)| {
                                view()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .h(px(36.0))
                                    .px(px(2.0))
                                    .border_b(px(1.0))
                                    .border_color(LINE)
                                    .child(text(label))
                                    .child(text(key).text_size(px(12.0)).text_color(MUTED))
                            }))
                            .child(
                                view().flex_row().justify_end().mt(px(22.0)).child(
                                    button()
                                        .w(px(74.0))
                                        .h(px(32.0))
                                        .items_center()
                                        .justify_center()
                                        .rounded(RADIUS)
                                        .cursor_pointer()
                                        .bg(ACCENT)
                                        .text_color(SURFACE)
                                        .hover(|s| s.opacity(0.94))
                                        .on_press(move || self.close_help())
                                        .child(text("关闭").text_size(px(13.0))),
                                ),
                            ),
                    ),
            )
    }
}
