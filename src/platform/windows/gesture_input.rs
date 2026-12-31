//! Only the input thread owns the hooks. It records points during a press,
//! coalesces live frames, and restores ordinary clicks after leaving the hook.
use super::gesture_admin::{self, AdminClient};
use super::{
    GESTURE_TAG,
    gesture_actions::{Actions, Target},
    gesture_overlay::GestureOverlay,
};
use crate::gestures::{Action, Config, Matcher, Outcome, Point, Rule, Stroke, Trigger};
use std::{
    cell::RefCell,
    collections::VecDeque,
    panic::catch_unwind,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering::SeqCst},
        mpsc::{self, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tokio::sync::{mpsc as events, watch};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
    System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
    UI::{Input::KeyboardAndMouse as key, WindowsAndMessaging::*},
};

static LAUNCHER: AtomicIsize = AtomicIsize::new(0);
pub(super) static LAUNCHER_REVISION: AtomicUsize = AtomicUsize::new(0);

pub(super) fn launcher_window(hwnd: HWND, visible: bool) {
    let handle = hwnd.0 as isize;
    let changed = if visible {
        LAUNCHER.swap(handle, SeqCst) != handle
    } else {
        LAUNCHER.compare_exchange(handle, 0, SeqCst, SeqCst).is_ok()
    };
    if changed {
        LAUNCHER_REVISION.fetch_add(1, SeqCst);
    }
}

pub enum GestureEvent {
    HideLauncher(LauncherRequest),
    Error(&'static str),
    AdminStopped,
}

pub struct LauncherRequest(Target);

impl LauncherRequest {
    pub fn current(&self) -> bool {
        self.0.valid()
    }
}

pub struct Frame {
    points: Vec<Point>,
    trail: bool,
    label: Option<String>,
    finished: bool,
    target: Target,
    serial: Arc<AtomicUsize>,
    id: usize,
}

thread_local! {
    // Accessed only from NSH run_on_main_thread closures.
    static OVERLAY: RefCell<GestureOverlay> = RefCell::default();
    // Populated only for the dedicated input thread's message loop.
    static INPUT: RefCell<Option<Listener>> = const { RefCell::new(None) };
}

impl Frame {
    pub fn present(&self, reduced_motion: bool) -> bool {
        OVERLAY.with_borrow_mut(|overlay| {
            if self.serial.load(SeqCst) != self.id || !self.target.current() {
                overlay.clear();
                return false;
            }
            overlay.show(&self.points, self.trail, self.label.as_deref());
            if self.finished {
                overlay.finish(reduced_motion);
            }
            self.finished && !reduced_motion
        })
    }

    pub fn tick() {
        OVERLAY.with_borrow_mut(GestureOverlay::tick);
    }

    pub fn clear() {
        OVERLAY.with_borrow_mut(GestureOverlay::clear);
    }
}

struct Press {
    stroke: Stroke,
    threshold: u32,
    target: Target,
    released: Instant,
    id: usize,
    published: usize,
}

enum Job {
    Rule(Rule),
    ContextMenu(Point),
}

struct Listener {
    matcher: Matcher,
    epoch: Arc<AtomicUsize>,
    serial: Arc<AtomicUsize>,
    held: Option<Press>,
    completed: VecDeque<Press>,
    frames: watch::Sender<Option<Arc<Frame>>>,
    jobs: SyncSender<(Target, Job, Instant)>,
    admin_ready: Arc<AtomicBool>,
    events: events::Sender<GestureEvent>,
}

const PUMP: u32 = WM_APP + 1;
const QUEUE_SIZE: usize = 4;
const STOPPED: usize = usize::MAX;

impl Listener {
    fn interrupt(&self) {
        // A click or key may change the selection *inside* the same window.
        // Invalidate pending actions without changing the blocked bit.
        let _ = self
            .epoch
            .try_update(SeqCst, SeqCst, |n| (n & 1 == 0).then(|| n.wrapping_add(2)));
    }

