//! One thread owns both the Windows clipboard and the sole write connection.
//! Only owned summaries reach the UI; a detail request carries a generation.
use super::{
    Capture, CleanupPlan, Payload, Prefs, Profile,
    store::{Removed, Store},
};
use crate::{
    history::{Action, Clip, Filter},
    platform::windows::{
        Foreground,
        clipboard::{Clipboard, open_target},
    },
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
mod background;
use background::{Backup, Searches};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    pub visible: bool,
    pub settings_preview: bool,
    pub filter: Filter,
    pub searching: bool,
    pub term: String,
    pub mask: bool,
    pub limit: usize,
}

impl Query {
    pub(crate) fn initial(prefs: &Prefs) -> Self {
        Self {
            visible: false,
            settings_preview: false,
            filter: Filter::All,
            searching: false,
            term: String::new(),
            mask: prefs.mask_sensitive,
            limit: prefs.display_limit,
        }
    }

    // A settings preview can request less data, never more. Ordinary
    // browsing must pick up both increases and decreases after Apply.
    pub(crate) fn constrain(&mut self, saved: &Prefs) {
        if self.settings_preview {
            self.mask |= saved.mask_sensitive;
            self.limit = match self.limit {
                0 => saved.display_limit,
                value => value.min(saved.display_limit),
            };
        } else {
            self.mask = saved.mask_sensitive;
            self.limit = saved.display_limit;
        }
    }
}

pub enum Command {
    List(Query),
    Preview(u64, Clip),
    Thumbnail(usize),
    Backup,
    Storage,
    RestoreBackup,
    Configure {
        prefs: Prefs,
        previous_limit: usize,
    },
    Edit(usize, Action),
    Undo(u64),
    Open(usize),
    Confirm {
        id: usize,
        plain: bool,
        target: Option<Foreground>,
        at: Instant,
        sequence: u32,
    },
    PlanCleanup,
    ClearOrdinary(CleanupPlan),
    Clear,
}

pub enum Event {
    Rows {
        query: Query,
        rows: Vec<Clip>,
        select: Option<usize>,
        cancelled: Option<Arc<AtomicBool>>,
    },
    Preview(u64, Result<Clip, String>),
    Thumbnail(usize, Arc<str>),
    Deleted(u64),
    Retained(Prefs, String),
    Storage(String),
    CleanupPlanned(Result<CleanupPlan, String>),
    Maintenance(Result<String, String>),
    Dirty,
    Error(String),
    Configured(Result<Prefs, String>),
    Confirmed(Result<bool, String>),
}

