//! Keep global input owned by the application, not the settings view.
use super::*;
use crate::{
    gestures::{Config, storage::Store},
    platform::windows::{GestureEvent, GestureFrame, GestureService},
};

#[derive(Clone, Copy)]
pub(super) struct Controller {
    pub(super) saved: Signal<Config>,
    owner: Owner,
    service: Stored<Option<GestureService>>,
    revision: Stored<usize>,
    store: Stored<Result<Option<Store>, &'static str>>,
    pub(super) saving: Signal<bool>,
    pub(super) load_error: Signal<&'static str>,
}

impl Controller {
    pub(super) fn new(root: Result<Option<std::path::PathBuf>, String>) -> Self {
        let profile = root
            .map_err(|_| "无法确定手势数据目录")
            .and_then(|dir| dir.map(Store::load).transpose());
        let (store, config) = match profile {
            Ok(Some((store, config))) => (Ok(Some(store)), config),
            Ok(None) => (Ok(None), Config::default()),
            Err(e) => (Err(e), Config::default()),
        };
        Self {
            saved: signal(config),
            load_error: signal(store.as_ref().err().copied().unwrap_or("")),
            store: stored(store),
            saving: signal(false),
            owner: Owner::current(),
            service: stored(None),
            revision: stored(0),
        }
    }

    pub(super) fn bind(self, shell: Shell) {
        let initial = self.saved.get_untracked();
        if initial.enabled {
            match GestureService::start(initial.clone(), None) {
                Ok(started) => self.install(shell, initial, Some(started)),
                Err(e) => {
                    self.saved.update(|config| config.enabled = false);
                    self.load_error.set(e);
                }
            }
        }
        let error = self.load_error.get_untracked();
        if !error.is_empty() {
            shell.feedback(error);
        }
        effect(move || {
            if !self.saved.with(|c| c.enabled) {
                return;
            }
            let blocked = shell.lock.active.get()
                || shell.settings.get()
                || shell.editing.get()
                || shell.launcher_menu.get()
                || shell.browsing.get().is_some();
            self.service.with(|service| {
                if let Some(service) = service {
                    service.block(blocked);
                }
            });
            if blocked {
                drop(run_on_main_thread(GestureFrame::clear));
            }
        });
    }

    pub(super) async fn save(self, shell: Shell, config: Config) -> Result<(), &'static str> {
        if config == self.saved.get_untracked() {
            return Ok(());
        }
        let mut store = self.store.with(|s| s.clone())?;
        let candidate = config.clone();
        let authorization = self
            .service
            .with(|s| s.as_ref().and_then(GestureService::authorization));
        let (tx, rx) = tokio::sync::oneshot::channel();
        // The new service starts blocked. Keep the old one intact on UAC
        // cancellation, registration failure, or a failed disk transaction.
        std::thread::Builder::new()
            .name("mt-gesture-save".into())
            .spawn(move || {
                let prepared = (|| {
                    candidate.validate()?;
                    let next = candidate
                        .enabled
                        .then(|| GestureService::start(candidate.clone(), authorization))
                        .transpose()?;
                    if let Some(store) = &mut store {
                        store.save(&candidate)?;
                    }
                    Ok::<_, &'static str>((store, next))
                })();
                let _ = tx.send(prepared);
            })
            .map_err(|_| "无法启动手势保存任务")?;
        let (store, next) = rx.await.map_err(|_| "手势保存任务中断")??;
        let _ = self.store.replace(Ok(store));
        self.load_error.set("");
        self.install(shell, config, next);
        Ok(())
    }

    fn install(
        self,
        shell: Shell,
        config: Config,
        next: Option<(GestureService, crate::platform::windows::GestureUpdates)>,
    ) {
        let revision = self.revision.get().wrapping_add(1);
        self.revision.replace(revision);
        let (service, updates) = next.unzip();
        if let Some(old) = self.service.replace(service) {
            old.retire();
        }
        self.saved.set(config);
        drop(run_on_main_thread(GestureFrame::clear));
        if let Some(mut updates) = updates {
            self.owner.run(|| {
                drop(spawn(async move {
                    while let Some(event) = updates.events.recv().await {
                        if self.revision.get() != revision {
                            return;
                        }
                        match event {
                            GestureEvent::HideLauncher(request)
                                if request.current()
                                    && shell.launcher.get_untracked()
                                    && !shell.settings.get_untracked()
                                    && !shell.editing.get_untracked()
                                    && !shell.launcher_menu.get_untracked()
                                    && shell.browsing.get_untracked().is_none() =>
                            {
                                shell.hide(Panel::Launcher)
                            }
                            GestureEvent::HideLauncher(_) => {}
                            GestureEvent::AdminStopped => {
                                self.saved.update(|c| c.admin = false);
                                shell.feedback("管理员窗口支持已停止，普通手势仍可使用");
                            }
                            GestureEvent::Error(message) => shell.feedback(message),
                        }
                    }
                }));
                drop(spawn(async move {
                    while updates.frames.changed().await.is_ok() {
                        if self.revision.get() != revision {
                            return;
                        }
                        let frame = updates.frames.borrow_and_update().clone();
                        if shell.lock.active.get_untracked() {
                            continue;
                        }
                        let reduced = reduce_motion();
                        let fading = run_on_main_thread(move || {
                            if let Some(frame) = frame {
                                frame.present(reduced)
                            } else {
                                GestureFrame::clear();
                                false
                            }
                        })
                        .await
                        .unwrap_or(false);
                        if fading {
                            for _ in 0..12 {
                                timer(Duration::from_millis(16)).await;
                                if self.revision.get() != revision
                                    || updates.frames.has_changed().unwrap_or(true)
                                {
                                    break;
                                }
                                drop(run_on_main_thread(GestureFrame::tick));
                            }
                        }
                    }
                    if self.revision.get() == revision {
                        drop(run_on_main_thread(GestureFrame::clear));
                        self.saved.update(|c| {
                            c.enabled = false;
                            c.admin = false;
                        });
                        shell.feedback("鼠标手势已停止，请在设置中重新启用");
                    }
                }));
            });
        }
    }
}
