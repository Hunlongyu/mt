use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    All,
    Global,
    Program,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Category {
    All,
    Window,
    Navigation,
    Edit,
    Media,
    Shortcut,
    Open,
    Other,
}

impl Category {
    fn of(action: Action) -> Self {
        use Action::*;
        match action {
            Minimize | ToggleMaximize | Maximize | Restore | CloseWindow => Self::Window,
            Bottom | Top | Back | Forward | Refresh | CloseTab | NewTab => Self::Navigation,
            Copy | Paste | Delete => Self::Edit,
            VolumeUp | VolumeDown | Mute | PlayPause => Self::Media,
            Shortcut => Self::Shortcut,
            Open | OpenDirectory => Self::Open,
            Cancel | NoOp => Self::Other,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Filter {
    scope: Signal<Scope>,
    category: Signal<Category>,
    query: Signal<String>,
}

impl Filter {
    pub(super) fn new() -> Self {
        Self {
            scope: signal(Scope::All),
            category: signal(Category::All),
            query: signal(String::new()),
        }
    }

    pub(super) fn reset(self) {
        self.scope.set(Scope::All);
        self.category.set(Category::All);
        self.query.set(String::new());
    }

    pub(super) fn predicate(self) -> impl Fn(&Rule) -> bool {
        let scope = self.scope.get();
        let category = self.category.get();
        let query = self.query.with(|q| q.trim().to_lowercase());
        move |rule| matches(rule, scope, category, &query)
    }

    pub(super) fn controls(self, reset_position: impl Fn() + Copy + 'static) -> View {
        view()
            .flex_shrink_0()
            .flex_row()
            .gap_2()
            .child(view().w(px(108.0)).child(picker(
                self.scope,
                "适用范围",
                &[
                    (Scope::All, "全部范围"),
                    (Scope::Global, "全局"),
                    (Scope::Program, "指定程序"),
                ],
                reset_position,
            )))
            .child(view().w(px(118.0)).child(picker(
                self.category,
                "动作分类",
                &[
                    (Category::All, "全部动作"),
                    (Category::Window, "窗口"),
                    (Category::Navigation, "导航与标签页"),
                    (Category::Edit, "编辑"),
                    (Category::Media, "音量与媒体"),
                    (Category::Shortcut, "快捷键"),
                    (Category::Open, "打开目标"),
                    (Category::Other, "其他"),
                ],
                reset_position,
            )))
            .child(
                input()
                    .flex_1()
                    .min_w(px(0.0))
                    .h(px(36.0))
                    .px_3()
                    .rounded(RADIUS)
                    .bg(SURFACE)
                    .text_color(INK)
                    .border_1()
                    .border_color(LINE)
                    .focus(|s| s.border_color(ACCENT))
                    .label("搜索手势规则")
                    .placeholder("搜索方向、动作或程序")
                    .value(self.query)
                    .on_change(move |q: &str| {
                        self.query.set(q.to_owned());
                        reset_position();
                    }),
            )
    }
}

fn matches(rule: &Rule, scope: Scope, category: Category, query: &str) -> bool {
    (scope == Scope::All || rule.process.is_empty() == (scope == Scope::Global))
        && (category == Category::All || category == Category::of(rule.action))
        && (query.is_empty()
            || rule.path.contains(query)
            || arrows(&rule.path).contains(query)
            || rule.action.label().contains(query)
            || rule.label().to_lowercase().contains(query)
            || rule.value.to_lowercase().contains(query)
            || rule.process.contains(query))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_intersects_scope_and_category() {
        let close = Rule::new("26", Action::CloseTab, "Chrome.exe").unwrap();
        for query in ["chrome", "关闭", "↓→", "26"] {
            assert!(matches(&close, Scope::Program, Category::Navigation, query));
        }
        assert!(!matches(&close, Scope::Global, Category::All, ""));
        assert!(!matches(&close, Scope::All, Category::Window, "chrome"));
    }
}