pub struct Service {
    sender: SyncSender<Command>,
    stopped: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Drop for Service {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Service {
    pub fn start(profile: Profile) -> Result<(Self, UnboundedReceiver<Event>), String> {
        profile.root.as_ref().ok_or("未指定剪贴板数据目录")?;
        let (sender, requests) = mpsc::sync_channel(64);
        let (events, receiver) = unbounded_channel();
        let stopped = Arc::new(AtomicBool::new(false));
        let done = stopped.clone();
        let worker = thread::Builder::new()
            .name("mt-clipboard".into())
            .spawn(move || {
                let mut worker = match Clipboard::new().and_then(|mut clipboard| {
                    clipboard.set_shutdown(done.clone());
                    Worker::new(profile, events.clone(), clipboard)
                }) {
                    Ok(w) => w,
                    Err(e) => {
                        let _ = events.send(Event::Error(e));
                        return;
                    }
                };
                let mut next = Instant::now();
                let mut waiting = None;
                while !done.load(Ordering::Acquire) && !events.is_closed() {
                    let now = Instant::now();
                    if now >= next {
                        if let Err(e) = worker.tick() {
                            worker.error(e);
                        }
                        next = Instant::now() + Duration::from_millis(75);
                    }
                    match waiting.take().map(Ok).unwrap_or_else(|| {
                        requests.recv_timeout(next.saturating_duration_since(Instant::now()))
                    }) {
                        Ok(mut command) if !done.load(Ordering::Acquire) => {
                            // Collapse adjacent reads only. Never reorder an edit, copy or pause.
                            if matches!(command, Command::List(_) | Command::Preview(..)) {
                                while let Ok(newer) = requests.try_recv() {
                                    if std::mem::discriminant(&command)
                                        == std::mem::discriminant(&newer)
                                    {
                                        command = newer;
                                    } else {
                                        waiting = Some(newer);
                                        break;
                                    }
                                }
                            }
                            if let Err(e) = worker.handle(command) {
                                worker.emit(Event::Error(e));
                            }
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                        _ => break,
                    }
                }
            })
            .map_err(|_| "无法启动剪贴板服务")?;
        Ok((
            Self {
                sender,
                stopped,
                worker: Some(worker),
            },
            receiver,
        ))
    }

    pub fn send(&self, command: Command) -> Result<(), String> {
        self.sender.try_send(command).map_err(|e| match e {
            mpsc::TrySendError::Full(_) => "剪贴板任务繁忙，请稍后重试".into(),
            mpsc::TrySendError::Disconnected(_) => "剪贴板服务不可用".into(),
        })
    }
}

// Keep integration tests off the user's Windows clipboard and foreground.
trait ClipboardPort {
    fn set_admin_paste(&mut self, enabled: bool);
    fn poll(&mut self, recording: bool) -> Result<Option<Capture>, String>;
    fn write(
        &mut self,
        data: &Payload,
        plain: bool,
        target: Option<Foreground>,
        sequence: u32,
    ) -> Result<(), String>;
}
impl ClipboardPort for Clipboard {
    fn set_admin_paste(&mut self, enabled: bool) {
        Clipboard::set_admin_paste(self, enabled);
    }
    fn poll(&mut self, recording: bool) -> Result<Option<Capture>, String> {
        Clipboard::poll(self, recording)
    }
    fn write(
        &mut self,
        data: &Payload,
        plain: bool,
        target: Option<Foreground>,
        sequence: u32,
    ) -> Result<(), String> {
        Clipboard::write(self, data, plain, target, sequence)
    }
}

struct Worker<C> {
    profile: Profile,
    clipboard: C,
    // Drop joins both readers before Store releases the profile lock.
    search: Searches,
    backup: Option<Backup>,
    store: Store,
    events: UnboundedSender<Event>,
    query: Query,
    dirty: bool,
    pending_select: Option<usize>,
    undo: Option<(u64, usize, Removed, Instant)>,
    serial: u64,
    next_backup: Instant,
    last_error: Option<(String, Instant)>,
}

fn rows(
    store: &Store,
    q: &Query,
    limit: usize,
    select: Option<usize>,
    cancelled: Option<Arc<AtomicBool>>,
) -> Result<Event, String> {
    let rows = store
        .list(&q.term, q.filter, q.mask, limit)?
        .into_iter()
        .map(|e| Clip::recorded(e, q.mask))
        .collect();
    Ok(Event::Rows {
        query: q.clone(),
        rows,
        select,
        cancelled,
    })
}

impl<C: ClipboardPort> Worker<C> {
    fn new(
        mut profile: Profile,
        events: UnboundedSender<Event>,
        mut clipboard: C,
    ) -> Result<Self, String> {
        clipboard.set_admin_paste(profile.prefs.admin_paste);
        let root = profile.root.as_ref().ok_or("未指定剪贴板数据目录")?;
        let store = Store::open(&root.join("clipboard-rust.sqlite3"))?;
        // A recovered database may outlive its preferences. Only an explicit
        // reduction in Configure is permission to trim pre-existing records.
        let saved = store.ordinary_count()?;
        if let Some(message) = profile.ensure_retention(saved, || store.protect_retention())? {
            let _ = events.send(Event::Retained(profile.prefs.clone(), message));
        }
        let query = Query::initial(&profile.prefs);
        let search = Searches::new(store.reader(), events.clone())?;
        Ok(Self {
            profile,
            clipboard,
            search,
            backup: None,
            store,
            events,
            query,
            dirty: false,
            pending_select: None,
            undo: None,
            serial: 0,
            next_backup: Instant::now() + Duration::from_secs(5),
            last_error: None,
        })
    }

    fn emit(&self, event: Event) {
        let _ = self.events.send(event);
    }
    fn error(&mut self, e: String) {
        if self
            .last_error
            .as_ref()
            .is_some_and(|(msg, time)| *msg == e && time.elapsed() < Duration::from_secs(4))
        {
            return;
        }
        self.last_error = Some((e.clone(), Instant::now()));
        self.emit(Event::Error(e));
    }
    fn list(&mut self, select: Option<usize>, newest: bool) -> Result<(), String> {
        let q = &self.query;
        if !q.visible {
            self.search.cancel();
            if !self.dirty {
                self.emit(Event::Dirty);
            }
            self.dirty = true;
            self.pending_select = select;
            return Ok(());
        }
        if q.settings_preview && newest {
            self.pending_select = select;
        }
        // A copy while browsing must not steal the current selection.
        let select = if newest { None } else { select };
        const INLINE_LIMIT: usize = 500;
        if !q.term.trim().is_empty() || self.store.many_protected(INLINE_LIMIT)? {
            return self.search.start(q.clone(), select);
        }
        self.search.cancel();
        if q.limit > INLINE_LIMIT {
            // After copies made while hidden, make the latest rows available
            // before the large list. The full reply must respect any keypress
            // in between, so do not move the selection a second time.
            if select.is_some() && q.filter == Filter::All && !q.searching && self.dirty {
                self.emit(rows(&self.store, q, 32, select, None)?);
                return self.search.start(q.clone(), None);
            }
            return self.search.start(q.clone(), select);
        }
        self.emit(rows(&self.store, q, q.limit, select, None)?);
        Ok(())
    }
    fn check_backup(&mut self) {
        if self.backup.as_ref().is_some_and(Backup::finished)
            && let Some(mut job) = self.backup.take()
        {
            let result = job.finish();
            if job.manual {
                self.emit(Event::Maintenance(result.map(|_| "已更新加密备份".into())));
            } else if let Err(e) = result {
                self.error(e);
            }
            self.emit(Event::Storage(self.store.storage_status()));
        }
    }

    fn idle_backup(&mut self) -> Result<(), String> {
        self.check_backup();
        if self.backup.is_some() {
            return Err("正在备份剪贴板历史，请稍后重试".into());
        }
        Ok(())
    }

    fn tick(&mut self) -> Result<(), String> {
        self.check_backup();
        if self
            .undo
            .as_ref()
            .is_some_and(|(_, _, _, at)| at.elapsed() > Duration::from_secs(10))
        {
            self.undo = None;
        }
        if let Some(data) = self
            .clipboard
            .poll(self.profile.prefs.enabled && !self.profile.prefs.paused)?
        {
            let id = self.store.capture_with_pixels(
                &data.payload,
                data.pixels,
                chrono::Utc::now().timestamp_millis(),
                self.profile.prefs.storage_limit,
            )?;
            self.list(Some(id), true)?;
        }
        if Instant::now() >= self.next_backup {
            self.next_backup = Instant::now() + Duration::from_secs(300);
            if self.backup.is_none() && self.store.needs_backup()? {
                self.backup = Some(Backup::start(self.store.reader(), false)?);
            }
        }
        Ok(())
    }

    fn confirm(
        &mut self,
        id: usize,
        plain: bool,
        target: Option<Foreground>,
        at: Instant,
        sequence: u32,
    ) -> Result<bool, String> {
        if !self.profile.prefs.enabled {
            return Err("剪贴板已停用".into());
        }
        if target.is_some() && !self.profile.prefs.paste_on_confirm {
            return Err("自动粘贴已关闭".into());
        }
        let data = self.store.load(id)?;
        if at.elapsed() > Duration::from_secs(2) {
            return Err("操作已超时，已取消回贴".into());
        }
        self.clipboard.write(&data, plain, target, sequence)?;
        if let Err(e) = self
            .store
            .touch(id, chrono::Utc::now().timestamp_millis())
            .and_then(|_| self.list(Some(id), true))
        {
            self.error(e);
        }
        Ok(target.is_some())
    }

    fn handle(&mut self, command: Command) -> Result<(), String> {
        let limit = self.profile.prefs.storage_limit;
        match command {
            Command::List(mut query) => {
                query.constrain(&self.profile.prefs);
                self.query = query;
                if !self.query.visible {
                    self.search.cancel();
                    return Ok(());
                }
                let select = if self.query.settings_preview {
                    None
                } else {
                    self.pending_select.take()
                };
                let result = self.list(select, false);
                self.dirty = false;
                result
            }
            Command::Configure {
                prefs,
                previous_limit,
            } => {
                if previous_limit != limit {
                    self.emit(Event::Configured(Err(
                        "历史上限已调整，请核对后再保存".into()
                    )));
                    return Ok(());
                }
                let recording = self.profile.prefs.enabled && !self.profile.prefs.paused;
                let result = if prefs.storage_limit < limit {
                    // This exceptional backup stays serialized with a user-
                    // requested prune. No new copy can slip between the two.
                    self.idle_backup().and_then(|_| self.store.backup())
                } else {
                    Ok(())
                }
                .and_then(|_| self.profile.save(prefs));
                if result.is_ok() {
                    let prefs = &self.profile.prefs;
                    if recording != (prefs.enabled && !prefs.paused) {
                        // A resume must not capture copies from the end of the pause.
                        let _ = self.clipboard.poll(false);
                    }
                    self.clipboard.set_admin_paste(prefs.admin_paste);
                }
                self.emit(Event::Configured(
                    result.clone().map(|_| self.profile.prefs.clone()),
                ));
                if result.is_err() {
                    return Ok(());
                }
                if self.profile.prefs.storage_limit < limit {
                    self.store.prune(self.profile.prefs.storage_limit)?;
                    self.emit(Event::Storage(self.store.storage_status()));
                }
                self.query.constrain(&self.profile.prefs);
                self.list(None, false)
            }
            Command::Thumbnail(id) => {
                if let Some(png) = self
                    .store
                    .thumbnail(id, self.query.mask || self.profile.prefs.mask_sensitive)?
                {
                    self.emit(Event::Thumbnail(id, crate::history::png_url(&png)));
                }
                Ok(())
            }
            Command::Storage => {
                self.emit(Event::Storage(self.store.storage_status()));
                Ok(())
            }
            Command::Backup => {
                match self
                    .idle_backup()
                    .and_then(|_| Backup::start(self.store.reader(), true))
                {
                    Ok(job) => self.backup = Some(job),
                    Err(e) => self.emit(Event::Maintenance(Err(e))),
                }
                Ok(())
            }
            Command::Preview(token, clip) => {
                if self.profile.prefs.mask_sensitive
                    && matches!(clip.content, crate::history::Content::Sensitive)
                {
                    self.emit(Event::Preview(token, Ok(clip)));
                    return Ok(());
                }
                let result = self
                    .store
                    .load(clip.id)
                    .map(|payload| clip.full(payload, self.profile.prefs.mask_sensitive));
                self.emit(Event::Preview(token, result));
                Ok(())
            }
            Command::Open(id) => {
                let payload = self.store.load(id)?;
                if payload.sensitive && self.profile.prefs.mask_sensitive {
                    return Err("敏感内容已遮蔽".into());
                }
                open_target(&payload.text, &payload.files)
            }
            Command::Confirm {
                id,
                plain,
                target,
                at,
                sequence,
            } => {
                let result = self.confirm(id, plain, target, at, sequence);
                self.emit(Event::Confirmed(result));
                Ok(())
            }
            Command::Edit(id, Action::Remove) => {
                let removed = self.store.remove(id)?;
                self.serial = self.serial.wrapping_add(1);
                self.undo = Some((self.serial, id, removed, Instant::now()));
                self.emit(Event::Deleted(self.serial));
                self.list(None, false)
            }
            Command::Edit(id, action) => {
                self.store.toggle(id, action, limit)?;
                self.list(Some(id), false)
            }
            Command::Undo(token) => {
                if self.undo.as_ref().is_some_and(|r| r.0 == token)
                    && let Some((_, id, removed, _)) = self.undo.take()
                {
                    self.store.restore(removed, limit)?;
                    self.list(Some(id), false)
                } else {
                    Err("撤销已失效".into())
                }
            }
            Command::PlanCleanup => {
                self.emit(Event::CleanupPlanned(self.store.cleanup_plan()));
                Ok(())
            }
            Command::Clear | Command::ClearOrdinary(_) | Command::RestoreBackup => {
                let result = self.idle_backup().and_then(|_| {
                    if let Command::ClearOrdinary(plan) = command {
                        self.store.clear_ordinary(plan)?;
                        return Ok(format!("已清理 {} 条普通记录", plan.count));
                    }
                    self.search.cancel();
                    if matches!(command, Command::Clear) {
                        self.store.clear()?;
                        Ok("历史记录已清空".into())
                    } else {
                        let r = self.store.restore_backup(limit)?;
                        Ok(format!(
                            "新增 {} 条，合并重复 {} 条，按上限清理 {} 条",
                            r.added, r.matched, r.discarded
                        ))
                    }
                });
                let changed = result.is_ok();
                self.emit(Event::Maintenance(result));
                self.emit(Event::Storage(self.store.storage_status()));
                if changed {
                    self.undo = None;
                    self.pending_select = None;
                    self.list(None, false)?;
                }
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Fake {
        copied: Option<Payload>,
        writes: Vec<(Payload, bool, u32)>,
    }

    impl ClipboardPort for Fake {
        fn set_admin_paste(&mut self, _enabled: bool) {}
        fn poll(&mut self, recording: bool) -> Result<Option<Capture>, String> {
            Ok(self
                .copied
                .take()
                .filter(|_| recording)
                .map(|payload| Capture {
                    payload,
                    pixels: None,
                }))
        }

        fn write(
            &mut self,
            data: &Payload,
            plain: bool,
            target: Option<Foreground>,
            sequence: u32,
        ) -> Result<(), String> {
            assert!(target.is_none());
            self.writes.push((data.clone(), plain, sequence));
            Ok(())
        }
    }

    fn setup() -> (tempfile::TempDir, Worker<Fake>, UnboundedReceiver<Event>) {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = unbounded_channel();
        let profile = Profile::from_root(Some(dir.path().into())).unwrap();
        let mut worker = Worker::new(profile, tx, Fake::default()).unwrap();
        worker.query.visible = true;
        (dir, worker, rx)
    }

    fn copy(s: &str) -> Payload {
        Payload {
            text: s.into(),
            ..Default::default()
        }
    }

    fn rows(rx: &mut UnboundedReceiver<Event>) -> Vec<Clip> {
        let Event::Rows { rows, .. } = receive(rx) else {
            panic!("expected rows")
        };
        rows
    }

    fn receive(rx: &mut UnboundedReceiver<Event>) -> Event {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match rx.try_recv() {
                Ok(event) => return event,
                Err(tokio::sync::mpsc::error::TryRecvError::Empty) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(2));
                }
                e => panic!("no clipboard event: {:?}", e.err()),
            }
        }
    }

    #[test]
    fn missing_settings_retain_existing_rows_and_persist_limit_before_recording() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("clipboard-rust.sqlite3");
        let mut store = Store::open(&path).unwrap();
        store.seed_text(1001);
        let first = store.load(1).unwrap();
        let pin = store.capture(&copy("pinned"), 1002, 1500).unwrap();
        store.toggle(pin, Action::Pin, 1500).unwrap();
        drop(store);
        let profile = || Profile::from_root(Some(dir.path().into())).unwrap();
        let (tx, mut rx) = unbounded_channel();
        let mut worker = Worker::new(profile(), tx.clone(), Fake::default()).unwrap();
        assert!(matches!(receive(&mut rx), Event::Retained(..)));
        let backup = path.with_added_extension("before-retention.bak");
        assert!(backup.is_file());
        let stale = Prefs {
            paused: true,
            ..Prefs::default()
        };
        worker
            .handle(Command::Configure {
                prefs: stale,
                previous_limit: 1000,
            })
            .unwrap();
        assert!(matches!(receive(&mut rx), Event::Configured(Err(_))));
        assert_eq!(worker.store.ordinary_count().unwrap(), 1001);
        assert!(profile().prefs.paused);
        worker.clipboard.copied = Some(copy("paused"));
        worker.tick().unwrap();
        assert_eq!(worker.store.ordinary_count().unwrap(), 1001);
        let mut prefs = profile().prefs;
        prefs.paused = false;
        worker
            .handle(Command::Configure {
                previous_limit: prefs.storage_limit,
                prefs,
            })
            .unwrap();
        assert!(matches!(receive(&mut rx), Event::Configured(Ok(_))));
        worker.clipboard.copied = Some(copy("first new copy"));
        worker.tick().unwrap();
        assert_eq!(worker.store.load(1).unwrap(), first);
        assert_eq!(profile().prefs.storage_limit, 2001);
        drop(worker);
        let mut worker = Worker::new(profile(), tx, Fake::default()).unwrap();
        assert_eq!(worker.store.ordinary_count().unwrap(), 1002);
        assert_eq!(worker.store.load(1).unwrap(), first);
        assert_eq!(worker.store.load(pin).unwrap(), copy("pinned"));
        assert!(worker.store.protect_retention().is_err());
        worker.store.clear().unwrap();
        assert!(!backup.exists());
    }

    #[test]
    fn settings_preview_only_tightens_saved_visibility_and_apply_refreshes_browsing() {
        use crate::history::Content;
        let (_dir, mut worker, mut rx) = setup();
        worker.profile.prefs.display_limit = 1;
        worker.store.capture(&copy("ordinary"), 1, 100).unwrap();
        let secret = Payload {
            sensitive: true,
            ..copy("secret")
        };
        let id = worker.store.capture(&secret, 2, 100).unwrap();
        let saved = worker.profile.prefs.clone();
        let ordinary = Query {
            visible: true,
            ..Query::initial(&saved)
        };
        let expect_masked = |rx: &mut UnboundedReceiver<Event>| {
            let records = rows(rx);
            assert_eq!(records.len(), 1);
            assert_eq!(records[0].content, Content::Sensitive);
            assert!(records[0].text.is_empty());
        };
        let expect_visible = |rx: &mut UnboundedReceiver<Event>| {
            let records = rows(rx);
            assert_eq!(records.len(), 2);
            assert_eq!(records[0].text.as_ref(), "secret");
        };
        for limit in [0, 2] {
            worker
                .handle(Command::List(Query {
                    settings_preview: true,
                    mask: false,
                    limit,
                    ..ordinary.clone()
                }))
                .unwrap();
            expect_masked(&mut rx);
        }
        assert_eq!(worker.profile.prefs, saved);

        worker.handle(Command::List(ordinary.clone())).unwrap();
        expect_masked(&mut rx);
        let applied = Prefs {
            display_limit: 2,
            mask_sensitive: false,
            ..saved
        };
        worker
            .handle(Command::Configure {
                previous_limit: applied.storage_limit,
                prefs: applied.clone(),
            })
            .unwrap();
        assert!(matches!(receive(&mut rx), Event::Configured(Ok(_))));
        expect_visible(&mut rx);

        worker
            .handle(Command::List(Query {
                settings_preview: true,
                ..ordinary.clone()
            }))
            .unwrap();
        expect_masked(&mut rx);
        worker.handle(Command::List(ordinary)).unwrap();
        expect_visible(&mut rx);
        assert_eq!(worker.profile.prefs, applied);
        assert_eq!(worker.store.load(id).unwrap(), secret);
        assert!(worker.clipboard.writes.is_empty());
    }

    #[test]
    fn hidden_copies_only_invalidate_once_and_wake_on_latest_selection() {
        let (_dir, mut worker, mut rx) = setup();
        let mut query = Query::initial(&worker.profile.prefs);
        worker.handle(Command::List(query.clone())).unwrap();
        for value in ["first", "second", "latest"] {
            worker.clipboard.copied = Some(copy(value));
            worker.tick().unwrap();
        }
        assert!(matches!(receive(&mut rx), Event::Dirty));
        assert!(rx.try_recv().is_err());
        query.visible = true;
        worker
            .handle(Command::List(Query {
                settings_preview: true,
                ..query.clone()
            }))
            .unwrap();
        assert!(matches!(receive(&mut rx), Event::Rows { select: None, .. }));
        worker.handle(Command::List(query)).unwrap();
        let Event::Rows { rows, select, .. } = receive(&mut rx) else {
            panic!("missing refresh")
        };
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].text.as_ref(), "latest");
        assert_eq!(select, Some(rows[0].id));
    }

