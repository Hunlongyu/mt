use super::*;
use crate::platform::windows::{launcher, launcher_picker::Kind};
use model::Options;
use nsh_base::SelectEntry;
use std::path::{Component, Path, Prefix};

#[derive(Clone, Copy)]
pub(super) struct Draft {
    pub(super) name: Signal<String>,
    suggested: Stored<String>,
    pub(super) picking: Signal<bool>,
    path: Signal<String>,
    args: Signal<String>,
    work_dir: Signal<String>,
    icon: Signal<String>,
    admin: Signal<bool>,
    error: Signal<String>,
    #[cfg(test)]
    preview: bool,
}

impl Draft {
    pub(super) fn new(
        #[cfg(test)] preview: bool,
        app: Option<&Item>,
        name: Signal<String>,
        error: Signal<String>,
    ) -> Self {
        let options = app.map(|item| item.options.clone()).unwrap_or_default();
        Self {
            name,
            suggested: stored(String::new()),
            picking: signal(false),
            path: signal(app.map(|item| item.path.clone()).unwrap_or_default()),
            args: signal(options.args),
            work_dir: signal(options.work_dir),
            icon: signal(options.icon),
            admin: signal(options.admin),
            error,
            #[cfg(test)]
            preview,
        }
    }

    pub(super) fn values(self) -> Result<(String, Options), String> {
        if self.name.with_untracked(|s| s.trim().is_empty()) {
            return Err("请填写名称".into());
        }
        let path = self.path.get_untracked();
        if path.trim().is_empty() {
            return Err("请填写目标路径、网址或协议链接".into());
        }
        // Switching from a program to a document or URL must not carry an
        // elevation request or hidden application arguments into the entry.
        let mut options = Options {
            icon: self.icon.get_untracked().trim().to_owned(),
            ..Default::default()
        };
        let program = launcher::is_app(&path);
        if program {
            options.args = self.args.get_untracked();
            options.work_dir = self.work_dir.get_untracked().trim().to_owned();
            options.admin = self.admin.get_untracked();
        }
        #[cfg(test)]
        if self.preview && !program {
            return Ok((path, options));
        }
        launcher::validate_options(&path, &options.args, &options.work_dir, options.admin)?;
        #[cfg(test)]
        if self.preview {
            return Ok((path, options));
        }
        validate_icon(&options.icon)?;
        Ok((path, options))
    }

    fn choose_target(self, path: String, kind: Kind) {
        let previous = self.suggested.get();
        if self
            .name
            .with_untracked(|name| name.trim().is_empty() || *name == previous)
        {
            let name = suggested_name(&path, kind);
            self.suggested.replace(name.clone());
            self.name.set(name);
        }
        self.path.set(path);
        self.error.set(String::new());
    }

    pub(super) fn programs(self, ui: Launcher, open: bool) -> impl IntoElement {
        let label = "从运行中的程序添加";
        programs::picker(400.0, launcher::running_program_paths, move |paths| {
            let options = Options {
                args: self.args.get_untracked(),
                work_dir: self.work_dir.get_untracked(),
                ..Options::default()
            };
            ui.catalog
                .with_untracked(|c| c.unlisted_programs(paths, &options))
                .into_iter()
                .map(|path| {
                    let file = Path::new(&path)
                        .file_name()
                        .and_then(|v| v.to_str())
                        .unwrap_or(&path);
                    SelectItem::new(path.clone(), file.to_owned()).keywords([path])
                })
                .collect()
        })
        .accessibility_label(Some(label.into()))
        .disabled(self.picking)
        .align(Align::End)
        .offset(px(4.0))
        .default_open(open)
        .searchable(true)
        .search_placeholder(Some("搜索程序名或路径".into()))
        .search_accessibility_label(Some("搜索运行中的程序".into()))
        .search_style(|s| {
            s.h(px(34.0))
                .px_2()
                .bg(CHROME)
                .rounded(RADIUS)
                .text_size(px(13.0))
                .text_color(INK)
        })
        .empty(
            text("没有匹配的程序")
                .p_2()
                .text_size(px(13.0))
                .text_color(MUTED),
        )
        .trigger(
            view()
                .h(px(30.0))
                .px(px(6.0))
                .gap_1()
                .flex_row()
                .items_center()
                .window_drag(false)
                .rounded(RADIUS)
                .cursor_pointer()
                .bg(CHROME)
                .hover(|s| s.bg(HOVER))
                .focus_visible(|s| s.border_1().border_color(ACCENT))
                .child(glyph(icon!("app-window"), 16.0, INK))
                .child(text(label).text_size(px(13.0)))
                .child(glyph(icon!("chevron-down"), 14.0, MUTED)),
        )
        .render_item(|entry: &SelectEntry| {
            let mut row = view().flex_row().w(px(376.0)).gap_2().items_center().child(
                text(entry.title.to_string())
                    .text_size(px(13.0))
                    .max_w(px(164.0))
                    .truncate(),
            );
            if !entry.disabled {
                let path = entry.value.to_string();
                let directory = Path::new(&path)
                    .parent()
                    .and_then(Path::to_str)
                    .unwrap_or_default()
                    .to_owned();
                row = row.tooltip(tooltip(path)).child(
                    text(directory)
                        .flex_1()
                        .min_w(px(0.0))
                        .text_color(MUTED)
                        .text_size(px(12.0))
                        .truncate()
                        .text_overflow(nsh_core::EllipsizeMode::Middle),
                );
            }
            row
        })
        .on_change(move |value: &Option<SharedString>| {
            if let Some(path) = value {
                self.choose_target(path.to_string(), Kind::Target);
            }
        })
    }

