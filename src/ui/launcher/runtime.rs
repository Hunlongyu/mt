//! Only owned snapshots cross the persistence and Windows Shell boundaries.
use super::*;
use crate::platform::windows::launcher::OpenMode;
use crate::ui::activation::Activation;
use model::storage::{State, Store, Theme};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    thread,
};
use tokio::sync::{mpsc as events, oneshot};

type Revision = u64;
type Saved = (Revision, Result<(), String>);

enum Selection {
    Cancel,
    Exported,
    Import(Box<State>),
}

async fn select_config(export: bool, snapshot: State) -> Result<Selection, String> {
    let dialog = crate::platform::windows::launcher_picker::ConfigDialog::current().await?;
    let (send, rx) = oneshot::channel();
    thread::Builder::new().name("mt-launcher-config".into()).spawn(move || {
        let result=(|| {
            let Some(path)=dialog.select(export)? else {return Ok(Selection::Cancel)};
            let path=std::path::Path::new(&path);
            if export {
                snapshot.export(path)?;
                return Ok(Selection::Exported);
            }
            let next=State::import(path)?;
            let count=next.catalog.groups.iter().flat_map(|g|g.slots.iter().flatten()).count();
            let site=if next.favicons {"\n网站图标已开启，MT 将向配置中的站点请求图标。"}else{""};
            let summary=format!("导入 {} 个分类、{count} 个启动项及面板设置？\n\n当前配置将先备份再替换，设置窗口将关闭。配置可能包含脚本、协议和管理员启动选项，请只导入可信文件。导入不会运行任何启动项。{site}",next.catalog.groups.len());
            if !dialog.confirm(&summary) {return Ok(Selection::Cancel);}
            Ok(Selection::Import(Box::new(next)))
        })();
        let _=send.send(result);
    }).map_err(|_|"无法启动配置文件选择器")?;
    rx.await.map_err(|_| "配置操作已中断")?
}

pub(in crate::ui) struct SettingsChange {
    pub theme: Appearance,
    pub opacity: u8,
    pub hover: HoverEffect,
    pub tab_animation: TabAnimation,
    pub tab_speed: TabSpeed,
    pub grid: Option<(u16, u16)>,
    pub activation: Activation,
    pub favicons: bool,
}

type Receipt = oneshot::Receiver<Result<State, String>>;

enum Write {
    Auto(Revision),
    Explicit {
        import: bool,
        reply: oneshot::Sender<Result<State, String>>,
    },
}

struct Job {
    state: State,
    write: Write,
    due: Option<Instant>,
}

