//! Screen privacy is app-scoped, independent of both panel lifetimes.
use super::*;
use crate::{
    clips::Prefs,
    platform::windows::screen_lock::{Curtain, Request},
    screen_lock::{Config, Store, TextColor},
};
use std::{cell::RefCell, future::poll_fn, path::PathBuf, pin::pin, task::Poll};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use zeroize::Zeroizing;

// NSH's reactive engine and the HWND message loop run on different threads.
// Only the latter may own or destroy this window. The app owns one session.
thread_local! {
    static CURTAIN: RefCell<Option<Curtain>> = const { RefCell::new(None) };
}

const INTERRUPTED: &str = "锁屏任务中断，已停止遮挡";

// The preview and the native curtain both use a black background regardless of theme.
pub(super) fn text_color(color: TextColor) -> AdaptiveColor {
    match color {
        TextColor::White => SURFACE.light,
        TextColor::Blue => ACCENT.dark,
        TextColor::Mint => MINT.dark,
        TextColor::Gold => GOLD.dark,
        TextColor::Pink => PINK.dark,
    }
    .into()
}

pub(super) fn available(config: &Config, in_memory: bool) -> bool {
    !in_memory && config.enabled && !config.paused
}

pub(super) fn conflicts(config: &Config, other_enabled: bool, key: &str) -> bool {
    config.enabled && other_enabled && hotkeys::same_key(&config.hotkey, key)
}

pub(super) fn conflict_message(
    config: &Config,
    launcher: &activation::Activation,
    clips: &Prefs,
) -> Option<&'static str> {
    if conflicts(config, launcher.enabled, &launcher.hotkey) {
        Some("锁屏快捷键与启动面板冲突")
    } else if conflicts(config, clips.enabled, &clips.hotkey) {
        Some("锁屏快捷键与剪贴板冲突")
    } else {
        None
    }
}

#[derive(Clone, Copy)]
pub(super) struct Controller {
    pub(super) saved: Signal<Config>,
    pub(super) active: Signal<bool>,
    pub(super) saving: Signal<bool>,
    pub(super) load_error: Option<&'static str>,
    store: Stored<Option<Store>>,
    owner: Owner,
    unlock: Stored<Option<UnboundedSender<Request>>>,
}

impl Controller {
    pub(super) fn new(root: Result<Option<PathBuf>, String>) -> Self {
        let loaded = root
            .map_err(|_| "无法确定锁屏数据目录")
            .and_then(|path| path.as_deref().map(Store::load).transpose());
        let (store, config, load_error) = match loaded {
            Ok(Some((store, config))) => (Some(store), config, None),
            Ok(None) => (None, Config::default(), None),
            Err(e) => (None, Config::default(), Some(e)),
        };
        Self {
            saved: signal(config),
            active: signal(false),
            saving: signal(false),
            load_error,
            store: stored(store),
            owner: Owner::current(),
            unlock: stored(None),
        }
    }

    pub(super) async fn save(
        self,
        mut config: Config,
        password: Option<Zeroizing<String>>,
    ) -> Result<(), &'static str> {
        if let Some(error) = self.load_error {
            return Err(error);
        }
        if self.active.get_untracked() {
            return Err("请先解锁再更改设置");
        }
        let mut store = self.store.with(|store| store.clone());
        let (next, config) = worker(move || {
            config.validate()?;
            if let Some(password) = password {
                config.set_password(Some(&password))?;
            }
            if let Some(store) = &mut store {
                store.save(&config)?;
            }
            Ok((store, config))
        })
        .await?;
        self.store.replace(next);
        self.saved.set(config);
        Ok(())
    }

    pub(super) fn pause(self, shell: Shell, paused: bool) {
        let mut config = self.saved.get_untracked();
        if !config.enabled
            || self.active.get_untracked()
            || self.saving.get_untracked()
            || shell.in_memory()
            || paused == config.paused
        {
            return;
        }
        config.paused = paused;
        self.saving.set(true);
        self.owner.run(move || {
            drop(spawn(async move {
                let result = self.save(config, None).await;
                self.saving.set(false);
                if let Err(e) = result {
                    shell.feedback(e);
                }
            }));
        });
    }

    pub(super) fn toggle(self, shell: Shell) {
        let config = self.saved.get_untracked();
        if shell.updates.installing.get_untracked()
            || !available(&config, shell.in_memory())
            || self.saving.get_untracked()
            || shell.recording_shortcut.get_untracked()
        {
            return;
        }
        if self.active.get_untracked() {
            if !config.requires_password()
                && let Some(tx) = self.unlock.replace(None)
            {
                let _ = tx.send(Request::Unlock);
            }
            return;
        }
        // One channel per curtain. The global shortcut may unlock only a
        // password-free session and can submit at most once.
        let (tx, rx) = unbounded_channel();
        self.unlock
            .replace((!config.requires_password()).then(|| tx.clone()));
        shell.cancel_caret();
        batch(|| {
            self.active.set(true);
            shell.outside_press.set(None);
            shell.browsing.set(None);
            shell.launcher_search.set(false);
            shell.clipboard.set(false);
            shell.launcher.set(false);
            shell.notices.clear_detached();
        });
        // Register under the host, not the shortcut (which is released during
        // password entry) or the tray menu (which rebuilds on every toggle).
        self.owner.run(move || {
            drop(spawn(async move {
                let result = Self::session(config, tx, rx).await;
                self.unlock.replace(None);
                let closed = run_on_main_thread(|| CURTAIN.with(|slot| drop(slot.take()))).await;
                self.active.set(false);
                if let Err(error) = result {
                    shell.feedback(error);
                } else if closed.is_err() {
                    shell.feedback(INTERRUPTED);
                }
            }));
        });
    }

    async fn session(
        config: Config,
        tx: UnboundedSender<Request>,
        mut rx: UnboundedReceiver<Request>,
    ) -> Result<(), &'static str> {
        let password = config.requires_password();
        let key = config.hotkey.clone();
        let display = config.display.clone();
        let rgb = nsh_core::Color::from(text_color(display.color).dark).0 >> 8;
        run_on_main_thread(move || {
            let window = Curtain::show(&key, password, &display, rgb, tx)?;
            CURTAIN.with(|slot| slot.replace(Some(window)));
            Ok::<_, &'static str>(())
        })
        .await
        .map_err(|_| INTERRUPTED)??;
        loop {
            match rx.recv().await {
                Some(Request::Closed) | None => return Err(INTERRUPTED),
                Some(Request::Unlock) if !password => return Ok(()),
                Some(Request::Password(candidate)) if password => {
                    let settings = config.clone();
                    let check = worker(move || settings.verify(&candidate));
                    if verify_until_closed(&mut rx, check).await? {
                        return Ok(());
                    }
                    run_on_main_thread(|| {
                        CURTAIN.with(|slot| {
                            if let Some(window) = slot.borrow_mut().as_mut() {
                                window.wrong_password();
                            }
                        })
                    })
                    .await
                    .map_err(|_| INTERRUPTED)?;
                }
                _ => {}
            }
        }
    }
}

