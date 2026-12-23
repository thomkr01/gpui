#![cfg(any(target_os = "linux", target_os = "freebsd"))]
#![doc = include_str!("../README.md")]

mod linux;

/// [`gpui::Window::with_renderer`] gives a [`gpui_renderer_wgpu::WgpuRenderer`] here.
#[cfg(any(feature = "wayland", feature = "x11"))]
pub use gpui_renderer_wgpu;
pub use linux::{current_platform, linux_platform};