    #[test]
    fn large_list_shows_latest_then_fills_without_reselecting() {
        let (_dir, mut worker, mut rx) = setup();
        worker.profile.prefs.display_limit = 900;
        worker.store.seed_text(600);
        worker.query.visible = false;
        worker.clipboard.copied = Some(copy("latest"));
        worker.tick().unwrap();
        assert!(matches!(receive(&mut rx), Event::Dirty));
        worker
            .handle(Command::List(Query {
                visible: true,
                ..worker.query.clone()
            }))
            .unwrap();
        let Event::Rows {
            rows: initial,
            select,
            ..
        } = receive(&mut rx)
        else {
            panic!()
        };
        assert_eq!(initial.len(), 32);
        assert_eq!(initial[0].text.as_ref(), "latest");
        assert_eq!(select, Some(initial[0].id));
        let Event::Rows {
            rows: full,
            select,
            cancelled,
            ..
        } = receive(&mut rx)
        else {
            panic!()
        };
        assert_eq!(full.len(), 601);
        assert_eq!(select, None);
        assert!(cancelled.is_some());
        assert!(full.iter().zip(initial).all(|(a, b)| a.id == b.id));
    }

    #[test]
    fn ordinary_cleanup_counts_all_rows_and_refreshes_the_settings_preview() {
        let (_dir, mut worker, mut rx) = setup();
        worker.query.settings_preview = true;
        worker.query.limit = 1;
        worker.profile.prefs.storage_limit = 2;
        let favorite = worker.store.capture(&copy("keep"), 1, 2).unwrap();
        worker.store.toggle(favorite, Action::Favorite, 2).unwrap();
        worker.store.capture(&copy("one"), 2, 2).unwrap();
        worker.store.capture(&copy("two"), 3, 2).unwrap();
        worker.handle(Command::PlanCleanup).unwrap();
        let Event::CleanupPlanned(Ok(stale)) = receive(&mut rx) else {
            panic!("missing cleanup plan")
        };
        assert_eq!(stale.count, 2);
        worker.clipboard.copied = Some(copy("three"));
        worker.tick().unwrap();
        assert_eq!(rows(&mut rx)[0].text.as_ref(), "three");
        worker.handle(Command::ClearOrdinary(stale)).unwrap();
        assert!(matches!(receive(&mut rx), Event::Maintenance(Err(_))));
        assert!(matches!(receive(&mut rx), Event::Storage(_)));
        assert_eq!(worker.store.ordinary_count().unwrap(), 2);
        worker.handle(Command::PlanCleanup).unwrap();
        let Event::CleanupPlanned(Ok(fresh)) = receive(&mut rx) else {
            panic!("missing revised plan")
        };
        worker.handle(Command::ClearOrdinary(fresh)).unwrap();
        assert!(
            matches!(receive(&mut rx), Event::Maintenance(Ok(message)) if message == "已清理 2 条普通记录")
        );
        assert!(matches!(receive(&mut rx), Event::Storage(_)));
        let refreshed = rows(&mut rx);
        assert_eq!(refreshed.len(), 1);
        assert_eq!(refreshed[0].id, favorite);
        assert!(worker.pending_select.is_none());
    }

