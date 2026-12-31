//! A hover can open MT without taking foreground ownership. A quick click in
//! that same external window sends MT neither a focus change nor a mouse event.
use super::super::BrowseInput;
use nsh_core::element::run_on_main_thread;
use std::{cell::RefCell, panic::catch_unwind};
use tokio::sync::mpsc;
use windows::Win32::{
    Foundation::{LPARAM, LRESULT, POINT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::{
        CallNextHookEx, HC_ACTION, HHOOK, MSLLHOOKSTRUCT, SetWindowsHookExW, UnhookWindowsHookEx,
        WH_MOUSE_LL, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_RBUTTONDOWN, WM_XBUTTONDOWN,
    },
};

// The NSH engine that polls edges is separate from the Win32 message pump.
// Low-level callbacks must be registered on a thread dispatching messages.
struct Observer {
    hook: HHOOK,
    send: mpsc::Sender<POINT>,
}

thread_local! {
    static ACTIVE: RefCell<Option<Observer>> = const { RefCell::new(None) };
}

impl Drop for Observer {
    fn drop(&mut self) {
        // SAFETY: this UI-thread registration is owned by this observer.
        let _ = unsafe { UnhookWindowsHookEx(self.hook) };
    }
}

unsafe extern "system" fn observe(code: i32, msg: WPARAM, data: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32
        && data.0 != 0
        && matches!(
            msg.0 as u32,
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN
        )
    {
        let _ = catch_unwind(|| {
            // SAFETY: a low-level mouse message borrows this sample only for
            // the call. Defer window queries until after returning to Windows.
            let point = unsafe { (*(data.0 as *const MSLLHOOKSTRUCT)).pt };
            ACTIVE.with(|slot| {
                if let Ok(current) = slot.try_borrow()
                    && let Some(observer) = current.as_ref()
                {
                    let _ = observer.send.try_send(point);
                }
            });
        });
    }
    // SAFETY: this observer never consumes or replays input.
    unsafe { CallNextHookEx(None, code, msg, data) }
}

pub(crate) struct Clicks {
    events: mpsc::Receiver<POINT>,
    fallback: BrowseInput,
}

impl Clicks {
    pub(crate) fn new() -> Self {
        let (send, events) = mpsc::channel(4);
        drop(run_on_main_thread(move || {
            if send.is_closed() {
                return;
            }
            ACTIVE.take();
            // SAFETY: the platform UI thread owns and pumps the hook.
            // The callback lives in this executable for its entire lifetime.
            let hook = unsafe {
                GetModuleHandleW(None).ok().and_then(|module| {
                    SetWindowsHookExW(WH_MOUSE_LL, Some(observe), Some(module.into()), 0).ok()
                })
            };
            if let Some(hook) = hook {
                ACTIVE.set(Some(Observer { hook, send }));
            }
        }));
        Self {
            events,
            fallback: BrowseInput::new(),
        }
    }

    pub(crate) fn outside(&mut self) -> bool {
        while let Ok(point) = self.events.try_recv() {
            if BrowseInput::outside(point) {
                return true;
            }
        }
        self.events.is_closed() && self.fallback.pressed_outside()
    }
}

impl Drop for Clicks {
    fn drop(&mut self) {
        self.events.close();
        drop(run_on_main_thread(|| {
            // A delayed cleanup must never unregister a newer visit.
            if ACTIVE.with_borrow(|s| s.as_ref().is_some_and(|o| o.send.is_closed())) {
                ACTIVE.take();
            }
        }));
    }
}
