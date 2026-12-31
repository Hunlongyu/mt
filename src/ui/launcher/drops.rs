//! Hovering an OLE file offer can switch tabs. Only a drop adds or opens
//! files, using the target under the pointer at release.
use super::*;
use crate::platform::windows::launcher;
use std::path::PathBuf;

fn local_path(uri: &str) -> Option<PathBuf> {
    let url = url::Url::parse(uri).ok()?;
    if url.scheme() != "file" || url.query().is_some() || url.fragment().is_some() {
        return None;
    }
    let path = url.to_file_path().ok()?;
    (path.is_absolute() && path.to_str().is_some_and(|s| !s.contains('\0'))).then_some(path)
}

fn paths(uris: &[String]) -> Vec<PathBuf> {
    uris.iter().filter_map(|uri| local_path(uri)).collect()
}

fn hover_tab(catalog: &Catalog, entered: Option<Target>, hit: Option<Target>) -> Option<Id> {
    let Target::Tab(id) = entered? else {
        return None;
    };
    (entered == hit && catalog.current != id && catalog.position(id).is_some()).then_some(id)
}

fn summary(report: model::ImportReport, skipped: usize) -> String {
    let mut parts = vec![];
    if report.added != 0 {
        parts.push(format!("已添加 {} 项", report.added));
    }
    if report.duplicates != 0 {
        parts.push(format!("跳过 {} 项重复", report.duplicates));
    }
    let invalid = report.invalid + skipped;
    if invalid != 0 {
        parts.push(format!("{} 项无效", invalid));
    }
    parts.join("，")
}

impl Launcher {
    pub(super) fn drop_zone(self, view: View, destination: Option<Target>) -> View {
        #[cfg(test)]
        if self.shell.in_memory() {
            return view;
        }
        let view = view
            .on_file_drag_enter(move |event: &FileDragEvent| {
                self.leave_drop();
                if self.accepts_files() && event.uris.iter().any(|uri| local_path(uri).is_some()) {
                    self.drop_target.set(destination);
                    // A stationary drop may have no further pointer events.
                    if matches!(destination, Some(Target::Tab(_))) {
                        self.dwell_on_tab(destination);
                    }
                }
            })
            .on_file_drag_leave(move || {
                if self.drop_target.get_untracked() == destination {
                    self.leave_drop();
                }
            })
            .on_file_drop(move |event: &FileDropEvent| {
                if self.accepts_files() {
                    let target = event.page_position.map_or(destination, |p| self.hit(p));
                    self.drop_files(target, &event.uris);
                }
                self.leave_drop();
            });
        if !matches!(destination, Some(Target::Tab(_))) {
            return view;
        }
        // Use the OLE position, independent of normal hover and internal drags.
        view.on_file_drag_over(move |event: &MouseEvent| {
            if self.drop_target.get_untracked() == destination {
                self.dwell_on_tab(self.hit(event.page_position));
            }
        })
    }

    fn dwell_on_tab(self, hit: Option<Target>) {
        let hovered = move || {
            self.catalog
                .with_untracked(|c| hover_tab(c, self.drop_target.get_untracked(), hit))
        };
        let Some(id) = hovered() else {
            self.cancel_dwell();
            return;
        };
        // Movement within this tab must not restart the timer.
        if self.drop_tab_timer.with(|task| task.is_none()) {
            let task = set_timeout(Duration::from_millis(400), move || {
                self.drop_tab_timer.replace(None);
                if self.accepts_files() && hovered() == Some(id) {
                    self.switch(id, None);
                }
            });
            self.drop_tab_timer.replace(Some(task));
        }
    }

    fn cancel_dwell(self) {
        if let Some(task) = self.drop_tab_timer.replace(None) {
            task.cancel();
        }
    }

    pub(super) fn leave_drop(self) {
        self.cancel_dwell();
        self.drop_target.set(None);
    }

    fn accepts_files(self) -> bool {
        self.shell.launcher.get_untracked()
            && !self.shell.editing.get_untracked()
            && !self.shell.settings.get_untracked()
            && self.menu.get_untracked().is_none()
            && self.drag.get_untracked().is_none()
    }

