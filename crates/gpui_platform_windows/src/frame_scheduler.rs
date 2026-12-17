//! Lets the `VSyncProvider` thread sleep until there is something to do.
//!
//! The thread waits on one Win32 event. A window that wants a frame sets it, as
//! do a window that is shown, hidden or cloaked and a graphics device that is
//! removed. While none of that happens, the thread doesn't run.

use std::{
    cell::RefCell,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
};

use anyhow::{Context as _, Result};
use gpui_util::ResultExt;
use windows::{
    Win32::{
        Foundation::{HANDLE, HWND, WAIT_OBJECT_0},
        System::Threading::{
            CreateEventW, GetCurrentProcessId, GetCurrentThreadId, INFINITE, SetEvent,
            WaitForSingleObject,
        },
        UI::{
            Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent},
            WindowsAndMessaging::{
                EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED, WINEVENT_OUTOFCONTEXT,
            },
        },
    },
    core::Owned,
};

/// Wakes one `VSyncProvider` thread.
pub(crate) struct FrameScheduler {
    /// Resets itself when the thread wakes.
    event: Owned<HANDLE>,
    stopped: AtomicBool,
}

// SAFETY: event handles can be used from any thread, and `event` is only closed
// when the last reference to the scheduler is dropped.
unsafe impl Send for FrameScheduler {}
unsafe impl Sync for FrameScheduler {}

impl FrameScheduler {
    pub(crate) fn new() -> Result<Self> {
        // SAFETY: the new handle has no other owner.
        let event = unsafe { Owned::new(CreateEventW(None, false, false, None)?) };
        Ok(Self {
            event,
            stopped: AtomicBool::new(false),
        })
    }

    /// The event to signal to wake the thread.
    pub(crate) fn event(&self) -> HANDLE {
        *self.event
    }

    pub(crate) fn wake(&self) {
        // SAFETY: `self` keeps the handle open.
        unsafe { SetEvent(*self.event) }.log_err();
    }

    /// Makes the thread exit. Doesn't wait for it.
    pub(crate) fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        self.wake();
    }

    pub(crate) fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    /// Sleeps until a wake, which may have come before the call. Returns false
    /// once the scheduler is stopped.
    pub(crate) fn wait(&self) -> bool {
        // SAFETY: `self` keeps the handle open.
        let result = unsafe { WaitForSingleObject(*self.event, INFINITE) };
        if result != WAIT_OBJECT_0 {
            log::error!("waiting for a frame request failed: {result:?}");
            return false;
        }
        !self.is_stopped()
    }
}

/// One window's request for a frame.
pub(crate) struct FrameRequest {
    wanted: AtomicBool,
    scheduler: Arc<FrameScheduler>,
}

impl FrameRequest {
    pub(crate) fn new(scheduler: Arc<FrameScheduler>) -> Self {
        Self {
            wanted: AtomicBool::new(false),
            scheduler,
        }
    }

    /// Asks for a frame on the next vsync.
    pub(crate) fn request(&self) {
        if !self.wanted.swap(true, Ordering::AcqRel) {
            self.scheduler.wake();
        }
    }

    /// Wakes the thread even if a request is pending.
    pub(crate) fn wake(&self) {
        self.scheduler.wake();
    }

    /// Takes the request. Only the vsync thread calls this.
    pub(crate) fn take(&self) -> bool {
        self.wanted.swap(false, Ordering::AcqRel)
    }
}

thread_local! {
    static CLOAK_SCHEDULER: RefCell<Weak<FrameScheduler>> = const { RefCell::new(Weak::new()) };
}

/// Wakes the vsync thread when DWM cloaks or uncloaks a window of this thread,
/// for example on a switch of virtual desktops. Windows sends no message then.
pub(crate) struct CloakWatcher(HWINEVENTHOOK);

impl CloakWatcher {
    pub(crate) fn new(scheduler: &Arc<FrameScheduler>) -> Result<Self> {
        CLOAK_SCHEDULER.set(Arc::downgrade(scheduler));
        // SAFETY: the callback is a plain function. Windows calls it from this
        // thread's message loop.
        let hook = unsafe {
            SetWinEventHook(
                EVENT_OBJECT_CLOAKED,
                EVENT_OBJECT_UNCLOAKED,
                None,
                Some(on_cloak_changed),
                GetCurrentProcessId(),
                GetCurrentThreadId(),
                WINEVENT_OUTOFCONTEXT,
            )
        };
        (!hook.is_invalid())
            .then_some(Self(hook))
            .context("registering for cloak changes")
    }
}

