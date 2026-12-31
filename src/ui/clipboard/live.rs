use super::*;
use crate::clips::{CleanupPlan, Command, Event, Prefs, Profile, Query, Service};
use std::path::PathBuf;
use tokio::sync::mpsc::UnboundedReceiver;

#[derive(Clone, Copy)]
pub(crate) struct Controller {
    #[cfg(test)]
    in_memory: bool,
    pub(crate) prefs: Signal<Prefs>,
    pub(crate) status: Signal<String>,
    pub(crate) storage: Signal<String>,
    pub(crate) cleanup_plan: Signal<Option<CleanupPlan>>,
    pub(crate) saving: Signal<bool>,
    pub(crate) busy: Signal<bool>,
    pub(crate) unavailable: Signal<bool>,
    service: Stored<Option<Service>>,
    events: Stored<Option<UnboundedReceiver<Event>>>,
}

impl Controller {
    pub(crate) fn new(root: Result<Option<PathBuf>, String>) -> Self {
        #[cfg(test)]
        let in_memory = matches!(root, Ok(None));
        let mut settings = Prefs::default();
        let mut status = String::new();
        let mut background = None;
        match root.and_then(Profile::from_root) {
            #[cfg(test)]
            Ok(profile) if in_memory => settings = profile.prefs,
            Ok(profile) if profile.root.is_none() => {
                settings.enabled = false;
                status = "缺少数据目录，已停用剪贴板".into();
            }
            Ok(profile) => {
                settings = profile.prefs.clone();
                match Service::start(profile) {
                    Ok(pair) => background = Some(pair),
                    Err(e) => status = e,
                }
            }
            Err(e) => status = e,
        }
        let (service, events) = background.unzip();
        Self {
            #[cfg(test)]
            in_memory,
            unavailable: signal(service.is_none()),
            prefs: signal(settings),
            status: signal(status),
            storage: signal(String::new()),
            cleanup_plan: signal(None),
            saving: signal(false),
            busy: signal(false),
            service: stored(service),
            events: stored(events),
        }
    }

    fn send(self, command: Command) -> Result<(), String> {
        self.service.with(|service| {
            service
                .as_ref()
                .ok_or_else(|| "剪贴板服务未启动".to_string())?
                .send(command)
        })
    }
    pub(crate) fn configure(self, prefs: Prefs) -> Result<(), String> {
        prefs.validate()?;
        if self.saving.get_untracked() {
            return Err("正在保存设置".into());
        }
        // Settings tests exercise the same draft/commit flow without a
        // Windows clipboard listener, user data directory or database.
        #[cfg(test)]
        if self.in_memory {
            self.prefs.set(prefs);
            return Ok(());
        }
        self.send(Command::Configure {
            prefs,
            previous_limit: self.prefs.get_untracked().storage_limit,
        })?;
        self.status.set(String::new());
        self.saving.set(true);
        Ok(())
    }
    pub(crate) fn pause(self, shell: Shell, paused: bool) {
        let mut prefs = self.prefs.get_untracked();
        prefs.paused = paused;
        if let Err(e) = self.configure(prefs) {
            shell.feedback(e)
        }
    }
    fn maintenance(self, cmd: Command) {
        if self.busy.get_untracked() {
            return;
        }
        match self.send(cmd) {
            Ok(()) => {
                self.status.set("处理中…".into());
                self.busy.set(true);
            }
            Err(e) => self.status.set(e),
        }
    }
    pub(crate) fn backup(self) {
        self.maintenance(Command::Backup);
    }
    pub(crate) fn inspect_storage(self) {
        let _ = self.send(Command::Storage);
    }
    pub(crate) fn restore_backup(self) {
        self.maintenance(Command::RestoreBackup);
    }
    pub(crate) fn plan_cleanup(self) {
        self.cleanup_plan.set(None);
        self.maintenance(Command::PlanCleanup);
    }
    pub(crate) fn clear_ordinary(self, plan: CleanupPlan) {
        self.cleanup_plan.set(None);
        self.maintenance(Command::ClearOrdinary(plan));
    }
    pub(crate) fn clear(self) {
        self.maintenance(Command::Clear);
    }
}

impl Board {
    pub(super) fn send(self, command: Command) -> bool {
        // Confirmation is deliberately delayed until after hiding the panel.
        // If settings opened meanwhile, even an untargeted copy must stop.
        if self.shell.settings.get_untracked()
            && !matches!(&command, Command::List(_) | Command::Thumbnail(_))
        {
            return false;
        }
        if let Err(e) = self.shell.clips.send(command) {
            self.shell.notify(Panel::Clipboard, e);
            return false;
        }
        true
    }

    pub(super) fn display_paused(self) -> bool {
        match self.shell.panel_preview.get() {
            Some(preferences::PanelPreview::Clipboard { paused, .. }) => paused,
            _ => self.shell.clips.prefs.with(|p| p.paused),
        }
    }

    fn display_query(self) -> Query {
        self.shell.clips.prefs.with(|saved| {
            let mut query = Query::initial(saved);
            if let Some(preferences::PanelPreview::Clipboard {
                mask_sensitive,
                display_limit,
                ..
            }) = self.shell.panel_preview.get()
            {
                query.settings_preview = true;
                query.mask = mask_sensitive;
                query.limit = display_limit;
                query.constrain(saved);
            }
            query
        })
    }