    fn mouse(&mut self, message: u32, sample: &MSLLHOOKSTRUCT) -> bool {
        if sample.dwExtraInfo == GESTURE_TAG || sample.flags & LLMHF_INJECTED != 0 {
            return false;
        }
        let config = self.matcher.config();
        let (down, up) = match config.trigger {
            Trigger::Right => (WM_RBUTTONDOWN, WM_RBUTTONUP),
            Trigger::Middle => (WM_MBUTTONDOWN, WM_MBUTTONUP),
            trigger => {
                let button = if trigger == Trigger::X1 {
                    XBUTTON1
                } else {
                    XBUTTON2
                };
                if (sample.mouseData >> 16) as u16 == button {
                    (WM_XBUTTONDOWN, WM_XBUTTONUP)
                } else {
                    (0, 0)
                }
            }
        };
        let point = Point {
            x: sample.pt.x,
            y: sample.pt.y,
        };
        let interrupt = matches!(
            message,
            WM_LBUTTONDOWN
                | WM_RBUTTONDOWN
                | WM_MBUTTONDOWN
                | WM_XBUTTONDOWN
                | WM_MOUSEWHEEL
                | WM_MOUSEHWHEEL
        );
        if interrupt && message != down {
            self.interrupt();
        }
        if let Some(press) = &mut self.held {
            if message == up || message == WM_MOUSEMOVE {
                press
                    .stroke
                    .sample(point, Instant::now(), config.timeout_ms);
                if message == up {
                    press.released = Instant::now();
                    if self.completed.len() == QUEUE_SIZE {
                        self.completed.pop_front();
                    }
                    self.completed.push_back(self.held.take().unwrap());
                    wake();
                    return true;
                }
            } else if interrupt {
                press.stroke.cancel();
                wake();
                // If Windows lost an Up, do not recognize the next pair.
                return message == down;
            }
            return false;
        }
        if message != down {
            return false;
        }
        let generation = self.epoch.load(SeqCst);
        if generation & 1 != 0 || !unmodified(config.trigger) {
            self.interrupt();
            return false;
        }
        let Some(target) = Target::at(
            point,
            Some(LAUNCHER.load(SeqCst)),
            self.admin_ready.load(SeqCst),
        ) else {
            self.interrupt();
            return false;
        };
        if !self.matcher.permits(
            target.process(),
            config.suppress_fullscreen && target.fullscreen(),
        ) {
            self.interrupt();
            return false;
        }
        self.held = Some(Press {
            target: target.with_epoch(self.epoch.clone(), generation),
            threshold: if config.dpi_aware {
                config.effective_threshold(Target::scale(point))
            } else {
                config.threshold
            },
            stroke: Stroke::begin(point, Instant::now()),
            released: Instant::now(),
            id: self.serial.fetch_add(1, SeqCst) + 1,
            published: 0,
        });
        wake();
        true
    }

    fn pump(&mut self) -> bool {
        let config = self.matcher.config();
        while let Some(mut press) = self.completed.pop_front() {
            let latest = self.serial.load(SeqCst) == press.id;
            if latest {
                self.frames.send_replace(None);
            }
            if !press.target.valid() {
                continue;
            }
            match press.stroke.outcome() {
                Outcome::Click => {
                    if press.target.admin_target().is_some() {
                        let at = *press.stroke.points.last().unwrap();
                        if self
                            .jobs
                            .try_send((press.target, Job::ContextMenu(at), press.released))
                            .is_err()
                        {
                            let _ = self
                                .events
                                .try_send(GestureEvent::Error("无法恢复右键菜单"));
                        }
                    } else if !restore_click(&press, config.trigger) {
                        let _ = self
                            .events
                            .try_send(GestureEvent::Error("无法恢复鼠标点击"));
                    }
                }
                Outcome::Cancelled => {}
                Outcome::Stroke => {
                    let Some(rule) = self.render(&mut press, true, latest) else {
                        continue;
                    };
                    let action = rule.action;
                    if action == Action::NoOp {
                        continue;
                    }
                    if press.target.is_launcher()
                        && matches!(action, Action::CloseWindow | Action::Minimize)
                    {
                        let _ = self
                            .events
                            .try_send(GestureEvent::HideLauncher(LauncherRequest(press.target)));
                    } else if self
                        .jobs
                        .try_send((press.target, Job::Rule(rule.clone()), press.released))
                        .is_err()
                    {
                        let _ = self
                            .events
                            .try_send(GestureEvent::Error("手势操作繁忙，请稍后重试"));
                    }
                }
            }
        }
        let Some(mut press) = self.held.take() else {
            return false;
        };
        press.stroke.expire(Instant::now(), config.timeout_ms);
        if !press.target.valid() {
            press.stroke.cancel();
        }
        if press.stroke.outcome() == Outcome::Cancelled || press.published == 0 {
            self.frames.send_replace(None);
        }
        if press.stroke.outcome() == Outcome::Stroke && press.published != press.stroke.points.len()
        {
            self.render(&mut press, false, true);
        }
        press.published = press.stroke.points.len();
        let active = press.stroke.outcome() != Outcome::Cancelled;
        self.held = Some(press);
        active
    }