impl Drop for CloakWatcher {
    fn drop(&mut self) {
        // SAFETY: `SetWinEventHook` returned the hook on this thread.
        unsafe { UnhookWinEvent(self.0) }.ok().log_err();
    }
}

unsafe extern "system" fn on_cloak_changed(
    _: HWINEVENTHOOK,
    _: u32,
    _: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    if let Some(scheduler) = CLOAK_SCHEDULER.with_borrow(Weak::upgrade) {
        scheduler.wake();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, time::Duration};

    #[test]
    fn a_request_is_served_once() -> Result<()> {
        let scheduler = Arc::new(FrameScheduler::new()?);
        let (first, second) = (
            FrameRequest::new(scheduler.clone()),
            FrameRequest::new(scheduler.clone()),
        );
        first.request();
        first.request();
        assert!(scheduler.wait());
        assert!(first.take());
        assert!(!first.take());
        assert!(!second.take());
        Ok(())
    }

    #[test]
    fn the_thread_sleeps_until_a_request_or_stop() -> Result<()> {
        let scheduler = Arc::new(FrameScheduler::new()?);
        let request = FrameRequest::new(scheduler.clone());
        let (sender, receiver) = mpsc::channel();
        let thread = std::thread::spawn({
            let scheduler = scheduler.clone();
            move || {
                while scheduler.wait() {
                    sender.send(()).unwrap();
                }
            }
        });
        let quiet = Duration::from_millis(50);
        let soon = Duration::from_secs(5);
        assert!(receiver.recv_timeout(quiet).is_err());
        request.request();
        receiver.recv_timeout(soon)?;
        assert!(receiver.recv_timeout(quiet).is_err());
        // The first request was never taken, so the thread already knows.
        request.request();
        assert!(receiver.recv_timeout(quiet).is_err());
        scheduler.stop();
        thread.join().unwrap();
        Ok(())
    }

    #[test]
    fn a_wake_serves_a_request_that_the_thread_missed() -> Result<()> {
        let scheduler = Arc::new(FrameScheduler::new()?);
        let request = FrameRequest::new(scheduler.clone());
        request.request();
        // The window isn't tracked yet, so nobody takes its request.
        assert!(scheduler.wait());
        request.wake();
        assert!(scheduler.wait());
        assert!(request.take());
        Ok(())
    }

    #[test]
    fn cloaking_a_window_wakes_the_thread() -> Result<()> {
        use windows::{
            Win32::{
                Graphics::Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute},
                UI::WindowsAndMessaging::*,
            },
            core::{BOOL, w},
        };
        let scheduler = Arc::new(FrameScheduler::new()?);
        let _watcher = CloakWatcher::new(&scheduler)?;
        // SAFETY: this thread owns the window, which is off screen.
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                None,
                WS_POPUP,
                -32000,
                -32000,
                1,
                1,
                None,
                None,
                None,
                None,
            )?;
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let mut woken = [false; 2];
            for (cloak, woken) in [true, false].into_iter().zip(&mut woken) {
                let cloak = BOOL::from(cloak);
                DwmSetWindowAttribute(hwnd, DWMWA_CLOAK, (&raw const cloak).cast(), 4)?;
                for _ in 0..100 {
                    let mut message = MSG::default();
                    while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&message);
                    }
                    *woken = WaitForSingleObject(scheduler.event(), 20) == WAIT_OBJECT_0;
                    if *woken {
                        break;
                    }
                }
            }
            DestroyWindow(hwnd)?;
            assert_eq!(woken, [true; 2]);
        }
        Ok(())
    }

    #[test]
    fn a_request_before_the_wait_is_kept() -> Result<()> {
        let scheduler = Arc::new(FrameScheduler::new()?);
        FrameRequest::new(scheduler.clone()).request();
        assert!(scheduler.wait());
        Ok(())
    }
}