    fn drop_files(self, target: Option<Target>, uris: &[String]) {
        self.shell.outside_press.set(None);
        self.shell.show(Panel::Launcher);
        self.close_search();
        self.cancel_drag();
        let files = paths(uris);
        let skipped = uris.len() - files.len();
        if files.is_empty() {
            self.shell.notify(Panel::Launcher, "请拖入本机文件或文件夹");
            return;
        }
        let start = match target {
            Some(Target::Tile(i)) => {
                if let Some(item) = self.catalog.with_untracked(|c| c.item(c.slot(i)).cloned()) {
                    if !launcher::is_app(&item.path) {
                        self.shell.notify(Panel::Launcher, "请拖到应用图标或空槽上");
                    } else if skipped != 0 {
                        self.shell
                            .notify(Panel::Launcher, "部分文件路径无效，已取消打开");
                    } else {
                        self.choose(i, true);
                        self.request(runtime::Request::Open(
                            Box::new(item),
                            files,
                            launcher::OpenMode::AlwaysLaunch,
                        ));
                    }
                    return;
                }
                Some(i)
            }
            Some(Target::Tab(id)) => {
                self.switch(id, None);
                None
            }
            None => None,
        };
        let mut report = model::ImportReport::default();
        self.catalog.update(|c| report = c.add_paths(start, &files));
        if let Some(slot) = report.first {
            self.choose(slot.index, true);
        }
        self.shell.notify(Panel::Launcher, summary(report, skipped));
    }

    pub(super) fn drop_hint(self) -> impl IntoElement {
        dynamic(move || {
            let target = self.drop_target.get()?;
            let label = self.catalog.with(|c| {
                Some(match target {
                    Target::Tile(i) => match c.item(c.slot(i)) {
                        Some(item) if launcher::is_app(&item.path) => {
                            format!("用「{}」打开", item.title)
                        }
                        Some(_) => "请拖到应用图标或空槽上".into(),
                        None => "松开添加启动项".into(),
                    },
                    Target::Tab(id) => format!("添加到「{}」", c.group(id)?.name),
                })
            })?;
            let above = match target {
                Target::Tile(i) => i >= self.shell.grid_shape.get().0 as usize * 2,
                Target::Tab(_) => true,
            };
            let hint = view()
                .absolute()
                .left(px(10.0))
                .right(px(10.0))
                .pointer_events(PointerEvents::None)
                .items_center();
            let hint = if above {
                hint.top(px(8.0))
            } else {
                hint.bottom(px(TAB_HEIGHT + 8.0))
            };
            Some(
                hint.child(
                    view()
                        .max_w_full()
                        .rounded(px(8.0))
                        .bg(CHROME)
                        .px_3()
                        .py_2()
                        .child(text(label).text_size(px(13.0)).text_color(INK).truncate()),
                ),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hover_only_switches_to_a_live_noncurrent_tab_still_under_the_pointer() {
        let catalog = Catalog::empty();
        let next = catalog.neighbor(1);
        let tab = Some(Target::Tab(next));
        let current = Some(Target::Tab(catalog.current));
        let tile = Some(Target::Tile(0));
        let removed = Some(Target::Tab(Id::MAX));
        assert_eq!(hover_tab(&catalog, tab, tab), Some(next));
        for (entered, hit) in [
            (None, tab),
            (tab, None),
            (current, current),
            (tab, current),
            (tab, tile),
            (tile, tile),
            (removed, removed),
        ] {
            assert_eq!(hover_tab(&catalog, entered, hit), None);
        }
    }

    #[test]
    fn non_file_offers_and_invalid_paths_cannot_arm_a_tab_hover() {
        for uri in [
            "",
            "https://example.org/a.exe",
            "file:///C:/a%00.exe",
            "file:///C:/a?b",
            "file:///C:/a#b",
        ] {
            assert!(local_path(uri).is_none());
        }
    }

    #[test]
    fn decode_multi_file_drop_only_once_in_source_order() {
        let paths = paths(&[
            "file:///C:/%E4%B8%AD%E6%96%87/A%20B%23.txt".into(),
            "https://example.org/a.exe".into(),
            "file:///C:/skipped%00.exe".into(),
            "file:///D:/100%2520/".into(),
        ]);
        assert_eq!(
            paths,
            [
                PathBuf::from(r"C:\中文\A B#.txt"),
                PathBuf::from(r"D:\100%20")
            ]
        );
    }
}
