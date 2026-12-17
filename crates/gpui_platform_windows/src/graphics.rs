#[cfg(feature = "d3d11")]
pub(crate) use gpui_renderer_d3d11::{
    D3D11Renderer as GraphicsRenderer, D3D11Session as GraphicsSession, ReleasedRenderer,
};

#[cfg(not(feature = "d3d11"))]
pub(crate) use unavailable::{GraphicsRenderer, GraphicsSession, ReleasedRenderer};

#[cfg(not(feature = "d3d11"))]
mod unavailable {
    use std::sync::Arc;

    use anyhow::Result;
    use gpui::{DevicePixels, GpuSpecs, PlatformAtlas, Scene, Size, WindowBackgroundAppearance};
    use windows::Win32::Foundation::HWND;

    #[derive(Clone, Copy)]
    pub(crate) enum GraphicsSession {}

    impl GraphicsSession {
        pub(crate) fn new(_disable_direct_composition: bool) -> Result<Self> {
            anyhow::bail!(crate::graphics::WINDOWING_REQUIRES_D3D11)
        }

        pub(crate) fn device_monitor(
            &self,
            _removed_event: windows::Win32::Foundation::HANDLE,
            _on_recovered: impl Fn(&Self) + Send + 'static,
        ) -> fn() -> Result<()> {
            match *self {}
        }

        pub(crate) fn uses_direct_composition(&self) -> bool {
            match *self {}
        }

        pub(crate) fn create_renderer(
            &self,
            _hwnd: HWND,
            _font_params: &crate::direct_write::FontRenderingParams,
        ) -> Result<GraphicsRenderer> {
            match *self {}
        }

        pub(crate) fn restore_renderer(
            &self,
            _released: &ReleasedRenderer,
        ) -> Result<GraphicsRenderer> {
            match *self {}
        }
    }

    pub(crate) enum GraphicsRenderer {}

    pub(crate) struct ReleasedRenderer;

    impl ReleasedRenderer {
        pub(crate) fn resize(&mut self, _size: Size<DevicePixels>) {}
    }

    impl GraphicsRenderer {
        pub(crate) fn release(self) -> ReleasedRenderer {
            match self {}
        }

        pub(crate) fn resize(&mut self, _size: Size<DevicePixels>) {
            match *self {}
        }

        pub(crate) fn mark_drawable(&mut self) {
            match *self {}
        }

        pub(crate) fn draw(
            &mut self,
            _scene: &Scene,
            _background_appearance: WindowBackgroundAppearance,
        ) -> Result<()> {
            match *self {}
        }

        #[cfg(feature = "test-support")]
        pub(crate) fn render_to_image(
            &mut self,
            _scene: &Scene,
            _background_appearance: WindowBackgroundAppearance,
        ) -> Result<image::RgbaImage> {
            match *self {}
        }

        pub(crate) fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
            match *self {}
        }

        pub(crate) fn gpu_specs(&self) -> Result<GpuSpecs> {
            match *self {}
        }
    }
}
pub(crate) const WINDOWING_REQUIRES_D3D11: &str = "Windows windowing requires the `d3d11` feature";