struct Writer {
    wake: Option<mpsc::SyncSender<()>>,
    pending: Arc<Mutex<VecDeque<Job>>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Writer {
    fn start(mut store: Store, finished: events::UnboundedSender<Saved>) -> Result<Self, String> {
        let (wake, jobs) = mpsc::sync_channel(1);
        let pending = Arc::new(Mutex::new(VecDeque::<Job>::new()));
        let queue = Arc::clone(&pending);
        let thread = thread::Builder::new()
            .name("mt-launcher-save".into())
            .spawn(move || {
                let mut stopping = false;
                loop {
                    let mut queue = queue.lock().unwrap();
                    let Some(first) = queue.front() else {
                        drop(queue);
                        if stopping {
                            break;
                        }
                        stopping = jobs.recv().is_err();
                        continue;
                    };
                    if !stopping
                        && queue.len() == 1
                        && let Some(wait) = first
                            .due
                            .and_then(|d| d.checked_duration_since(Instant::now()))
                    {
                        drop(queue);
                        stopping = matches!(
                            jobs.recv_timeout(wait),
                            Err(mpsc::RecvTimeoutError::Disconnected)
                        );
                        continue;
                    }
                    let Job { state, write, .. } = queue.pop_front().unwrap();
                    drop(queue);
                    match write {
                        Write::Auto(revision) => {
                            let _ = finished.send((revision, store.save(&state)));
                        }
                        Write::Explicit { import, reply } => {
                            let result = if import {
                                store.save_import(&state)
                            } else {
                                store.save(&state)
                            };
                            let _ = reply.send(result.map(|()| state));
                        }
                    }
                }
            })
            .map_err(|_| "无法启动面板保存服务")?;
        Ok(Self {
            wake: Some(wake),
            pending,
            thread: Some(thread),
        })
    }

    fn send(&self, revision: Revision, state: State, navigation: bool) -> Result<(), String> {
        self.enqueue(Job {
            state,
            write: Write::Auto(revision),
            due: navigation.then(|| Instant::now() + Duration::from_millis(180)),
        })
    }

    fn commit(&self, state: State, import: bool) -> Result<Receipt, String> {
        let (reply, receipt) = oneshot::channel();
        self.enqueue(Job {
            state,
            write: Write::Explicit { import, reply },
            due: None,
        })?;
        Ok(receipt)
    }

    fn enqueue(&self, mut job: Job) -> Result<(), String> {
        let mut queue = self.pending.lock().unwrap();
        // Only adjacent autosaves can supersede one another. A pending edit
        // must not be deferred by scrolling, or lost on a failed explicit save.
        if matches!(job.write, Write::Auto(_))
            && let Some(last) = queue.back()
            && matches!(last.write, Write::Auto(_))
        {
            if last.due.is_none() {
                job.due = None;
            }
            queue.pop_back();
        }
        queue.push_back(job);
        drop(queue);
        self.notify()
    }

    fn flush_navigation(&self) {
        if let Some(last) = self.pending.lock().unwrap().back_mut()
            && last.due.take().is_some()
        {
            let _ = self.notify();
        }
    }

    fn notify(&self) -> Result<(), String> {
        match self.wake.as_ref().expect("active writer").try_send(()) {
            Ok(()) | Err(mpsc::TrySendError::Full(_)) => Ok(()),
            Err(mpsc::TrySendError::Disconnected(_)) => Err("启动面板保存服务已停止".into()),
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        // Disconnect first so an immediate exit after an edit drains the final state.
        self.wake.take();
        if let Some(worker) = self.thread.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
#[test]
fn scrolling_coalesces_and_flushes_on_hide_and_exit() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut state) = Store::load(dir.path()).unwrap();
    let (tx, mut rx) = events::unbounded_channel();
    let writer = Writer::start(store, tx).unwrap();
    for i in 1..=50 {
        state.catalog.current = state.catalog.neighbor(1);
        writer.send(i, state.clone(), true).unwrap();
    }
    writer.flush_navigation();
    assert_eq!(rx.blocking_recv().unwrap(), (50, Ok(())));
    assert_eq!(Store::load(dir.path()).unwrap().1, state);
    state.catalog.current = state.catalog.neighbor(1);
    writer.send(51, state.clone(), true).unwrap();
    drop(writer);
    assert_eq!(rx.blocking_recv().unwrap(), (51, Ok(())));
    assert!(rx.try_recv().is_err());
    assert_eq!(Store::load(dir.path()).unwrap().1, state);
}

#[cfg(test)]
#[test]
fn explicit_save_reports_failure_and_retries_without_losing_edits() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut state) = Store::load(dir.path()).unwrap();
    let (tx, mut rx) = events::unbounded_channel();
    let writer = Writer::start(store, tx).unwrap();
    state.catalog.current = state.catalog.neighbor(1);
    let lock = std::fs::File::create(dir.path().join("launcher-rust.lock")).unwrap();
    lock.lock().unwrap();
    writer.send(1, state.clone(), true).unwrap();
    let mut change = state.clone();
    change.opacity = 66;
    change.tab_speed = TabSpeed::Normal;
    let failed = writer.commit(change.clone(), false).unwrap();
    assert!(failed.blocking_recv().unwrap().is_err());
    assert!(rx.blocking_recv().unwrap().1.is_err());
    let unchanged = Store::load(dir.path()).unwrap().1;
    assert_ne!(unchanged.opacity, 66);
    assert_eq!(unchanged.tab_speed, TabSpeed::Half);
    drop(lock);
    let saved = writer.commit(change.clone(), false).unwrap();
    assert_eq!(saved.blocking_recv().unwrap().unwrap(), change);
    assert_eq!(Store::load(dir.path()).unwrap().1, change);
    std::fs::write(dir.path().join("launcher-rust.json"), b"external").unwrap();
    assert!(
        writer
            .commit(state, false)
            .unwrap()
            .blocking_recv()
            .unwrap()
            .is_err()
    );
    assert_eq!(
        std::fs::read(dir.path().join("launcher-rust.json")).unwrap(),
        b"external"
    );
}

