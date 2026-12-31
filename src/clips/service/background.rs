//! Each reader opens and closes its own read-only connection. Never hold a
//! clipboard handle or write lock while searching, copying or checking a backup.
use super::*;
use crate::clips::store::ReadSource;

struct Request {
    query: Query,
    select: Option<usize>,
    cancel: Arc<AtomicBool>,
}

pub(super) struct Searches {
    send: Option<mpsc::Sender<Request>>,
    current: Option<Arc<AtomicBool>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Searches {
    pub fn new(source: ReadSource, events: UnboundedSender<Event>) -> Result<Self, String> {
        let (send, receive) = mpsc::channel::<Request>();
        let thread = thread::Builder::new()
            .name("mt-clipboard-search".into())
            .spawn(move || {
                for request in receive {
                    let Request {
                        query,
                        select,
                        cancel,
                    } = request;
                    if cancel.load(Ordering::Acquire) {
                        continue;
                    }
                    let result = source.open(cancel.clone()).and_then(|reader| {
                        rows(&reader, &query, query.limit, select, Some(cancel.clone()))
                    });
                    if !cancel.load(Ordering::Acquire)
                        && events.send(result.unwrap_or_else(Event::Error)).is_err()
                    {
                        break;
                    }
                }
            })
            .map_err(|_| "无法启动剪贴板搜索")?;
        Ok(Self {
            send: Some(send),
            current: None,
            thread: Some(thread),
        })
    }

    pub fn cancel(&mut self) {
        if let Some(old) = self.current.take() {
            old.store(true, Ordering::Release);
        }
    }

    pub fn start(&mut self, query: Query, select: Option<usize>) -> Result<(), String> {
        self.cancel();
        let cancel = Arc::new(AtomicBool::new(false));
        self.current = Some(cancel.clone());
        self.send
            .as_ref()
            .ok_or("剪贴板搜索已停止")?
            .send(Request {
                query,
                select,
                cancel,
            })
            .map_err(|_| "剪贴板搜索已停止".into())
    }
}

impl Drop for Searches {
    fn drop(&mut self) {
        self.cancel();
        self.send.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub(super) struct Backup {
    cancel: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<Result<(), String>>>,
    pub manual: bool,
}

impl Backup {
    pub fn start(source: ReadSource, manual: bool) -> Result<Self, String> {
        Self::spawn(manual, move |done| {
            source.open(done.clone())?.backup_until(&done)
        })
    }

    pub(super) fn spawn(
        manual: bool,
        operation: impl FnOnce(Arc<AtomicBool>) -> Result<(), String> + Send + 'static,
    ) -> Result<Self, String> {
        let cancel = Arc::new(AtomicBool::new(false));
        let done = cancel.clone();
        let thread = thread::Builder::new()
            .name("mt-clipboard-backup".into())
            .spawn(move || operation(done))
            .map_err(|_| "无法启动剪贴板备份")?;
        Ok(Self {
            cancel,
            thread: Some(thread),
            manual,
        })
    }

    pub fn finished(&self) -> bool {
        self.thread
            .as_ref()
            .is_none_or(thread::JoinHandle::is_finished)
    }

    pub fn finish(&mut self) -> Result<(), String> {
        self.thread
            .take()
            .ok_or("备份任务已结束")?
            .join()
            .map_err(|_| "备份任务异常退出")?
    }
}

impl Drop for Backup {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