    fn render(&self, press: &mut Press, finished: bool, latest: bool) -> Option<&Rule> {
        let config = self.matcher.config();
        let points = &mut press.stroke.points;
        let action = if finished || config.show_name {
            self.matcher
                .identify_at(points, press.target.process(), press.threshold)
        } else {
            None
        };
        if latest && (config.trail || config.show_name) {
            let label = config.show_name.then(|| match action {
                Some(rule) if !press.target.allows(rule.action) => "此窗口不支持该动作".to_owned(),
                Some(rule) if rule.action != Action::NoOp => {
                    rule.label().chars().take(48).collect()
                }
                _ => "手势无动作".to_owned(),
            });
            self.frames.send_replace(Some(Arc::new(Frame {
                points: frame_points(points, config.trail, finished),
                label,
                trail: config.trail,
                finished,
                target: press.target.clone(),
                serial: self.serial.clone(),
                id: press.id,
            })));
        }
        action.filter(|r| press.target.allows(r.action))
    }
}

// The GUI shares one snapshot with the watch channel. A caption needs only
// the monitor under the tip, and the last frame owns the completed stroke.
fn frame_points(points: &mut Vec<Point>, trail: bool, finished: bool) -> Vec<Point> {
    if !trail {
        points.last().copied().into_iter().collect()
    } else if finished {
        std::mem::take(points)
    } else {
        points.clone()
    }
}

fn run_job(
    actions: &mut Actions,
    client: Option<&mut AdminClient>,
    target: &Target,
    job: Job,
) -> Result<(), &'static str> {
    if let Some((handle, pid)) = target.admin_target() {
        let admin = client.ok_or("管理员窗口支持已停止")?;
        match job {
            Job::ContextMenu(point) => {
                let mut p = POINT::default();
                // SAFETY: never move the cursor. Recheck the release position
                // before requesting the foreground application's menu.
                if unsafe { GetCursorPos(&mut p) }.is_err()
                    || p.x.abs_diff(point.x).saturating_add(p.y.abs_diff(point.y)) > 8
                    || !target.same_window(Point { x: p.x, y: p.y })
                    || !target.valid()
                {
                    return Ok(());
                }
                admin.context_menu(handle, pid)
            }
            Job::Rule(rule) if target.valid() && gesture_admin::permitted(rule.action) => {
                admin.execute(handle, pid, rule.action)
            }
            _ => Err("管理员窗口操作已取消"),
        }
    } else if let Job::Rule(rule) = job {
        actions.execute_rule(target, &rule)
    } else {
        Ok(())
    }
}

fn wake() {
    // SAFETY: this callback is on the thread that owns the message queue.
    unsafe {
        let _ = PostThreadMessageW(GetCurrentThreadId(), PUMP, WPARAM(0), LPARAM(0));
    }
}

fn unmodified(trigger: Trigger) -> bool {
    [key::VK_CONTROL, key::VK_SHIFT, key::VK_MENU, key::VK_LWIN, key::VK_RWIN, key::VK_LBUTTON,
     key::VK_RBUTTON, key::VK_MBUTTON, key::VK_XBUTTON1, key::VK_XBUTTON2].into_iter().all(|vk| {
        matches!((trigger, vk), (Trigger::Right, key::VK_RBUTTON) | (Trigger::Middle, key::VK_MBUTTON)
            | (Trigger::X1, key::VK_XBUTTON1) | (Trigger::X2, key::VK_XBUTTON2))
            // SAFETY: only check whether another button or modifier is held.
            || unsafe { key::GetAsyncKeyState(i32::from(vk.0)) >= 0 }
    })
}