#[cfg(test)]
#[test]
fn closing_the_writer_commits_the_latest_layout_and_preferences() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut state) = Store::load(dir.path()).unwrap();
    let (tx, mut rx) = events::unbounded_channel();
    let writer = Writer::start(store, tx).unwrap();
    state
        .catalog
        .save(Some(7), "测试文件", r"C:\demo.txt")
        .unwrap();
    for revision in 1..=60 {
        state.opacity = 30 + revision as u8;
        state.catalog.current = state.catalog.neighbor(1);
        writer.send(revision, state.clone(), false).unwrap();
    }
    state.theme = Theme::Dark;
    state.hover = HoverEffect::Fill;
    state.catalog.fit((4, 6), (3, 3));
    writer.send(61, state.clone(), false).unwrap();
    drop(writer);
    let mut final_revision = 0;
    while let Ok((revision, result)) = rx.try_recv() {
        result.unwrap();
        final_revision = revision;
    }
    assert_eq!(final_revision, 61);
    assert_eq!(Store::load(dir.path()).unwrap().1, state);
}

#[test]
fn importing_legacy_slots_and_dragging_one_edge_preserves_the_other_axis() {
    let runtime = nsh_core::element::Runtime::default();
    let _entered = runtime.enter();
    let (owner, shell) = nsh_core::element::create_root(|| Shell::new(Ok(None)));
    let data = shell.launcher_data;
    let mut imported = data.snapshot();
    imported.tab_animation = TabAnimation::Fade;
    imported.tab_speed = TabSpeed::ThreeQuarters;
    imported.catalog.fit((3, 5), (4, 7));
    data.install(shell, imported.clone(), 0, true);
    assert_eq!(data.snapshot(), imported);
    assert_eq!(shell.grid_shape.get(), (4, 7));

    data.focus.set(7);
    data.resize_edges(launcher_resize::GridResize {
        cols: Some(5),
        rows: None,
    });
    assert_eq!(data.focus.get(), 8);
    assert_eq!(shell.grid_shape.get(), (5, 7));
    assert_eq!(data.snapshot().catalog.configured(), (5, 7));
    data.resize_edges(launcher_resize::GridResize {
        cols: None,
        rows: Some(6),
    });
    assert_eq!(shell.grid_shape.get(), (5, 6));
    assert_eq!(data.snapshot().catalog.configured(), (5, 6));
    let saved = data.snapshot().catalog;
    let original = Catalog::sample();
    assert_eq!(saved.groups.len(), original.groups.len());
    for (old, new) in original.groups.iter().zip(&saved.groups) {
        for (before, after) in old
            .slots
            .as_chunks::<4>()
            .0
            .iter()
            .zip(new.slots.as_chunks::<5>().0)
        {
            assert_eq!(before, &after[..4]);
            assert!(after[4].is_none());
        }
    }
    owner.dispose();
}

#[derive(Clone, Copy)]
pub(in crate::ui) struct Data {
    pub(super) catalog: Signal<Catalog>,
    pub(super) focus: Signal<usize>,
    pub(in crate::ui) hover: Signal<HoverEffect>,
    pub(in crate::ui) tab_animation: Signal<TabAnimation>,
    pub(in crate::ui) tab_speed: Signal<TabSpeed>,
    pub(in crate::ui) theme: Signal<Appearance>,
    pub(in crate::ui) opacity: Signal<u8>,
    pub(in crate::ui) activation: Signal<Activation>,
    pub(in crate::ui) favicons: Signal<bool>,
    navigation: Stored<bool>,
    published: Stored<Option<State>>,
    transfer_busy: Signal<bool>,
    settled: Stored<Revision>,
    load_error: Stored<Option<String>>,
    save_error: Signal<Option<String>>,
    writer: Stored<Option<Writer>>,
    revision: Stored<Revision>,
}

fn theme(appearance: Appearance) -> Theme {
    match appearance {
        Appearance::Light => Theme::Light,
        Appearance::Dark => Theme::Dark,
        Appearance::System => Theme::System,
    }
}

