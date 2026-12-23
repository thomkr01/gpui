#[cfg(target_os = "windows")]
use crate::DevicePixels;
use crate::{
    App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, LayoutId, ObjectFit,
    Pixels, Style, StyleRefinement, Styled, Window,
};
#[cfg(any(target_os = "macos", target_os = "ios"))]
use objc2_core_foundation::CFRetained;
#[cfg(any(target_os = "macos", target_os = "ios"))]
use objc2_core_video::{CVPixelBuffer, CVPixelBufferGetHeight, CVPixelBufferGetWidth};
#[cfg(target_os = "windows")]
use parking_lot::Mutex;
use refineable::Refineable;
#[cfg(target_os = "windows")]
use std::sync::Arc;
#[cfg(target_os = "windows")]
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;

/// A source of a surface's content.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SurfaceSource {
    /// A CoreVideo image buffer
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    Surface(CFRetained<CVPixelBuffer>),
    /// A video picture on the window's Direct3D 11 device
    #[cfg(target_os = "windows")]
    D3D11(Arc<D3D11Surface>),
}

#[cfg(target_os = "windows")]
impl From<Arc<D3D11Surface>> for SurfaceSource {
    fn from(value: Arc<D3D11Surface>) -> Self {
        SurfaceSource::D3D11(value)
    }
}

/// A video picture in an NV12 texture. The renderer changes its colors and makes it smaller on the
/// graphics card.
///
/// Two surfaces are equal only if they are the same one, so make a new one for each picture.
#[cfg(target_os = "windows")]
#[derive(Debug)]
pub struct D3D11Surface {
    texture: Mutex<Option<ID3D11Texture2D>>,
    visible: Bounds<DevicePixels>,
    color_matrix: [[f32; 4]; 3],
}

#[cfg(target_os = "windows")]
impl D3D11Surface {
    /// `texture` is an NV12 texture of [`Window::d3d11_device`] that shaders can read, not an array.
    /// It must not change while this surface exists. `visible` is the part of it to show.
    ///
    /// Red, green and blue are the rows of `color_matrix` times `(y, u, v, 1)`, all from 0 to 1.
    pub fn new(
        texture: ID3D11Texture2D,
        visible: Bounds<DevicePixels>,
        color_matrix: [[f32; 4]; 3],
    ) -> Self {
        Self {
            texture: Mutex::new(Some(texture)),
            visible,
            color_matrix,
        }
    }

    /// The texture, unless it was released.
    pub fn texture(&self) -> Option<ID3D11Texture2D> {
        self.texture.lock().clone()
    }

    /// The part of the texture that is shown.
    pub fn visible(&self) -> Bounds<DevicePixels> {
        self.visible
    }

    /// Turns a pixel of the texture into red, green and blue.
    pub fn color_matrix(&self) -> [[f32; 4]; 3] {
        self.color_matrix
    }

    /// Lets go of the texture, which keeps its device alive. The surface draws nothing afterwards.
    pub fn release(&self) {
        self.texture.lock().take();
    }
}

#[cfg(target_os = "windows")]
impl PartialEq for D3D11Surface {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

#[cfg(target_os = "windows")]
impl Eq for D3D11Surface {}

#[cfg(any(target_os = "macos", target_os = "ios"))]
impl From<CFRetained<CVPixelBuffer>> for SurfaceSource {
    fn from(value: CFRetained<CVPixelBuffer>) -> Self {
        SurfaceSource::Surface(value)
    }
}

/// A surface element.
pub struct Surface {
    source: SurfaceSource,
    object_fit: ObjectFit,
    style: StyleRefinement,
}

/// Create a new surface element.
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "windows"))]
pub fn surface(source: impl Into<SurfaceSource>) -> Surface {
    Surface {
        source: source.into(),
        object_fit: ObjectFit::Contain,
        style: Default::default(),
    }
}

impl Surface {
    /// Set the object fit for the image.
    pub fn object_fit(mut self, object_fit: ObjectFit) -> Self {
        self.object_fit = object_fit;
        self
    }
}

impl Element for Surface {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.refine(&self.style);
        let layout_id = window.request_layout(style, [], cx);
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
    }

    fn paint(
        &mut self,
        _global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        #[cfg_attr(
            not(any(target_os = "macos", target_os = "ios", target_os = "windows")),
            allow(unused_variables)
        )]
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        _: &mut Self::PrepaintState,
        #[cfg_attr(
            not(any(target_os = "macos", target_os = "ios", target_os = "windows")),
            allow(unused_variables)
        )]
        window: &mut Window,
        _: &mut App,
    ) {
        match &self.source {
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            SurfaceSource::Surface(surface) => {
                let size = crate::size(
                    CVPixelBufferGetWidth(surface).into(),
                    CVPixelBufferGetHeight(surface).into(),
                );
                let new_bounds = self.object_fit.get_bounds(bounds, size);
                // TODO: Add support for corner_radii
                window.paint_surface(new_bounds, surface.clone());
            }
            #[cfg(target_os = "windows")]
            SurfaceSource::D3D11(surface) => {
                let new_bounds = self.object_fit.get_bounds(bounds, surface.visible().size);
                window.paint_surface(new_bounds, surface.clone());
            }
            #[allow(unreachable_patterns)]
            _ => {}
        }
    }
}

impl Styled for Surface {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}