fn click_pair(trigger: Trigger) -> [key::INPUT; 2] {
    let (down, up, data) = match trigger {
        Trigger::Right => (key::MOUSEEVENTF_RIGHTDOWN, key::MOUSEEVENTF_RIGHTUP, 0),
        Trigger::Middle => (key::MOUSEEVENTF_MIDDLEDOWN, key::MOUSEEVENTF_MIDDLEUP, 0),
        Trigger::X1 => (key::MOUSEEVENTF_XDOWN, key::MOUSEEVENTF_XUP, XBUTTON1),
        Trigger::X2 => (key::MOUSEEVENTF_XDOWN, key::MOUSEEVENTF_XUP, XBUTTON2),
    };
    [down, up].map(|flags| key::INPUT {
        r#type: key::INPUT_MOUSE,
        Anonymous: key::INPUT_0 {
            mi: key::MOUSEINPUT {
                dwFlags: flags,
                mouseData: data.into(),
                dwExtraInfo: GESTURE_TAG,
                ..Default::default()
            },
        },
    })
}

fn restore_click(press: &Press, trigger: Trigger) -> bool {
    let mut p = POINT::default();
    let last = press.stroke.points.last().unwrap();
    // SAFETY: restore just the swallowed pair and never move the pointer.
    unsafe {
        if GetCursorPos(&mut p).is_err()
            || !press.target.same_window(Point { x: p.x, y: p.y })
            || p.x.abs_diff(last.x).saturating_add(p.y.abs_diff(last.y)) > 8
            || !press.target.valid()
        {
            return true;
        }
        let pair = click_pair(trigger);
        let size = size_of::<key::INPUT>() as i32;
        match key::SendInput(&pair, size) {
            2 => true,
            1 => key::SendInput(&pair[1..], size) == 1,
            _ => false,
        }
    }
}

unsafe extern "system" fn mouse(code: i32, msg: WPARAM, data: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32
        && data.0 != 0
        && catch_unwind(|| {
            // SAFETY: Windows owns a live sample for the duration of HC_ACTION.
            let sample = unsafe { &*(data.0 as *const MSLLHOOKSTRUCT) };
            INPUT.with(|state| {
                state
                    .try_borrow_mut()
                    .is_ok_and(|mut s| s.as_mut().is_some_and(|l| l.mouse(msg.0 as u32, sample)))
            })
        })
        .unwrap_or(false)
    {
        return LRESULT(1);
    }
    // SAFETY: all events not owned by us continue unchanged.
    unsafe { CallNextHookEx(None, code, msg, data) }
}

unsafe extern "system" fn cancel_on_key(code: i32, msg: WPARAM, data: LPARAM) -> LRESULT {
    // A key press cancels an ongoing stroke. No key identity or text is needed.
    if code == HC_ACTION as i32 && data.0 != 0 && matches!(msg.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN)
        // SAFETY: read only the marker on this Windows-provided event.
        && unsafe { (*(data.0 as *const KBDLLHOOKSTRUCT)).dwExtraInfo != GESTURE_TAG }
    {
        let _ = catch_unwind(|| {
            INPUT.with(|state| {
                if let Ok(mut state) = state.try_borrow_mut()
                    && let Some(listener) = state.as_mut()
                {
                    listener.interrupt();
                    if let Some(press) = &mut listener.held {
                        press.stroke.cancel();
                        wake();
                    }
                }
            })
        });
    }
    // SAFETY: never intercept any keyboard event.
    unsafe { CallNextHookEx(None, code, msg, data) }
}

struct Hook(HHOOK);
impl Drop for Hook {
    fn drop(&mut self) {
        // SAFETY: this hook is owned by this input thread alone.
        unsafe {
            let _ = UnhookWindowsHookEx(self.0);
        }
    }
}

fn hooks() -> windows::core::Result<(Hook, Hook)> {
    // SAFETY: both callbacks and the module stay loaded for the process
    // lifetime. A failed second registration drops the first immediately.
    unsafe {
        let module = Some(GetModuleHandleW(None)?.into());
        let mouse = Hook(SetWindowsHookExW(WH_MOUSE_LL, Some(mouse), module, 0)?);
        let keyboard = Hook(SetWindowsHookExW(
            WH_KEYBOARD_LL,
            Some(cancel_on_key),
            module,
            0,
        )?);
        Ok((mouse, keyboard))
    }
}