    #[test]
    fn confirm_and_capture_continue_while_backup_reader_is_held() {
        let (_dir, mut worker, mut rx) = setup();
        worker.clipboard.copied = Some(copy("one"));
        worker.tick().unwrap();
        let id = rows(&mut rx)[0].id;
        let source = worker.store.reader();
        let (ready, started) = mpsc::channel();
        let (resume, release) = mpsc::channel();
        worker.backup = Some(
            Backup::spawn(true, move |cancel| {
                let reader = source.open(cancel.clone())?;
                ready.send(()).unwrap();
                release.recv_timeout(Duration::from_secs(5)).unwrap();
                reader.backup_until(&cancel)
            })
            .unwrap(),
        );
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        worker.handle(Command::Clear).unwrap();
        assert!(matches!(receive(&mut rx), Event::Maintenance(Err(_))));
        assert!(matches!(receive(&mut rx), Event::Storage(_)));
        worker.clipboard.copied = Some(copy("two"));
        worker.tick().unwrap();
        assert_eq!(rows(&mut rx).len(), 2);
        worker
            .handle(Command::Confirm {
                id,
                plain: false,
                target: None,
                at: Instant::now(),
                sequence: 42,
            })
            .unwrap();
        assert_eq!(worker.clipboard.writes, [(copy("one"), false, 42)]);
        assert_eq!(rows(&mut rx).len(), 2);
        assert!(matches!(receive(&mut rx), Event::Confirmed(Ok(false))));
        resume.send(()).unwrap();
        worker.backup.take().unwrap().finish().unwrap();
    }