// During verification Entry ignores input and the shortcut is unregistered.
// A second event means the curtain was lost. Retire this session immediately,
// even if the worker is still computing the previous password result.
async fn verify_until_closed(
    rx: &mut UnboundedReceiver<Request>,
    check: impl Future<Output = Result<bool, &'static str>>,
) -> Result<bool, &'static str> {
    let mut check = pin!(check);
    poll_fn(|cx| {
        if rx.poll_recv(cx).is_ready() {
            Poll::Ready(Err(INTERRUPTED))
        } else {
            check.as_mut().poll(cx)
        }
    })
    .await
}

// Both password derivation and file operations stay off the UI thread.
async fn worker<T: Send + 'static>(
    task: impl FnOnce() -> Result<T, &'static str> + Send + 'static,
) -> Result<T, &'static str> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("mt-lock".into())
        .spawn(move || {
            let _ = tx.send(task());
        })
        .map_err(|_| "无法启动锁屏任务")?;
    rx.await.map_err(|_| "锁屏任务中断")?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_paused_and_in_memory_never_lock() {
        let mut lock = Config::default();
        assert!(!available(&lock, false));
        lock.enabled = true;
        assert!(available(&lock, false));
        assert!(!available(&lock, true));
        lock.paused = true;
        assert!(!available(&lock, false));
    }

    #[test]
    fn closed_curtain_preempts_a_pending_or_completed_password_check() {
        use std::future::{pending, ready};
        use std::task::{Context, Waker};
        let mut cx = Context::from_waker(Waker::noop());
        let (tx, mut rx) = unbounded_channel();
        {
            let mut wait = pin!(verify_until_closed(&mut rx, pending()));
            assert!(wait.as_mut().poll(&mut cx).is_pending());
            assert!(tx.send(Request::Closed).is_ok());
            assert_eq!(wait.as_mut().poll(&mut cx), Poll::Ready(Err(INTERRUPTED)));
        }
        assert!(tx.send(Request::Closed).is_ok());
        assert_eq!(
            pin!(verify_until_closed(&mut rx, ready(Ok(true)))).poll(&mut cx),
            Poll::Ready(Err(INTERRUPTED))
        );
        assert_eq!(
            pin!(verify_until_closed(&mut rx, ready(Ok(false)))).poll(&mut cx),
            Poll::Ready(Ok(false))
        );
        drop(tx);
        assert_eq!(
            pin!(verify_until_closed(&mut rx, pending())).poll(&mut cx),
            Poll::Ready(Err(INTERRUPTED))
        );
    }

    #[test]
    fn paused_lock_reserves_its_shortcut_but_disabled_modules_do_not() {
        let mut lock = Config::default();
        let mut launcher = activation::Activation::default();
        let mut clips = Prefs::default();
        lock.hotkey = "alt+space".into();
        assert!(conflict_message(&lock, &launcher, &clips).is_none());
        lock.enabled = true;
        lock.paused = true;
        assert!(
            conflict_message(&lock, &launcher, &clips)
                .unwrap()
                .contains("启动面板")
        );
        launcher.enabled = false;
        assert!(conflict_message(&lock, &launcher, &clips).is_none());
        lock.hotkey = "Alt+C".into();
        assert!(
            conflict_message(&lock, &launcher, &clips)
                .unwrap()
                .contains("剪贴板")
        );
        clips.enabled = false;
        assert!(conflict_message(&lock, &launcher, &clips).is_none());
    }
}