    fn pick(self, kind: Kind) {
        #[cfg(test)]
        if self.preview {
            return;
        }
        if self.picking.get_untracked() {
            return;
        }
        let target = match kind {
            Kind::Target | Kind::Folder => self.path,
            Kind::WorkDir => self.work_dir,
            Kind::Icon => self.icon,
        };
        self.picking.set(true);
        self.error.set(String::new());
        drop(spawn(async move {
            let result = launcher_picker::pick(kind, target.get_untracked()).await;
            self.picking.set(false);
            match result {
                Ok(Some(path)) if matches!(kind, Kind::Target | Kind::Folder) => {
                    self.choose_target(path, kind);
                }
                Ok(Some(path)) => target.set(path),
                Ok(None) => {}
                Err(reason) => self.error.set(reason),
            }
        }));
    }

    fn browse(self, kind: Kind) -> impl IntoElement {
        let folder = kind == Kind::Folder;
        let browse = button()
            .w(px(if folder { 36.0 } else { 56.0 }))
            .h(px(36.0))
            .flex_shrink_0()
            .rounded(RADIUS)
            .disabled(move || self.picking.get());
        #[cfg(test)]
        let browse = if self.preview {
            browse.disabled(true).opacity(0.55_f32)
        } else {
            browse
        };
        browse
            .accessibility_label(Some(kind.title().into()))
            .tooltip(tooltip(kind.title()))
            .cursor_pointer()
            .bg(CHROME)
            .items_center()
            .justify_center()
            .hover(|s| s.bg(HOVER))
            .focus_visible(|s| s.border_1().border_color(ACCENT))
            .on_press(move || self.pick(kind))
            .child(if folder {
                glyph(icon!("folder"), 17.0, INK).into_element()
            } else {
                text("浏览").text_size(px(13.0)).into_element()
            })
    }

    fn row(
        self,
        label: &'static str,
        value: Signal<String>,
        hint: &'static str,
        pick: Option<Kind>,
    ) -> View {
        let mut input = control(label, value, self.error, false)
            .placeholder(hint)
            .flex_1()
            .min_w(px(0.0));
        if pick == Some(Kind::Target) {
            input = input.tooltip(tooltip(
                "支持程序、批处理脚本、文件、文件夹、网址和应用协议，如 steam://open/main",
            ));
        }
        let mut row = row(label).child(input);
        if let Some(kind) = pick {
            row = row.child(self.browse(kind));
            if kind == Kind::Target {
                row = row.child(self.browse(Kind::Folder));
            }
        }
        row
    }

    pub(super) fn fields(self, focus_name: bool) -> impl IntoElement {
        let app = computed(move || {
            self.path
                .with(|s| s.trim().is_empty() || launcher::is_app(s))
        });
        scroll().flex_1().min_h(px(0.0)).window_drag(false).child(
            view()
                .flex_shrink_0()
                .gap(px(12.0))
                .child(
                    row("名称").child(
                        control("名称", self.name, self.error, focus_name)
                            .placeholder("启动项名称")
                            .flex_1()
                            .min_w(px(0.0)),
                    ),
                )
                .child(self.row(
                    "路径或链接",
                    self.path,
                    "程序、脚本、文件、网址或协议",
                    Some(Kind::Target),
                ))
                .child(dynamic(move || {
                    if app.get() {
                        view()
                            .gap(px(12.0))
                            .child(self.row(
                                "启动参数",
                                self.args,
                                "可选，含空格的参数请加双引号",
                                None,
                            ))
                            .child(self.row(
                                "工作目录",
                                self.work_dir,
                                "使用默认工作目录",
                                Some(Kind::WorkDir),
                            ))
                    } else {
                        view()
                            .gap(px(12.0))
                            .child(inactive("启动参数"))
                            .child(inactive("工作目录"))
                    }
                }))
                .child(self.row("自定义图标", self.icon, "使用目标图标", Some(Kind::Icon)))
                .child(
                    view()
                        .flex_row()
                        .h(px(32.0))
                        .items_center()
                        .justify_between()
                        .opacity(move || if app.get() { 1.0_f32 } else { 0.55 })
                        .child(text("默认以管理员身份运行").text_size(px(13.0)))
                        .child(self.admin_switch(app)),
                ),
        )
    }