impl Data {
    pub(in crate::ui) fn new(root: Result<Option<PathBuf>, String>) -> Self {
        let missing_root = matches!(root, Ok(None));
        let (finished, mut events) = events::unbounded_channel();
        let loaded = root.and_then(|path| match path {
            Some(root) => {
                let (store, state) = Store::load(&root)?;
                Ok((Some(Writer::start(store, finished)?), state))
            }
            #[cfg(not(test))]
            None => Err("没有可用的数据目录，已停用启动面板".to_owned()),
            #[cfg(test)]
            None => Ok((
                None,
                State {
                    catalog: Catalog::sample(),
                    theme: Theme::System,
                    hover: HoverEffect::Particles,
                    tab_animation: TabAnimation::default(),
                    tab_speed: TabSpeed::default(),
                    opacity: 95,
                    activation: Activation::default(),
                    favicons: false,
                },
            )),
        });
        let (writer, state, error) = match loaded {
            Ok((writer, state)) => (writer, state, None),
            Err(message) => (
                None,
                State {
                    catalog: Catalog::empty(),
                    theme: Theme::System,
                    hover: HoverEffect::Particles,
                    tab_animation: TabAnimation::default(),
                    tab_speed: TabSpeed::default(),
                    opacity: 95,
                    activation: Activation {
                        enabled: !missing_root,
                        ..Activation::default()
                    },
                    favicons: false,
                },
                Some(message),
            ),
        };
        let enabled = writer.is_some();
        let data = Self {
            catalog: signal(state.catalog),
            focus: signal(0),
            theme: signal(match state.theme {
                Theme::System => Appearance::System,
                Theme::Light => Appearance::Light,
                Theme::Dark => Appearance::Dark,
            }),
            hover: signal(state.hover),
            tab_animation: signal(state.tab_animation),
            tab_speed: signal(state.tab_speed),
            opacity: signal(state.opacity),
            navigation: stored(false),
            published: stored(None),
            activation: signal(state.activation),
            favicons: signal(state.favicons),
            transfer_busy: signal(false),
            settled: stored(0),
            load_error: stored(error),
            save_error: signal(None),
            writer: stored(writer),
            revision: stored(0),
        };
        if enabled {
            let first = std::cell::Cell::new(true);
            effect(move || {
                let state = data.snapshot();
                let navigation = data.navigation.replace(false);
                if !first.replace(false) && data.published.replace(None).as_ref() != Some(&state) {
                    data.save(state, navigation);
                }
            });
            drop(spawn(async move {
                while let Some((revision, result)) = events.recv().await {
                    if revision == data.revision.get() {
                        data.settled.replace(revision);
                        data.save_error.set(result.err());
                    }
                }
            }));
        }
        data
    }

    pub(in crate::ui) fn transferring(self) -> bool {
        self.transfer_busy.get()
    }

    pub(in crate::ui) fn unsaved(self) -> bool {
        self.revision.get() != self.settled.get() || self.save_error.get_untracked().is_some()
    }

    pub(in crate::ui) fn transfer(self, shell: Shell, export: bool) {
        self.flush_navigation();
        if shell.in_memory() || self.load_error().is_some() || self.transfer_busy.get_untracked() {
            shell.notify(Panel::Settings, "当前无法导入或导出，请稍后重试");
            return;
        }
        let revision = self.revision.get();
        if !export && self.unsaved() {
            shell.notify(Panel::Settings, "当前更改尚未保存，请稍后重试");
            return;
        }
        let snapshot = untracked(|| self.snapshot());
        self.transfer_busy.set(true);
        drop(spawn(async move {
            let result = select_config(export, snapshot).await;
            self.transfer_busy.set(false);
            match result {
                Err(error) => shell.notify(Panel::Settings, error),
                Ok(Selection::Cancel) => {}
                Ok(Selection::Exported) => shell.notify(Panel::Settings, "已导出启动面板配置"),
                Ok(Selection::Import(state)) => {
                    if !shell.settings.get_untracked() || self.revision.get() != revision {
                        shell.notify(Panel::Settings, "当前配置已变化，请重新导入");
                        return;
                    }
                    if state
                        .activation
                        .conflicts(&shell.clips.prefs.get_untracked())
                    {
                        shell.notify(Panel::Settings, "导入的快捷键与剪贴板冲突，已取消");
                        return;
                    }
                    if screen::conflicts(
                        &shell.lock.saved.get_untracked(),
                        state.activation.enabled,
                        &state.activation.hotkey,
                    ) {
                        shell.notify(Panel::Settings, "导入的快捷键与锁屏冲突，已取消");
                        return;
                    }
                    self.transfer_busy.set(true);
                    let result = self.persist(*state, true).await;
                    self.transfer_busy.set(false);
                    match result {
                        Ok(import) => self.install(shell, import, 0, true),
                        Err(error) => shell.notify(Panel::Settings, format!("导入失败，{error}")),
                    }
                }
            }
        }));
    }