    #[test]
    fn backup_uses_read_only_connection_and_releases_maintenance_state() {
        let (_dir, mut worker, mut rx) = setup();
        worker.clipboard.copied = Some(copy("data"));
        worker.tick().unwrap();
        let id = rows(&mut rx)[0].id;
        worker.handle(Command::Backup).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while worker.backup.is_some() {
            assert!(Instant::now() < deadline);
            worker.check_backup();
            thread::sleep(Duration::from_millis(2));
        }
        assert!(matches!(receive(&mut rx), Event::Maintenance(Ok(_))));
        assert!(matches!(receive(&mut rx), Event::Storage(_)));
        worker.store.remove(id).unwrap();
        let count = worker.store.restore_backup(10).unwrap();
        assert_eq!(count.added, 1);
    }

    #[test]
    #[ignore = "Release only: builds a temporary 75000-record encrypted database"]
    fn clipboard_perf_75k_backup_search_and_confirm() {
        let (_dir, mut worker, mut rx) = setup();
        worker.profile.prefs.storage_limit = 75_000;
        worker.store.seed_text(75_000);
        worker.query.visible = false;
        worker.next_backup = Instant::now() + Duration::from_secs(300);
        let at = Instant::now();
        worker.handle(Command::Backup).unwrap();
        let dispatched = at.elapsed();
        worker
            .handle(Command::Confirm {
                id: 42,
                plain: false,
                target: None,
                at,
                sequence: 77,
            })
            .unwrap();
        assert!(matches!(receive(&mut rx), Event::Dirty));
        assert!(matches!(receive(&mut rx), Event::Confirmed(Ok(false))));
        let confirmed = at.elapsed();
        assert_eq!(worker.clipboard.writes[0].2, 77);
        worker.backup.take().unwrap().finish().unwrap();
        println!(
            "75k backup_dispatch_us={} simulated_confirm_us={} backup_total_ms={}",
            dispatched.as_micros(),
            confirmed.as_micros(),
            at.elapsed().as_millis()
        );
        for (term, limit) in [("", 500), ("", 75_000), ("zzzz-not-matched", 500)] {
            let mut samples = Vec::new();
            for trial in 0..9 {
                worker.query.visible = true;
                worker.query.limit = limit;
                worker.query.term = term.to_owned();
                let start = Instant::now();
                worker.list(None, false).unwrap();
                let result = rows(&mut rx);
                let elapsed = start.elapsed();
                assert_eq!(result.len(), if term.is_empty() { limit } else { 0 });
                if trial >= 2 {
                    samples.push(elapsed.as_micros());
                }
            }
            samples.sort_unstable();
            println!("75k query={term:?} limit={limit} median_us={}", samples[3]);
        }
    }

