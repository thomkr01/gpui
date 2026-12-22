//! Lets go of the graphics device while the app shows no window.
//!
//! Some graphics drivers run a thread in every process that has a device, and it
//! keeps waking up. An app that waits in the tray needs no device, so it is
//! released a while after the last window is hidden or closed, and created again
//! before a window is shown.

use std::time::Duration;

use anyhow::Result;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

use super::WindowsPlatformInner;
#[cfg(feature = "d3d11")]
use crate::graphics::WindowGraphics;

pub(super) const RELEASE_TIMER_ID: usize = 1;

/// Creating the device takes about 200 ms, so a window that is hidden only
/// briefly keeps it.
const RELEASE_DELAY_MS: u32 = 5000;

const RESTORE_ATTEMPTS: usize = 5;
const RESTORE_RETRY_DELAY: Duration = Duration::from_millis(200);

impl WindowsPlatformInner {
    /// Call when a window was hidden or closed. Checks after the delay whether
    /// another window is shown.
    pub(crate) fn release_graphics_later(&self) {
        if self.state.graphics.borrow().is_some() && !self.shutting_down.get() {
            // Starts again from zero if the timer already runs.
            // SAFETY: this thread owns the platform window.
            unsafe {
                SetTimer(
                    Some(self.platform_window),
                    RELEASE_TIMER_ID,
                    RELEASE_DELAY_MS,
                    None,
                )
            };
        }
    }

    pub(super) fn cancel_graphics_release(&self) {
        // It fails when no timer runs.
        // SAFETY: this thread owns the platform window.
        let _ = unsafe { KillTimer(Some(self.platform_window), RELEASE_TIMER_ID) };
    }

    /// The release timer ended.
    pub(super) fn release_graphics(&self) {
        self.cancel_graphics_release();
        let (mut shown, mut drawing) = (false, false);
        self.windows.for_each_live_inner(|window| {
            shown |= window.is_shown();
            drawing |= window.is_drawing();
        });
        if shown || self.state.graphics.borrow().is_none() {
            return;
        }
        if drawing {
            // A draw is in progress further up the stack.
            self.release_graphics_later();
            return;
        }
        // The monitor of the frame thread holds on to the device, so the thread
        // ends too. A recovery it has begun is ignored without a session.
        self.replace_vsync(None);
        #[cfg(feature = "d3d11")]
        self.windows
            .for_each_live_inner(|window| window.release_renderer());
        self.state.graphics.borrow_mut().take();
        self.state.graphics_released.set(true);
    }

    /// Call before a window is opened or shown.
    pub(crate) fn restore_graphics(&self) -> Result<()> {
        if !self.state.graphics_released.get() {
            return Ok(());
        }
        let mut attempt = 1;
        while let Err(error) = self.attach_gpu() {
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
    #[cfg(feature = "d3d11")]
    pub(super) fn restore_renderers(&self, graphics: &WindowGraphics) -> Result<()> {
        let mut result = Ok(());
        self.windows.for_each_live_inner(|window| {
            if result.is_ok() {
                result = window.restore_renderer(graphics);
            }
        });
        if result.is_err() {
            self.windows
                .for_each_live_inner(|window| window.release_renderer());
        }
        result
    }
}