    fn persist(self, state: State, import: bool) -> impl Future<Output = Result<State, String>> {
        // Capture the revision and enqueue in the same UI turn as the draft.
        // A completed external launch may change statistics before the first poll.
        let revision = self.revision.get();
        let receipt = self.writer.with(|writer| {
            writer
                .as_ref()
                .ok_or("启动面板保存服务不可用")?
                .commit(state, import)
        });
        async move {
            let state = receipt?.await.map_err(|_| "启动面板保存已中断")??;
            if self.revision.get() != revision {
                return Err("布局已更改，请重试".into());
            }
            // Invalidate any older autosave completion still in the UI queue.
            let next = revision.wrapping_add(1);
            self.revision.replace(next);
            self.settled.replace(next);
            self.save_error.set(None);
            Ok(state)
        }
    }

    pub(in crate::ui) fn save_settings(
        self,
        shell: Shell,
        change: SettingsChange,
        done: impl FnOnce(Result<(), String>) + 'static,
    ) {
        let mut focus = self.focus.get_untracked();
        let mut catalog = self.catalog.get_untracked();
        if let Some(shape) = change.grid
            && shape != catalog.shape()
        {
            focus = catalog.resize_with_focus(shape, focus);
        }
        let state = State {
            catalog,
            activation: change.activation,
            favicons: change.favicons,
            hover: change.hover,
            tab_animation: change.tab_animation,
            tab_speed: change.tab_speed,
            opacity: change.opacity,
            theme: theme(change.theme),
        };
        if shell.in_memory() {
            self.install(shell, state, focus, false);
            done(Ok(()));
            return;
        }
        self.transfer_busy.set(true);
        let receipt = self.persist(state, false);
        drop(spawn(async move {
            let result = receipt.await;
            self.transfer_busy.set(false);
            done(result.map(|state| self.install(shell, state, focus, false)));
        }));
    }

    fn install(self, shell: Shell, state: State, focus: usize, import: bool) {
        let shape = state.catalog.shape();
        let resize = import || shape != self.catalog.with_untracked(Catalog::shape);
        // Ignore only the exact echo of a snapshot already committed by the writer.
        self.published.replace(Some(state.clone()));
        batch(|| {
            if import {
                shell.hide(Panel::Settings);
                shell.launcher.set(false);
            }
            self.activation.set(state.activation);
            self.favicons.set(state.favicons);
            self.hover.set(state.hover);
            self.tab_animation.set(state.tab_animation);
            self.tab_speed.set(state.tab_speed);
            self.opacity.set(state.opacity);
            self.theme.set(match state.theme {
                Theme::System => Appearance::System,
                Theme::Light => Appearance::Light,
                Theme::Dark => Appearance::Dark,
            });
            self.catalog.set(state.catalog);
            self.focus.set(focus);
            if resize {
                shell.fit_launcher_window(shape.0, shape.1);
            }
        });
        if import {
            shell.notify(Panel::Settings, "已导入启动面板配置");
        }
    }

    fn snapshot(self) -> State {
        State {
            catalog: self.catalog.get(),
            activation: self.activation.get(),
            favicons: self.favicons.get(),
            theme: theme(self.theme.get()),
            hover: self.hover.get(),
            tab_animation: self.tab_animation.get(),
            tab_speed: self.tab_speed.get(),
            opacity: self.opacity.get(),
        }
    }

    fn save(self, state: State, navigation: bool) {
        let revision = self.revision.get().wrapping_add(1);
        self.revision.replace(revision);
        self.writer.with(|writer| {
            if let Some(writer) = writer
                && let Err(error) = writer.send(revision, state, navigation)
            {
                self.save_error.set(Some(error));
            }
        });
    }

    pub(in crate::ui) fn shape(self) -> (u16, u16) {
        self.catalog.with(Catalog::shape)
    }

    pub(super) fn resize_edges(self, change: launcher_resize::GridResize) {
        let (cols, rows) = self.catalog.with_untracked(Catalog::shape);
        self.resize_grid((change.cols.unwrap_or(cols), change.rows.unwrap_or(rows)));
    }

    pub(in crate::ui) fn resize_grid(self, shape: (u16, u16)) {
        if self.catalog.with_untracked(Catalog::shape) == shape {
            return;
        }
        batch(|| {
            let mut focus = self.focus.get_untracked();
            self.catalog
                .update(|c| focus = c.resize_with_focus(shape, focus));
            self.focus.set(focus);
        });
    }

    pub(super) fn switch_category(self, group: Id) {
        self.navigation.replace(true);
        self.catalog.update(|catalog| catalog.current = group);
    }