fn listen(listener: Listener, ready: mpsc::Sender<u32>) -> windows::core::Result<()> {
    let mut msg = MSG::default();
    let epoch = listener.epoch.clone();
    // SAFETY: the queue is created before advertising the thread id. Hooks
    // are dropped on this thread, including on partial installation failure.
    unsafe {
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
        let mut installed = hooks()?;
        let renew = SetTimer(None, 0, 5000, None);
        INPUT.set(Some(listener));
        let _ = ready.send(GetCurrentThreadId());
        let mut timer = 0;
        let mut stopping = None;
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if epoch.load(SeqCst) == STOPPED {
                // Remain the owner of a swallowed Down until its physical Up.
                // Cancelled strokes never produce input or a context menu.
                let since = stopping.get_or_insert_with(Instant::now);
                if INPUT.with_borrow(|s| s.as_ref().is_none_or(|l| l.held.is_none()))
                    || since.elapsed() >= Duration::from_secs(5)
                {
                    break;
                }
                if timer == 0 {
                    timer = SetTimer(None, 0, 100, None);
                    if timer == 0 {
                        break;
                    }
                }
                continue;
            }
            if msg.message == WM_TIMER && msg.wParam.0 == renew {
                // Windows can silently uninstall a low-level hook on timeout.
                // Renew the pair only between strokes or after cancellation.
                let idle = INPUT.with_borrow(|s| {
                    s.as_ref().is_none_or(|l| {
                        l.held
                            .as_ref()
                            .is_none_or(|p| p.stroke.outcome() == Outcome::Cancelled)
                    })
                });
                if idle {
                    match hooks() {
                        Ok(pair) => {
                            let _old = std::mem::replace(&mut installed, pair);
                        }
                        Err(_) => break,
                    }
                }
                continue;
            }
            if msg.message != PUMP && msg.message != WM_TIMER {
                continue;
            }
            let active = INPUT.with_borrow_mut(|s| s.as_mut().is_some_and(Listener::pump));
            if active && timer == 0 {
                timer = SetTimer(None, 0, 16, None);
            } else if !active && timer != 0 {
                let _ = KillTimer(None, timer);
                timer = 0;
            }
        }
        if timer != 0 {
            let _ = KillTimer(None, timer);
        }
        if renew != 0 {
            let _ = KillTimer(None, renew);
        }
        drop(installed);
        epoch.store(STOPPED, SeqCst);
        INPUT.set(None);
    }
    Ok(())
}

pub struct GestureService {
    epoch: Arc<AtomicUsize>,
    authorization: Option<Authorization>,
    worker: Option<JoinHandle<()>>,
    actions: Option<JoinHandle<()>>,
    thread_id: u32,
}

// Reusable only within the lifetime of an explicitly enabled session. The
// mutex is never acquired on the GUI or the input thread.
#[derive(Clone)]
pub(crate) struct Authorization(Arc<std::sync::Mutex<AdminClient>>);

impl Authorization {
    fn alive(&self) -> bool {
        self.0.lock().is_ok_and(|client| client.alive())
    }
}

pub struct GestureUpdates {
    pub events: events::Receiver<GestureEvent>,
    pub frames: watch::Receiver<Option<Arc<Frame>>>,
}

impl GestureService {
    pub(crate) fn authorization(&self) -> Option<Authorization> {
        self.authorization.clone()
    }