    #[test]
    fn search_and_preview_use_full_payload_and_plain_write_keeps_original() {
        let (_dir, mut worker, mut rx) = setup();
        let original = Payload {
            html: b"<p>hello</p>".to_vec(),
            ..copy(&("长".repeat(5400) + "尾部"))
        };
        worker.clipboard.copied = Some(original.clone());
        worker.tick().unwrap();
        let item = rows(&mut rx).pop().unwrap();
        assert_eq!(item.text.chars().count(), 256);
        let id = item.id;
        worker
            .handle(Command::List(Query {
                searching: true,
                term: "尾部".into(),
                visible: true,
                ..Query::initial(&worker.profile.prefs)
            }))
            .unwrap();
        assert_eq!(rows(&mut rx)[0].id, id);
        worker.handle(Command::Preview(7, item)).unwrap();
        let Event::Preview(7, Ok(clip)) = rx.try_recv().unwrap() else {
            panic!()
        };
        assert_eq!(clip.text.as_ref(), original.text);
        worker
            .handle(Command::Confirm {
                id,
                plain: true,
                target: None,
                at: Instant::now(),
                sequence: 321,
            })
            .unwrap();
        assert_eq!(worker.clipboard.writes, [(original.clone(), true, 321)]);
        assert_eq!(worker.store.load(id).unwrap(), original);
        let a = receive(&mut rx);
        let b = receive(&mut rx);
        assert!(matches!((a,b),
            (Event::Confirmed(Ok(false)), Event::Rows {rows,..})
            | (Event::Rows {rows,..}, Event::Confirmed(Ok(false))) if rows.len() == 1));
        assert!(
            worker
                .confirm(
                    id,
                    false,
                    None,
                    Instant::now() - Duration::from_secs(3),
                    321
                )
                .is_err()
        );
        assert_eq!(worker.clipboard.writes.len(), 1);
    }

