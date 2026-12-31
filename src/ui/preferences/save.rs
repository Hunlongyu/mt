//! Validate the whole draft before the first write. Each page rebases only
//! after its own durable acknowledgement. A failed page remains editable.
use super::*;

impl Settings {
    fn changes(self) -> impl Iterator<Item = &'static str> {
        [
            (self.clips.changed(), "剪贴板"),
            (self.gestures.changed(self.shell.gestures.saved), "鼠标手势"),
            (self.lock.changed(self.shell), "锁屏"),
            (
                self.automatic.get() != self.shell.updates.automatic.get(),
                "更新",
            ),
            (
                self.appearance.changed(self.shell) || self.launch.changed(self.shell),
                "启动面板与外观",
            ),
            (self.startup.changed(), "开机启动"),
        ]
        .into_iter()
        .filter_map(|(changed, name)| changed.then_some(name))
    }

    pub(super) fn changed(self) -> bool {
        self.changes().next().is_some()
    }

    pub(super) fn partial_report(self) -> Option<String> {
        let submitted = self.submitted.get();
        if submitted.len() < 2 || self.clips.pending() || transferring(self.shell) {
            return None;
        }
        let remaining: Vec<_> = self.changes().collect();
        let applied: Vec<_> = submitted
            .into_iter()
            .filter(|s| !remaining.contains(s))
            .collect();
        if applied.is_empty() || remaining.is_empty() {
            return None;
        }
        Some(format!(
            "{}已应用。{}尚未保存，可再次点击“应用”。",
            applied.join("、"),
            remaining.join("、")
        ))
    }

    pub(super) fn save(self, after: AfterSave) {
        if self.clips.pending() || untracked(|| transferring(self.shell)) {
            return;
        }
        self.submitted.set(Vec::new());
        self.clips.cancel_action();
        self.launch.recorder.cancel();
        self.lock.recorder.cancel();
        if self.rules.editing.get_untracked() {
            self.page.set(Page::Gestures);
            return;
        }
        self.clips.error.set(String::new());
        self.gestures.error.set("");
        if self.appearance.opacity(self.clips).is_none() {
            self.page.set(Page::General);
            return;
        }
        if (self.appearance.changed(self.shell) || self.launch.changed(self.shell))
            && self.shell.launcher_data.load_error().is_some()
        {
            self.appearance
                .error
                .set("启动面板数据未载入，无法保存外观与启动设置");
            self.page.set(Page::General);
            return;
        }
        // Validate every page before any persistent clipboard change.
        let Some(activation) = self.launch.checked(self.clips) else {
            self.page.set(Page::Launcher);
            return;
        };
        if !self.lock.checked(self, &activation) {
            self.page.set(Page::Lock);
            return;
        }
        if self.gestures.changed(self.shell.gestures.saved)
            && self.gestures.checked(self.tab).is_none()
        {
            self.page.set(Page::Gestures);
            return;
        }
        self.submitted.set(self.changes().collect());
        self.clips
            .save(self.shell, after, move |after| self.finish(after));
        if !self.clips.error.get_untracked().is_empty() {
            self.page.set(Page::Clipboard);
        }
    }

    pub(super) fn finish(self, after: AfterSave) {
        let Some(opacity) = self.appearance.opacity(self.clips) else {
            self.page.set(Page::General);
            return;
        };
        let Some(activation) = self.launch.checked(self.clips) else {
            self.page.set(Page::Launcher);
            return;
        };
        if !self.lock.checked(self, &activation) {
            self.page.set(Page::Lock);
            return;
        }
        let commit = move || self.save_launcher(after, opacity, activation);
        let save_updates = move || {
            let updates = self.shell.updates;
            let enabled = self.automatic.get_untracked();
            if enabled == updates.automatic.get_untracked() {
                commit();
                return;
            }
            updates.saving.set(true);
            drop(spawn(async move {
                let result = updates.save(enabled).await;
                updates.saving.set(false);
                match result {
                    Ok(()) => commit(),
                    Err(error) => {
                        updates.error.set(error);
                        self.page.set(Page::About);
                    }
                }
            }));
        };
        let save_lock = move || {
            if !self.lock.changed(self.shell) {
                save_updates();
                return;
            }
            let controller = self.shell.lock;
            controller.saving.set(true);
            drop(spawn(async move {
                let result = self.lock.save(controller).await;
                controller.saving.set(false);
                match result {
                    Ok(()) => save_updates(),
                    Err(error) => {
                        self.lock.error.set(error.into());
                        self.page.set(Page::Lock);
                    }
                }
            }));
        };
        if self.gestures.changed(self.shell.gestures.saved) {
            let Some(config) = self.gestures.checked(self.tab) else {
                self.page.set(Page::Gestures);
                return;
            };
            let controller = self.shell.gestures;
            controller.saving.set(true);
            drop(spawn(async move {
                let result = controller.save(self.shell, config).await;
                controller.saving.set(false);
                if let Err(error) = result {
                    self.gestures.error.set(error);
                    self.page.set(Page::Gestures);
                } else {
                    self.gestures.reset(controller.saved.get_untracked());
                    save_lock();
                }
            }));
            return;
        }
        save_lock();
    }

    fn save_launcher(
        self,
        after: AfterSave,
        opacity: u8,
        activation: crate::ui::activation::Activation,
    ) {
        if !self.appearance.changed(self.shell) && !self.launch.changed(self.shell) {
            self.save_startup(after);
            return;
        }
        let change =
            self.appearance
                .change(opacity, activation, self.launch.favicons.get_untracked());
        self.shell
            .launcher_data
            .save_settings(self.shell, change, move |result| {
                self.launcher_saved(after, opacity, result)
            });
    }

    fn launcher_saved(self, after: AfterSave, opacity: u8, result: Result<(), String>) {
        if let Err(error) = result {
            self.launch
                .error
                .set(format!("启动面板与外观未保存。{error}"));
            self.page.set(Page::Launcher);
            return;
        }
        batch(|| {
            self.appearance.applied(opacity);
            self.launch
                .applied(self.shell.launcher_data.activation.get_untracked());
        });
        self.save_startup(after);
    }

    fn save_startup(self, after: AfterSave) {
        let complete = move || {
            self.submitted.set(Vec::new());
            match after {
                AfterSave::StayOpen => self.shell.notify(Panel::Settings, "设置已应用"),
                AfterSave::Close => self.shell.hide(Panel::Settings),
            }
        };
        if !self.startup.changed() || self.shell.in_memory() {
            if self.shell.in_memory() {
                self.startup.applied();
            }
            complete();
            return;
        }
        self.shell.saving_startup.set(true);
        drop(spawn(async move {
            let result = self.startup.save().await;
            self.shell.saving_startup.set(false);
            match result {
                Ok(()) => complete(),
                Err(error) => {
                    self.appearance.error.set(error);
                    self.page.set(Page::General);
                }
            }
        }));
    }
}

#[test]
fn failed_launcher_after_a_saved_page_keeps_the_draft_and_supports_retry() {
    for action in [AfterSave::StayOpen, AfterSave::Close] {
        with_preview(|ui| {
            ui.launch.favicons.set(true);
            ui.automatic.set(false);
            ui.submitted.set(ui.changes().collect());
            ui.shell.updates.automatic.set(false);
            ui.launcher_saved(action, 95, Err("写入锁已占用".into()));
            assert!(ui.shell.settings.get());
            assert!(ui.changed());
            assert!(!ui.shell.launcher_data.favicons.get());
            assert!(ui.launch.error.get().contains("写入锁"));
            let status = ui.partial_report().unwrap();
            assert!(status.contains("更新已应用"));
            assert!(status.contains("启动面板与外观尚未保存"));
            ui.save(action);
            assert_eq!(ui.shell.settings.get(), action == AfterSave::StayOpen);
            assert!(ui.shell.launcher_data.favicons.get());
            assert!(!ui.changed());
            assert!(ui.partial_report().is_none());
        });
    }
}