    pub(in crate::ui) fn flush_navigation(self) {
        self.navigation.replace(false);
        self.writer.with(|w| {
            if let Some(writer) = w {
                writer.flush_navigation();
            }
        });
    }

    pub(in crate::ui) fn load_error(self) -> Option<String> {
        self.load_error.get()
    }

    pub(super) fn warning(self) -> impl IntoElement {
        dynamic(move || {
            let error = self.save_error.get()?;
            Some(
                view()
                    .absolute()
                    .left(px(8.0))
                    .right(px(8.0))
                    .bottom(px(TAB_HEIGHT + 8.0))
                    .rounded(px(8.0))
                    .bg(CHROME)
                    .p_2()
                    .window_drag(false)
                    .child(
                        text(format!("更改未保存。{error}"))
                            .text_color(DANGER)
                            .text_size(px(12.0)),
                    )
                    .child(
                        button()
                            .cursor_pointer()
                            .on_press(move || {
                                self.save(untracked(|| self.snapshot()), false);
                            })
                            .child(text("重试保存").text_color(ACCENT)),
                    ),
            )
        })
    }
}

#[derive(Clone, PartialEq)]
pub(super) enum Request {
    Open(Box<Item>, Vec<PathBuf>, OpenMode),
    Reveal(String),
    Copy(String),
}

impl Item {
    pub(super) fn open_mode(&self) -> OpenMode {
        OpenMode::for_options(
            &self.options.args,
            &self.options.work_dir,
            self.options.admin,
        )
    }
}

impl Launcher {
    pub(super) fn launch(self, item: Item) {
        let mode = item.open_mode();
        self.request(Request::Open(Box::new(item), Vec::new(), mode));
    }

    pub(super) fn request(self, request: Request) {
        if self.pending_open.get_untracked().is_some() {
            self.shell
                .notify(Panel::Launcher, "正在处理上一次操作，请稍候");
            return;
        }
        self.close_search();
        #[cfg(test)]
        if self.shell.in_memory() {
            if let Request::Open(item, ..) = request {
                self.shell.hide(Panel::Launcher);
                self.shell.notify(Panel::Launcher, item.title);
            } else {
                self.shell.notify(Panel::Launcher, "预览模式不执行系统操作");
            }
            return;
        }
        self.pending_open.set(Some(request));
    }

    // Keep the receiver on the panel. The search popup or context menu that
    // initiated the operation can be gone before ShellExecuteExW returns.
    pub(super) fn bind_open(self) {
        effect(move || {
            if let Some(request) = self.pending_open.get() {
                if let Request::Copy(text) = request {
                    let answer = nsh_core::element::set_clipboard_text(text);
                    drop(spawn(async move {
                        let message = match answer.await {
                            nsh_core::element::ClipboardWrite::Failed => "无法写入剪贴板，请重试",
                            _ => "已复制",
                        };
                        self.pending_open.set(None);
                        self.shell.notify(Panel::Launcher, message);
                    }));
                } else {
                    self.open_on_worker(request);
                }
            }
        });
    }

    fn open_on_worker(self, request: Request) {
        use crate::platform::windows::launcher;
        let version = match &request {
            Request::Open(item, ..) => Some(item.version),
            _ => None,
        };
        let (tx, rx) = oneshot::channel();
        let started = thread::Builder::new()
            .name("mt-launcher-open".into())
            .spawn(move || {
                let result = match request {
                    Request::Open(item, files, mode) => launcher::open_with_mode(
                        &item.path,
                        &item.options.args,
                        &item.options.work_dir,
                        item.options.admin,
                        &files,
                        mode,
                    ),
                    Request::Reveal(path) => launcher::reveal(&path),
                    Request::Copy(_) => unreachable!(),
                };
                let _ = tx.send(result);
            });
        if started.is_err() {
            self.pending_open.set(None);
            self.shell.notify(Panel::Launcher, "无法启动，请重试");
            return;
        }
        let session = self.session.get();
        drop(spawn(async move {
            let result = rx.await.unwrap_or_else(|_| Err("启动任务意外中止".into()));
            self.pending_open.set(None);
            // The external program may already have taken focus. A late
            // response must not close a newly summoned launcher.
            match result {
                Ok(()) => {
                    if let Some(version) = version {
                        let now = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_secs();
                        self.catalog.update(|c| c.record_launch(version, now));
                    }
                    if session == self.session.get() {
                        self.shell.launcher.set(false);
                    }
                }
                Err(error) => self.shell.notify(Panel::Launcher, error),
            }
        }));
    }
}
