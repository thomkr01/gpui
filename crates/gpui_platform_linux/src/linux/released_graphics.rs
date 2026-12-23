//! Lets go of the graphics device while the app has no window.
//!
//! The device keeps the graphics driver and its caches in memory. An app that
//! waits in the tray needs none of that, so the device goes a while after the
//! last window closes. The next window creates it again, as the first one did.

use std::{rc::Rc, time::Duration};

use calloop::{
    LoopHandle, RegistrationToken,
    timer::{TimeoutAction, Timer},
};
use gpui_renderer_wgpu::GpuContext;

/// Creating the device takes a moment, so the next window can still use it when
/// it opens soon after the last one closed.
const RELEASE_DELAY: Duration = Duration::from_secs(5);

/// The wait after the last window closed.
#[derive(Default)]
pub(crate) struct GraphicsRelease(Option<RegistrationToken>);

impl GraphicsRelease {
    /// Call when a window closed. `has_windows` is asked after the delay.
    pub(crate) fn schedule(
        &mut self,
        loop_handle: &LoopHandle<'static, ()>,
        gpu_context: &GpuContext,
        has_windows: impl Fn() -> bool + 'static,
    ) {
        self.cancel(loop_handle);
        // The device uses the display connection, so this must not keep it alive.
        let gpu_context = Rc::downgrade(gpu_context);
        self.0 = loop_handle
            .insert_source(Timer::from_duration(RELEASE_DELAY), move |_, _, _| {
                if let Some(gpu_context) = gpu_context.upgrade()
                    && !has_windows()
                {
                    drop(gpu_context.take());
                    return_freed_memory();
                }
                TimeoutAction::Drop
            })
            .inspect_err(|error| log::error!("cannot schedule the graphics release: {error}"))
            .ok();
    }

    pub(crate) fn cancel(&mut self, loop_handle: &LoopHandle<'static, ()>) {
        if let Some(token) = self.0.take() {
            loop_handle.remove(token);
        }
    }
}

/// The C library keeps freed memory for itself until it is told to give it back.
fn return_freed_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: it takes no pointers and may be called at any time.
    unsafe {
        libc::malloc_trim(0);
    }
}