    pub(crate) fn start(
        config: Config,
        previous: Option<Authorization>,
    ) -> Result<(Self, GestureUpdates), &'static str> {
        const ERROR: &str = "无法启用鼠标手势，请重试";
        config.validate()?;
        if !config.enabled {
            return Err("鼠标手势未启用");
        }
        // Odd generations are blocked. No queued job from a previous
        // generation can become valid when the user returns to the desktop.
        let epoch = Arc::new(AtomicUsize::new(1));
        let authorization = match (config.admin, previous) {
            (false, _) => None,
            (true, Some(active)) if active.alive() => Some(active),
            (true, _) => Some(Authorization(Arc::new(std::sync::Mutex::new(
                gesture_admin::start()?,
            )))),
        };
        let mut admin = authorization.clone();
        let admin_ready = Arc::new(AtomicBool::new(admin.is_some()));
        let ready_for_admin = admin_ready.clone();
        let (jobs, queue) = mpsc::sync_channel::<(Target, Job, Instant)>(QUEUE_SIZE);
        let (events, messages) = events::channel(8);
        let (frames, pictures) = watch::channel(None);
        let errors = events.clone();
        let actions = thread::Builder::new()
            .name("mt-gesture-actions".into())
            .spawn(move || {
                let mut actions = Actions::default();
                loop {
                    if admin.as_ref().is_some_and(|c| !c.alive()) {
                        ready_for_admin.store(false, SeqCst);
                        admin = None;
                        let _ = errors.try_send(GestureEvent::AdminStopped);
                    }
                    let (target, job, time) = if admin.is_some() {
                        match queue.recv_timeout(Duration::from_millis(500)) {
                            Ok(task) => task,
                            Err(mpsc::RecvTimeoutError::Timeout) => continue,
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    } else if let Ok(task) = queue.recv() {
                        task
                    } else {
                        break;
                    };
                    let mut guard = if target.admin_target().is_some() {
                        admin.as_ref().and_then(|a| a.0.lock().ok())
                    } else {
                        None
                    };
                    if time.elapsed() < Duration::from_millis(250)
                        && target.valid()
                        && let Err(err) = run_job(&mut actions, guard.as_deref_mut(), &target, job)
                    {
                        let _ = errors.try_send(GestureEvent::Error(err));
                    }
                }
            })
            .map_err(|_| ERROR)?;
        let listener = Listener {
            matcher: Matcher::new(config),
            admin_ready,
            epoch: epoch.clone(),
            serial: Arc::default(),
            jobs,
            events,
            frames,
            held: None,
            completed: VecDeque::with_capacity(QUEUE_SIZE),
        };
        let (ready, id) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("mt-gesture-input".into())
            .spawn(move || {
                let _ = listen(listener, ready);
            })
            .map_err(|_| ERROR)?;
        let Ok(thread_id) = id.recv() else {
            let _ = worker.join();
            let _ = actions.join();
            return Err(ERROR);
        };
        Ok((
            Self {
                epoch,
                authorization,
                thread_id,
                worker: Some(worker),
                actions: Some(actions),
            },
            GestureUpdates {
                events: messages,
                frames: pictures,
            },
        ))
    }

    pub fn block(&self, blocked: bool) {
        let _ = self.epoch.try_update(SeqCst, SeqCst, |n| {
            (n != STOPPED && (n & 1 != 0) != blocked).then(|| n + 1)
        });
    }

    pub fn retire(self) {
        self.block(true);
        // The UI must remain responsive if the button is still held or a
        // previous folder operation is waiting for the Shell to finish.
        let _ = thread::Builder::new()
            .name("mt-gesture-stop".into())
            .spawn(move || drop(self));
    }
}

impl Drop for GestureService {
    fn drop(&mut self) {
        // Even if posting fails because the queue is full, the stop flag is
        // checked before processing the next message.
        if self.epoch.swap(STOPPED, SeqCst) != STOPPED {
            // SAFETY: the thread id belongs to the worker with this epoch.
            unsafe {
                let _ = PostThreadMessageW(self.thread_id, PUMP, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        if let Some(actions) = self.actions.take() {
            let _ = actions.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frames_only_copy_live_trails_and_reuse_completed_storage() {
        let mut points = vec![Point { x: 2, y: 4 }, Point { x: 22, y: 24 }];
        let start = points.as_ptr();
        assert_eq!(frame_points(&mut points, false, false), points[1..]);
        let live = frame_points(&mut points, true, false);
        assert_eq!(live, points);
        assert_ne!(live.as_ptr(), start);
        let last = frame_points(&mut points, true, true);
        assert_eq!(last.as_ptr(), start);
        assert!(points.is_empty());
    }
    #[test]
    fn click_replay_preserves_button_and_has_no_motion() {
        for trigger in [Trigger::Right, Trigger::Middle, Trigger::X1, Trigger::X2] {
            let [down, up] = click_pair(trigger);
            // SAFETY: click_pair initializes the mouse member only.
            let (down, up) = unsafe { (down.Anonymous.mi, up.Anonymous.mi) };
            assert_eq!(down.dwExtraInfo, GESTURE_TAG);
            assert_eq!(up.dwExtraInfo, GESTURE_TAG);
            assert_eq!(down.mouseData, up.mouseData);
            assert!(!down.dwFlags.contains(key::MOUSEEVENTF_MOVE));
            assert_ne!(down.dwFlags, up.dwFlags);
        }
    }
}
