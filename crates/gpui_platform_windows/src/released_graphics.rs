//! Lets go of the graphics device while the app shows no window.
//!
//! Some graphics drivers run a thread in every process that has a device, and it
//! keeps waking up. An app that waits in the tray needs no device, so it is
//! released a while after the last window is hidden or closed, and created again
//! before a window is shown.

use std::{sync::Arc, time::Duration};

use anyhow::Result;
use gpui::{DevicePixels, Size};
use parking_lot::Mutex;
use windows::Win32::UI::WindowsAndMessaging::{IsWindowVisible, KillTimer, SetTimer};

use crate::{
    events::GRAPHICS_RELEASE_TIMER_ID,
    frame_scheduler::FrameScheduler,
    graphics::{GraphicsRenderer, GraphicsSession, ReleasedRenderer},
    platform::WindowsPlatformInner,
};

/// Creating the device takes about 200 ms, so a window that is hidden only
/// briefly keeps it.
const RELEASE_DELAY_MS: u32 = 5000;

const RESTORE_ATTEMPTS: usize = 5;
const RESTORE_RETRY_DELAY: Duration = Duration::from_millis(200);

/// The check for a lost device that the vsync thread runs. `None` while the
/// graphics are released, because the check holds on to the device.
pub(crate) type SharedDeviceMonitor = Arc<Mutex<Option<DeviceMonitor>>>;

pub(crate) struct DeviceMonitor {
    pub(crate) check: Box<dyn FnMut() -> Result<()> + Send>,
    /// Owns the event that `check` has registered, so it is dropped last.
    pub(crate) _scheduler: Arc<FrameScheduler>,
}

/// A window's renderer, or what is needed to create it again.
pub(crate) enum WindowRenderer {
    Active(GraphicsRenderer),
    Released(ReleasedRenderer),
    /// Only while changing from one to the other.
    Changing,
}

impl WindowRenderer {
    pub(crate) fn active(&self) -> Option<&GraphicsRenderer> {
        match self {
            Self::Active(renderer) => Some(renderer),
            _ => None,
        }
    }

    pub(crate) fn active_mut(&mut self) -> Option<&mut GraphicsRenderer> {
        match self {
            Self::Active(renderer) => Some(renderer),
            _ => None,
        }
    }

    pub(crate) fn resize(&mut self, size: Size<DevicePixels>) {
        match self {
            Self::Active(renderer) => renderer.resize(size),
            Self::Released(renderer) => renderer.resize(size),
            Self::Changing => {}
        }
    }

    pub(crate) fn release(&mut self) {
        *self = match std::mem::replace(self, Self::Changing) {
            Self::Active(renderer) => Self::Released(renderer.release()),
            other => other,
        };
    }

    fn restore(&mut self, graphics: &GraphicsSession) -> Result<()> {
        if let Self::Released(released) = self {
            *self = Self::Active(graphics.restore_renderer(released)?);
        }
        Ok(())
    }
}

impl WindowsPlatformInner {
    /// Call when a window was hidden or closed.
    pub(crate) fn release_graphics_later(&self) {
        if self.state.graphics.borrow().is_some() && !self.shows_a_window() {
            // Starts again from zero if the timer already runs.
            // SAFETY: this thread owns the platform window.
            unsafe {
                SetTimer(
                    Some(self.platform_window()),
                    GRAPHICS_RELEASE_TIMER_ID,
                    RELEASE_DELAY_MS,
                    None,
                )
            };
        }
    }

    pub(crate) fn cancel_graphics_release(&self) {
        // It fails when no timer runs.
        // SAFETY: this thread owns the platform window.
        let _ = unsafe { KillTimer(Some(self.platform_window()), GRAPHICS_RELEASE_TIMER_ID) };
    }

    fn shows_a_window(&self) -> bool {
        self.windows()
            .iter()
            .any(|(hwnd, _)| unsafe { IsWindowVisible(*hwnd) }.as_bool())
    }

    /// The release timer ended.
    pub(crate) fn release_graphics(&self) {
        self.cancel_graphics_release();
        if self.state.graphics_released.get()
            || self.state.graphics.borrow().is_none()
            || self.shows_a_window()
        {
            return;
        }
        let Some(monitor) = self.state.device_monitor.borrow().clone() else {
            return;
        };
        // The vsync thread can be recovering a lost device, which needs this
        // thread, and a draw can be in progress further up the stack.
        let (Some(mut monitor), Some(_guard)) = (
            monitor.try_lock(),
            self.state.draw_coordinator.try_begin_draw(),
        ) else {
            self.release_graphics_later();
            return;
        };
        self.state.graphics_released.set(true);
        for (_, window) in self.windows() {
            window.state.renderer.borrow_mut().release();
        }
        *monitor = None;
        self.state.graphics.borrow_mut().take();
    }

    /// Call before a window is opened or shown.
    pub(crate) fn restore_graphics(&self) -> Result<()> {
        self.cancel_graphics_release();
        if !self.state.graphics_released.get() {
            return Ok(());
        }
        let mut attempt = 1;
        while let Err(error) = self.create_graphics() {
            // As when a device is lost, e.g. during a driver update.
            if attempt == RESTORE_ATTEMPTS {
                return Err(error);
            }
            log::warn!("creating the graphics again failed: {error:#}");
            attempt += 1;
            std::thread::sleep(RESTORE_RETRY_DELAY);
        }
        self.state.graphics_released.set(false);
        Ok(())
    }

    /// Creates the renderers of all windows again, or of none.
    pub(crate) fn restore_renderers(&self, graphics: &GraphicsSession) -> Result<()> {
        let windows = self.windows();
        for (_, window) in &windows {
            let restored = window.state.renderer.borrow_mut().restore(graphics);
            if let Err(error) = restored {
                for (_, window) in &windows {
                    window.state.renderer.borrow_mut().release();
                }
                return Err(error);
            }
            // The atlas is empty, so cached views must render again.
            window.state.force_render_pending.set(true);
        }
        Ok(())
    }
}