    pub(super) fn connect(self) {
        let clips = self.shell.clips;
        let display = computed(move || self.display_query());
        effect(move || {
            let prefs = clips.prefs.get();
            let Query { mask, limit, .. } = display.get();
            untracked(|| {
                self.clear_preview();
                self.history.update(|h| h.configure(mask, limit));
                if !prefs.enabled {
                    self.shell.cancel_caret();
                    self.shell.browsing.set(None);
                    self.shell.clipboard.set(false);
                }
            });
        });
        let Some(mut events) = clips.events.replace(None) else {
            self.shell.feedback(clips.status.get_untracked());
            return;
        };
        let query = computed(move || {
            let mut request = display.get();
            request.visible = request.settings_preview || self.interactive();
            self.history.with(|h| {
                if !request.settings_preview && h.searching() {
                    request.searching = true;
                    request.term = h.query().to_owned();
                } else {
                    request.filter = h.filter;
                }
            });
            request
        });
        effect(move || {
            let request = query.get();
            if !request.visible || request.term.is_empty() {
                self.send(Command::List(request));
            } else {
                // A replaced effect cancels its timer while the user is typing.
                drop(set_timeout(Duration::from_millis(55), move || {
                    if query.get_untracked() == request {
                        self.send(Command::List(request));
                    }
                }));
            }
        });
        drop(spawn(async move {
            while let Some(event) = events.recv().await {
                match event {
                    Event::Rows {
                        query: q,
                        rows,
                        select,
                        cancelled,
                    } => {
                        if cancelled
                            .is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire))
                            || query.get_untracked() != q
                        {
                            continue;
                        }
                        if self.preview.get_untracked().is_some_and(|p| {
                            !rows
                                .iter()
                                .any(|r| r.id == p.item.id && r.captured_ms == p.item.captured_ms)
                        }) || self
                            .requested_preview
                            .get()
                            .is_some_and(|id| !rows.iter().any(|r| r.id == id))
                        {
                            self.clear_preview();
                        }
                        self.history.update(|h| {
                            let previous = h.selected;
                            h.replace_rows(rows, select);
                            // A smaller draft limit may temporarily exclude
                            // the selection from ordinary browsing.
                            if q.settings_preview && previous.is_some() {
                                h.selected = previous;
                            }
                        });
                        if q.settings_preview {
                            continue;
                        }
                        if let Some(y) = self.restore_scroll.replace(None) {
                            self.scroll_to(y);
                        } else if select.is_some() {
                            self.reveal_selected();
                        }
                    }
                    Event::Thumbnail(id, source) => {
                        self.history.update(|h| h.set_thumbnail(id, source));
                    }
                    Event::Preview(token, result) => {
                        if self.preview_token.get() != token || !untracked(|| self.interactive()) {
                            continue;
                        }
                        self.requested_preview.replace(None);
                        match result {
                            Ok(item)
                                if self.history.with_untracked(|h| h.clip(item.id).is_some()) =>
                            {
                                self.present_preview(item)
                            }
                            Ok(_) => self.clear_preview(),
                            Err(e) => {
                                self.clear_preview();
                                self.shell.notify(Panel::Clipboard, e);
                            }
                        }
                    }
                    Event::Deleted(token) => {
                        self.shell.undo(Panel::Clipboard, "已删除", move || {
                            self.send(Command::Undo(token));
                        })
                    }
                    Event::Configured(result) => {
                        match result {
                            Ok(p) => clips.prefs.set(p),
                            Err(e) => {
                                clips.status.set(e.clone());
                                self.shell.feedback(e);
                            }
                        }
                        clips.saving.set(false);
                    }
                    Event::Confirmed(result) => {
                        self.writing.replace(false);
                        match result {
                            Ok(true) => {}
                            Ok(false) => self.shell.notify(Panel::Clipboard, "已复制"),
                            Err(e) => self.shell.notify(Panel::Clipboard, e),
                        }
                    }
                    Event::Dirty => {
                        self.history.update(History::clear_rows);
                    }
                    Event::Retained(prefs, message) => {
                        clips.prefs.set(prefs);
                        clips.status.set(message.clone());
                        self.shell.feedback(message);
                    }
                    Event::Storage(message) => clips.storage.set(message),
                    Event::CleanupPlanned(result) => {
                        match result {
                            Ok(plan) => {
                                clips.cleanup_plan.set(Some(plan));
                                clips.status.set(String::new());
                            }
                            Err(e) => {
                                clips.status.set(e.clone());
                                self.shell.feedback(e);
                            }
                        }
                        clips.busy.set(false);
                    }
                    Event::Maintenance(result) => {
                        match result {
                            Ok(message) => clips.status.set(message),
                            Err(message) => {
                                clips.status.set(message.clone());
                                self.shell.feedback(message);
                            }
                        }
                        clips.busy.set(false);
                    }
                    Event::Error(e) => {
                        clips.status.set(e.clone());
                        self.shell.feedback(e);
                    }
                }
            }
            self.writing.replace(false);
            clips.saving.set(false);
            clips.busy.set(false);
            clips.unavailable.set(true);
        }));
    }
}
