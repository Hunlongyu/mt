//! Keep the accessibility client and its subscription on a single MTA.
use super::{
    Anchor, Caret, Source, TargetId, TextTarget, Viewport, anchor, automation::Automation, locate,
};
use nsh_platform_windows::windows::Win32::System::Com::{
    COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize,
};
use std::{
    sync::mpsc::{self, Receiver, SyncSender},
    thread::{self, JoinHandle},
    time::Duration,
};
use tokio::sync::oneshot;

const LOOKUP_LIMIT: Duration = Duration::from_millis(150);

struct Request {
    target: TargetId,
    reply: oneshot::Sender<Option<Caret>>,
}

struct Apartment;

impl Apartment {
    fn enter() -> Option<Self> {
        // SAFETY: initialization and cleanup are paired on the dedicated
        // worker, and no COM object leaves that thread.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .ok()?;
        Some(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: all COM interfaces have already gone out of scope.
        unsafe { CoUninitialize() }
    }
}

fn run(inbox: Receiver<Request>) {
    let apartment = Apartment::enter();
    let automation = apartment.as_ref().and_then(|_| Automation::new());
    for request in inbox {
        if request.reply.is_closed() {
            continue;
        }
        let Some(target) = TextTarget::capture().filter(|t| t.id == request.target) else {
            continue;
        };
        let Some(view) = Viewport::capture(target.foreground, target.info.hwndCaret) else {
            continue;
        };
        let result = locate(|source| {
            if request.reply.is_closed() || !target.is_current() {
                return None;
            }
            if apartment.is_none() && matches!(source, Source::Msaa | Source::Editor) {
                return None;
            }
            view.accept(target.probe(source, automation.as_ref())?)
        });
        let _ = request.reply.send(result);
    }
}

pub struct CaretLocator {
    sender: Option<SyncSender<Request>>,
    thread: Option<JoinHandle<()>>,
}

impl CaretLocator {
    pub fn new() -> Self {
        let (sender, inbox) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("mt-caret".into())
            .spawn(move || run(inbox))
            .ok();
        Self {
            sender: Some(sender),
            thread,
        }
    }

    pub fn query(&self, target: &TextTarget) -> impl Future<Output = Option<Anchor>> + use<> {
        let (reply, answer) = oneshot::channel();
        if let Some(sender) = &self.sender {
            // An occupied provider must not grow an unbounded input backlog.
            let _ = sender.try_send(Request {
                target: target.id,
                reply,
            });
        }
        async move {
            let result = tokio::time::timeout(LOOKUP_LIMIT, answer)
                .await
                .ok()?
                .ok()??;
            // Only the NSH owner can read the current display list.
            anchor(result)
        }
    }
}

impl Drop for CaretLocator {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
