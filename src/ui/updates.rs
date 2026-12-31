//! The host owns checks/downloads so closing Settings never loses their state.
use super::*;
use crate::{
    platform::windows::update_install,
    update::{self, Offer, Progress, Ready, preferences::Store},
};
use std::path::PathBuf;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase {
    Idle,
    Checking,
    Current,
    Available,
    Downloading,
    Ready,
    Failed,
}

enum Event {
    Progress(Progress),
    Checked(Option<Offer>),
    Downloaded(Ready),
    Failed(String),
    Restart,
}

#[derive(Clone, Copy)]
pub(super) struct Controller {
    pub automatic: Signal<bool>,
    pub phase: Signal<Phase>,
    pub message: Signal<String>,
    pub installing: Signal<bool>,
    pub saving: Signal<bool>,
    pub error: Signal<&'static str>,
    pub load_error: Option<&'static str>,
    owner: Owner,
    store: Stored<Option<Store>>,
    offer: Stored<Option<Offer>>,
    ready: Stored<Option<Ready>>,
    task: Stored<Option<Spawned<()>>>,
}

impl Controller {
    pub fn new(root: Result<Option<PathBuf>, String>) -> Self {
        let (store, automatic, load_error, message) = match root
            .map_err(|_| "无法读取更新设置")
            .and_then(|p| p.map(Store::load).transpose())
        {
            Ok(Some((store, enabled))) => (Some(store), enabled, None, "仅接收正式版"),
            Ok(None) => (None, true, None, "未指定更新设置目录"),
            Err(e) => (None, false, Some(e), e),
        };
        Self {
            automatic: signal(automatic),
            phase: signal(Phase::Idle),
            message: signal(message.to_owned()),
            installing: signal(false),
            saving: signal(false),
            error: signal(""),
            load_error,
            owner: Owner::current(),
            store: stored(store),
            offer: stored(None),
            ready: stored(None),
            task: stored(None),
        }
    }

    pub fn bind(self, shell: Shell) {
        if !self.enabled() {
            return;
        }
        drop(spawn(async move {
            timer(Duration::from_secs(8)).await;
            loop {
                if self.automatic.get_untracked()
                    && !shell.lock.active.get_untracked()
                    && matches!(
                        self.phase.get_untracked(),
                        Phase::Idle | Phase::Current | Phase::Failed | Phase::Available
                    )
                {
                    self.check();
                }
                timer(Duration::from_secs(24 * 60 * 60)).await;
            }
        }));
    }

    pub fn enabled(self) -> bool {
        self.store.with(|s| s.is_some())
    }

    pub async fn save(self, value: bool) -> Result<(), &'static str> {
        if let Some(error) = self.load_error {
            return Err(error);
        }
        if let Some(mut store) = self.store.get() {
            let (tx, rx) = tokio::sync::oneshot::channel();
            std::thread::Builder::new()
                .name("mt-updates-save".into())
                .spawn(move || {
                    let _ = tx.send(store.save(value).map(|_| store));
                })
                .map_err(|_| "无法保存更新设置")?;
            self.store
                .replace(Some(rx.await.map_err(|_| "更新设置保存中断")??));
        }
        self.automatic.set(value);
        self.error.set("");
        Ok(())
    }

    pub fn has_update(self) -> bool {
        matches!(
            self.phase.get(),
            Phase::Available | Phase::Downloading | Phase::Ready
        )
    }

    fn start(
        self,
        run: impl FnOnce(&UnboundedSender<Event>) -> Result<Event, String> + Send + 'static,
    ) {
        let (tx, mut rx) = unbounded_channel();
        if std::thread::Builder::new()
            .name("mt-update".into())
            .spawn(move || {
                let result = run(&tx).unwrap_or_else(Event::Failed);
                let _ = tx.send(result);
            })
            .is_err()
        {
            self.fail("无法启动更新任务".into());
            return;
        }
        self.owner.run(move || {
            let task = spawn(async move {
                loop {
                    match rx.recv().await {
                        Some(Event::Progress(p)) => {
                            // Only the text changes with each percentage point. The tray
                            // menu and the focused cancel button should remain mounted.
                            let kind = if p.patch {
                                "差分补丁"
                            } else {
                                "完整程序"
                            };
                            self.message
                                .set(format!("正在下载{kind} · {} · {}%", p.source, p.percent));
                        }
                        event => {
                            self.task.replace(None);
                            self.finish(
                                event.unwrap_or_else(|| Event::Failed("更新任务中断".into())),
                            );
                            break;
                        }
                    }
                }
            });
            self.task.replace(Some(task));
        });
    }

    fn fail(self, error: String) {
        self.installing.set(false);
        self.message.set(error);
        self.phase.set(Phase::Failed);
    }

    fn finish(self, event: Event) {
        match event {
            Event::Checked(Some(offer)) => {
                self.message.set(offer.description());
                self.offer.replace(Some(offer));
                self.phase.set(Phase::Available);
            }
            Event::Checked(None) => {
                self.offer.replace(None);
                self.message.set("没有更新的正式版".into());
                self.phase.set(Phase::Current);
            }
            Event::Downloaded(ready) => {
                let kind = if ready.patched {
                    "差分补丁"
                } else {
                    "完整程序"
                };
                let Some(offer) = self.offer.get() else {
                    return;
                };
                let version = offer.version;
                self.message
                    .set(format!("{version} 已校验 · {kind} · {}", ready.source));
                self.ready.replace(Some(ready));
                self.phase.set(Phase::Ready);
            }
            Event::Failed(error) => self.fail(error),
            Event::Restart => desktop::quit(),
            Event::Progress(_) => unreachable!(),
        }
    }

    pub fn check(self) {
        if !self.enabled()
            || self.task.with(|task| task.is_some())
            || self.installing.get_untracked()
            || self.phase.get_untracked() == Phase::Ready
        {
            return;
        }
        self.message.set("正在检查更新…".into());
        self.phase.set(Phase::Checking);
        self.start(move |tx| {
            update::check(&|| !tx.is_closed())
                .map(Event::Checked)
                .map_err(String::from)
        });
    }

    pub fn download(self) {
        if self.phase.get_untracked() != Phase::Available {
            return;
        }
        let Some(offer) = self.offer.get() else {
            return;
        };
        self.message.set(
            if offer.has_patch() {
                "正在核对本机版本…"
            } else {
                "正在连接下载源…"
            }
            .into(),
        );
        self.phase.set(Phase::Downloading);
        self.start(move |tx| {
            let mut last = None;
            update::download(offer, &mut |p| {
                if last.replace(p) != Some(p) {
                    return tx.send(Event::Progress(p)).is_ok();
                }
                !tx.is_closed()
            })
            .map(Event::Downloaded)
            .map_err(String::from)
        });
    }

    pub fn cancel(self) {
        if self.installing.get_untracked() {
            return;
        }
        if let Some(task) = self.task.replace(None) {
            task.cancel();
        }
        self.ready.replace(None);
        if let Some(offer) = self.offer.get() {
            self.message.set(offer.description());
            self.phase.set(Phase::Available);
        } else {
            self.message.set("已取消检查".into());
            self.phase.set(Phase::Idle);
        }
    }

    pub fn install(self) {
        if self.phase.get_untracked() != Phase::Ready || self.installing.get_untracked() {
            return;
        }
        let Some(store) = self.store.get() else {
            return;
        };
        let Some(ready) = self.ready.replace(None) else {
            return;
        };
        self.installing.set(true);
        self.start(move |_| {
            update_install::begin(&ready.bytes, &ready.hash, &store.root)?;
            Ok(Event::Restart)
        });
    }
}