    fn admin_switch(self, app: Memo<bool>) -> impl IntoElement {
        let checked = move || app.get() && self.admin.get();
        crate::ui::switch_control("默认以管理员身份运行", checked, move |on| {
            self.admin.set(on);
            self.error.set(String::new());
        })
        .disabled(move || !app.get())
    }
}

fn row(label: &'static str) -> View {
    view()
        .flex_row()
        .h(px(36.0))
        .items_center()
        .gap(px(8.0))
        .child(
            text(label)
                .w(px(70.0))
                .text_size(px(13.0))
                .text_color(MUTED),
        )
}

fn inactive(label: &'static str) -> View {
    row(label).opacity(0.65_f32).child(
        text("仅用于程序、脚本及其快捷方式")
            .text_size(px(13.0))
            .text_color(MUTED)
            .truncate(),
    )
}

fn validate_icon(icon: &str) -> Result<(), String> {
    if icon.is_empty() {
        return Ok(());
    }
    let Ok(launcher::Target::Path(path)) = launcher::parse(icon) else {
        return Err("请填写本机图标文件路径".into());
    };
    if !matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
    {
        return Err("请选择本机图标文件".into());
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    if ![
        "ico", "exe", "dll", "lnk", "png", "jpg", "jpeg", "bmp", "webp",
    ]
    .iter()
    .any(|supported| ext.eq_ignore_ascii_case(supported))
    {
        return Err("请选择图标、程序、快捷方式或图片文件".into());
    }
    Ok(())
}

fn suggested_name(path: &str, kind: Kind) -> String {
    let path = Path::new(path);
    let name = if kind == Kind::Folder {
        path.file_name()
    } else {
        path.file_stem()
    };
    name.unwrap_or(path.as_os_str())
        .to_string_lossy()
        .chars()
        .take(256)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selecting_a_program_updates_automatic_names_but_keeps_a_custom_name() {
        let runtime = nsh_core::element::Runtime::default();
        let _entered = runtime.enter();
        let (owner, ()) = nsh_core::element::create_root(|| {
            let draft = Draft::new(
                true,
                None,
                signal(String::new()),
                signal("请填写名称".into()),
            );
            draft.choose_target(r"C:\应用\Viewer.2.exe".into(), Kind::Target);
            assert_eq!(draft.name.get(), "Viewer.2");
            assert!(draft.error.get().is_empty());
            draft.choose_target(r"D:\程序\Reader.exe".into(), Kind::Target);
            assert_eq!(draft.name.get(), "Reader");
            draft.name.set("常用阅读器".into());
            draft.choose_target(r"D:\工具\Viewer.exe".into(), Kind::Target);
            assert_eq!(draft.name.get(), "常用阅读器");
            assert_eq!(
                draft.values().unwrap(),
                (r"D:\工具\Viewer.exe".into(), Options::default())
            );
        });
        owner.dispose();
    }

    #[test]
    fn picker_names_keep_dotted_folders_and_strip_only_the_file_extension() {
        assert_eq!(
            suggested_name(r"C:\我的 程序\测试.1.lnk", Kind::Target),
            "测试.1"
        );
        assert_eq!(suggested_name(r"C:\工作\项目.1", Kind::Folder), "项目.1");
        assert_eq!(suggested_name(r"C:\", Kind::Folder), r"C:\");
    }

    #[test]
    fn custom_icons_accept_local_images_and_reject_web_or_remote_paths() {
        assert!(validate_icon("").is_ok());
        assert!(validate_icon(r"D:\图标\中文.WeBp").is_ok());
        assert!(validate_icon(r#""C:\Program Files\My App\Main.exe""#).is_ok());
        assert!(validate_icon(r"\\server\share\app.ico").is_err());
        assert!(validate_icon("https://example.org/icon.png").is_err());
        assert!(validate_icon("vscode://file/C:/icon.png").is_err());
        assert!(validate_icon(r"C:\文档\备忘.txt").is_err());
    }
}