    #[test]
    fn pausing_and_resuming_discards_intervening_copies_including_last_tick() {
        let (_dir, mut worker, mut rx) = setup();
        for paused in [true, false] {
            let prefs = Prefs {
                paused,
                ..worker.profile.prefs.clone()
            };
            worker
                .handle(Command::Configure {
                    prefs,
                    previous_limit: worker.profile.prefs.storage_limit,
                })
                .unwrap();
            assert!(matches!(rx.try_recv(), Ok(Event::Configured(Ok(_)))));
            assert!(rows(&mut rx).is_empty());
            if paused {
                worker.clipboard.copied = Some(copy("paused"));
                worker.tick().unwrap();
                worker.clipboard.copied = Some(copy("before resume"));
            }
        }
        worker.tick().unwrap();
        assert!(rx.try_recv().is_err());
        worker.clipboard.copied = Some(copy("after resume"));
        worker.tick().unwrap();
        let current = rows(&mut rx);
        assert_eq!(current.len(), 1);
        assert_eq!(current[0].text.as_ref(), "after resume");
    }

    #[test]
    fn delete_and_undo_keep_flags_and_clear_invalidates_undo() {
        let (_dir, mut worker, mut rx) = setup();
        worker.clipboard.copied = Some(copy("测试"));
        worker.tick().unwrap();
        let id = rows(&mut rx)[0].id;
        worker.handle(Command::Edit(id, Action::Favorite)).unwrap();
        assert!(rows(&mut rx)[0].favorite);
        worker.handle(Command::Edit(id, Action::Remove)).unwrap();
        let Event::Deleted(token) = rx.try_recv().unwrap() else {
            panic!()
        };
        assert!(rows(&mut rx).is_empty());
        worker.handle(Command::Undo(token)).unwrap();
        assert!(rows(&mut rx)[0].favorite);
        worker.handle(Command::Edit(id, Action::Remove)).unwrap();
        let Event::Deleted(token) = rx.try_recv().unwrap() else {
            panic!()
        };
        worker.handle(Command::Clear).unwrap();
        assert!(worker.handle(Command::Undo(token)).is_err());
        assert!(worker.store.load(id).is_err());
    }
}
