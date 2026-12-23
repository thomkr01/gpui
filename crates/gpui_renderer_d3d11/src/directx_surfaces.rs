//! Video pictures, which stay on the graphics card.
//!
//! Before a scene is drawn, each picture gets its colors and its size on the
//! screen in a texture of its own. That texture is kept until the picture or its
//! size changes, so drawing the window again for another reason costs nothing.

use std::sync::{Arc, Weak};

use anyhow::{Context, Result};
use gpui::{
    AtlasTextureId, AtlasTextureKind, AtlasTile, Bounds, D3D11Surface, PaintSurface,
    PolychromeSprite, TileId, point, size,
};
use gpui_util::ResultExt;
use windows::Win32::Graphics::{
    Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP, D3D11_SRV_DIMENSION_TEXTURE2D},
    Direct3D11::{
        D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_SHADER_RESOURCE_VIEW_DESC,
        D3D11_SHADER_RESOURCE_VIEW_DESC_0, D3D11_TEX2D_SRV, D3D11_TEXTURE2D_DESC,
        D3D11_USAGE_DEFAULT, D3D11_VIEWPORT, ID3D11Buffer, ID3D11Device, ID3D11DeviceContext,
        ID3D11PixelShader, ID3D11RasterizerState, ID3D11RenderTargetView, ID3D11SamplerState,
        ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader,
    },
    Dxgi::Common::{
        DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM,
        DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_SAMPLE_DESC,
    },
};

use crate::directx_renderer::{
    DirectXRendererDevices, create_constant_buffer, create_fragment_shader, create_vertex_shader,
    shader_resources::{ShaderModule, ShaderStage, shader_bytes},
    update_buffer,
};

/// The surfaces of the last scene. Holds nothing when that had none.
#[derive(Default)]
pub(crate) struct DirectXSurfaces {
    passes: Option<Passes>,
    /// Between the two passes.
    across: Option<Target>,
    ready: Vec<Ready>,
}

/// A surface as it is drawn.
struct Ready {
    source: Weak<D3D11Surface>,
    target: Target,
}

struct Target {
    size: [u32; 2],
    target_view: Option<ID3D11RenderTargetView>,
    view: Option<ID3D11ShaderResourceView>,
}

struct Pass {
    vertex: ID3D11VertexShader,
    fragment: ID3D11PixelShader,
}

struct Passes {
    across: Pass,
    down: Pass,
    params: Option<ID3D11Buffer>,
}

/// Matches `SurfaceParams` in `shaders.hlsl`.
#[repr(C)]
struct SurfaceParams {
    colors: [[f32; 4]; 3],
    origin: [i32; 2],
    from: [i32; 2],
    to: [i32; 2],
    _pad: [i32; 2],
}

impl Ready {
    fn is_for(&self, surface: &Arc<D3D11Surface>) -> bool {
        std::ptr::eq(self.source.as_ptr(), Arc::as_ptr(surface))
    }
}

impl Pass {
    fn new(device: &ID3D11Device, module: ShaderModule) -> Result<Self> {
        Ok(Self {
            vertex: create_vertex_shader(device, shader_bytes(module, ShaderStage::Vertex)?)?,
            fragment: create_fragment_shader(device, shader_bytes(module, ShaderStage::Fragment)?)?,
        })
    }

    fn draw(
        &self,
        context: &ID3D11DeviceContext,
        sources: &[Option<ID3D11ShaderResourceView>],
        target: &Target,
    ) {
        let [width, height] = target.size;
        let viewport = D3D11_VIEWPORT {
            Width: width as f32,
            Height: height as f32,
            MaxDepth: 1.0,
            ..Default::default()
        };
        let none = [const { None }; 2];
        // SAFETY: every view and shader belongs to the device of `context`, and
        // the slices outlive the calls.
        unsafe {
            context.OMSetRenderTargets(Some(std::slice::from_ref(&target.target_view)), None);
            context.RSSetViewports(Some(&[viewport]));
            context.PSSetShaderResources(0, Some(sources));
            context.VSSetShader(&self.vertex, None);
            context.PSSetShader(&self.fragment, None);
            context.Draw(4, 0);
            context.PSSetShaderResources(0, Some(&none[..sources.len()]));
            context.OMSetRenderTargets(None, None);
        }
    }
}

impl Target {
    fn new(device: &ID3D11Device, [width, height]: [u32; 2], format: DXGI_FORMAT) -> Result<Self> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let (mut texture, mut target_view, mut view) = (None, None, None);
        // SAFETY: the descriptor and the output slots are valid for these calls.
        unsafe {
            device.CreateTexture2D(&desc, None, Some(&mut texture))?;
            let texture: ID3D11Texture2D = texture.context("creating a surface texture")?;
            device.CreateRenderTargetView(&texture, None, Some(&mut target_view))?;
            device.CreateShaderResourceView(&texture, None, Some(&mut view))?;
        }
        Ok(Self {
            size: [width, height],
            target_view,
            view,
        })
    }
}

/// A view of one of the two planes of an NV12 texture. The format chooses the plane.
fn plane_view(
    device: &ID3D11Device,
    texture: &ID3D11Texture2D,
    format: DXGI_FORMAT,
) -> Result<Option<ID3D11ShaderResourceView>> {
    let desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
        Format: format,
        ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2D,
        Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D11_TEX2D_SRV {
                MostDetailedMip: 0,
                MipLevels: 1,
            },
        },
    };
    let mut view = None;
    // SAFETY: the descriptor names the member of its union that is set.
    unsafe { device.CreateShaderResourceView(texture, Some(&desc), Some(&mut view)) }
        .context("creating a view of a video picture")?;
    Ok(view)
}

/// The size of the texture that a surface is drawn from: never more pixels than
/// it has. The sampler makes it larger if it has to be.
fn drawn_size(paint: &PaintSurface) -> [u32; 2] {
    let visible = paint.surface.visible().size;
    let bounds = paint.bounds.size;
    let fit = |shown: f32, has: i32| (shown.round() as i32).min(has).max(1) as u32;
    [
        fit(bounds.width.as_f32(), visible.width.0),
        fit(bounds.height.as_f32(), visible.height.0),
    ]
}

impl DirectXSurfaces {
    /// Makes the textures that the surfaces of a scene are drawn from. A surface
    /// that fails is not drawn.
    pub(crate) fn prepare(
        &mut self,
        devices: &DirectXRendererDevices,
        rasterizer: &ID3D11RasterizerState,
        sampler: &Option<ID3D11SamplerState>,
        surfaces: &[PaintSurface],
    ) {
        if surfaces.is_empty() {
            *self = Self::default();
            return;
        }
        let mut old = std::mem::take(&mut self.ready);
        for paint in surfaces {
            let size = drawn_size(paint);
            let is_ready =
                |ready: &Ready| ready.is_for(&paint.surface) && ready.target.size == size;
            if self.ready.iter().any(is_ready) {
                continue;
            }
            if let Some(index) = old.iter().position(is_ready) {
                self.ready.push(old.swap_remove(index));
                continue;
            }
            // The texture of a picture that is gone serves the next one.
            let unused = old.iter().position(|ready| {
                ready.target.size == size
                    && !surfaces.iter().any(|paint| ready.is_for(&paint.surface))
            });
            let target = unused.map(|index| old.swap_remove(index).target);
            let made = self.convert(devices, rasterizer, sampler, &paint.surface, size, target);
            if let Some(target) = made.context("Preparing a surface").log_err() {
                self.ready.push(Ready {
                    source: Arc::downgrade(&paint.surface),
                    target,
                });
            }
        }
    }

    fn convert(
        &mut self,
        devices: &DirectXRendererDevices,
        rasterizer: &ID3D11RasterizerState,
        sampler: &Option<ID3D11SamplerState>,
        surface: &D3D11Surface,
        to: [u32; 2],
        target: Option<Target>,
    ) -> Result<Target> {
        let (device, context) = (&devices.device, &devices.device_context);
        let texture = surface.texture().context("the texture was released")?;
        // SAFETY: the call only returns a new reference.
        let owner = unsafe { texture.GetDevice() }?;
        anyhow::ensure!(owner == *device, "the texture belongs to another device");

        let target = match target {
            Some(target) => target,
            None => Target::new(device, to, DXGI_FORMAT_B8G8R8A8_UNORM)?,
        };
        let visible = surface.visible();
        let from = [visible.size.width.0, visible.size.height.0];
        let sources = [
            plane_view(device, &texture, DXGI_FORMAT_R8_UNORM)?,
            plane_view(device, &texture, DXGI_FORMAT_R8G8_UNORM)?,
        ];

        let passes = match &mut self.passes {
            Some(passes) => passes,
            passes => passes.insert(Passes {
                across: Pass::new(device, ShaderModule::SurfaceAcross)?,
                down: Pass::new(device, ShaderModule::SurfaceDown)?,
                params: create_constant_buffer::<SurfaceParams>(device)?,
            }),
        };
        update_buffer(
            context,
            passes.params.as_ref().context("surface params missing")?,
            &[SurfaceParams {
                colors: surface.color_matrix(),
                origin: [visible.origin.x.0, visible.origin.y.0],
                from,
                to: to.map(|length| length as i32),
                _pad: [0; 2],
            }],
        )?;
        // SAFETY: all objects belong to the device of `context`. The renderer sets
        // its own state again before it draws.
        unsafe {
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            context.RSSetState(rasterizer);
            context.OMSetBlendState(None, None, 0xFFFFFFFF);
            context.PSSetConstantBuffers(2, Some(std::slice::from_ref(&passes.params)));
            context.PSSetSamplers(0, Some(std::slice::from_ref(sampler)));
        }

        if to[1] as i32 == from[1] {
            passes.across.draw(context, &sources, &target);
            return Ok(target);
        }
        // Half floats, because the filter goes below black and above white.
        let size = [to[0], from[1] as u32];
        let across = match self.across.take() {
            Some(across) if across.size == size => across,
            _ => Target::new(device, size, DXGI_FORMAT_R16G16B16A16_FLOAT)?,
        };
        passes.across.draw(context, &sources, &across);
        passes
            .down
            .draw(context, std::slice::from_ref(&across.view), &target);
        self.across = Some(across);
        Ok(target)
    }

    fn ready(&self, paint: &PaintSurface) -> Option<&Ready> {
        let size = drawn_size(paint);
        self.ready
            .iter()
            .find(|ready| ready.is_for(&paint.surface) && ready.target.size == size)
    }

    /// The texture to draw a surface from.
    pub(crate) fn view(&self, paint: &PaintSurface) -> Option<&Option<ID3D11ShaderResourceView>> {
        self.ready(paint).map(|ready| &ready.target.view)
    }

    /// A surface as a sprite that fills its texture.
    pub(crate) fn sprite(&self, paint: &PaintSurface) -> PolychromeSprite {
        let [width, height] = drawn_size(paint).map(|length| (length as i32).into());
        PolychromeSprite {
            order: paint.order,
            pad: 0,
            tile: AtlasTile {
                texture_id: AtlasTextureId {
                    index: 0,
                    kind: AtlasTextureKind::Polychrome,
                },
                tile_id: TileId(0),
                padding: 0,
                bounds: Bounds {
                    origin: point(0.into(), 0.into()),
                    size: size(width, height),
                },
            },
            grayscale: false.into(),
            opacity: 1.0,
            bounds: paint.bounds,
            content_mask: paint.content_mask.clone(),
            corner_radii: Default::default(),
        }
    }

    /// The scene keeps its surfaces while the window is hidden, and their
    /// textures would keep the device.
    pub(crate) fn release_sources(&self) {
        for ready in &self.ready {
            if let Some(source) = ready.source.upgrade() {
                source.release();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{directx_devices::DirectXDevices, directx_renderer::D3D11Renderer, headless};
    use gpui::{BgraImage, ContentMask, DevicePixels, Scene, WindowBackgroundAppearance};
    use windows::Win32::Graphics::{
        Direct3D11::D3D11_SUBRESOURCE_DATA, Dxgi::Common::DXGI_FORMAT_NV12,
    };

    const WIDTH: usize = 96;
    const HEIGHT: usize = 64;
    /// BT.709, limited range.
    const COLORS: [[f32; 4]; 3] = [
        [1.164384, 0.0, 1.792741, -0.972945],
        [1.164384, -0.213249, -0.532909, 0.301483],
        [1.164384, 2.112402, 0.0, -1.133402],
    ];

    fn luma(x: usize, y: usize) -> u8 {
        // Fine detail, with full contrast between neighbors in places.
        16 + ((x * 37 + y * 91 + x * y * 13) % 220) as u8
    }

    /// Chroma that changes evenly, so that every way to smooth it agrees.
    fn chroma(x: f32, y: f32) -> [f32; 2] {
        [80.0 + x, 150.0 - y]
    }

    fn picture(devices: &DirectXDevices, visible: [i32; 4]) -> Result<Arc<D3D11Surface>> {
        let mut data: Vec<u8> = (0..WIDTH * HEIGHT)
            .map(|index| luma(index % WIDTH, index / WIDTH))
            .collect();
        for y in 0..HEIGHT / 2 {
            for x in 0..WIDTH / 2 {
                data.extend(chroma(x as f32, y as f32).map(|value| value as u8));
            }
        }
        let desc = D3D11_TEXTURE2D_DESC {
            Width: WIDTH as u32,
            Height: HEIGHT as u32,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let initial = D3D11_SUBRESOURCE_DATA {
            pSysMem: data.as_ptr().cast(),
            SysMemPitch: WIDTH as u32,
            SysMemSlicePitch: 0,
        };
        let mut texture = None;
        // SAFETY: `data` holds both planes and outlives the call.
        unsafe {
            devices
                .device
                .CreateTexture2D(&desc, Some(&initial), Some(&mut texture))?
        };
        let [x, y, width, height] = visible.map(DevicePixels);
        let visible = Bounds {
            origin: point(x, y),
            size: size(width, height),
        };
        let texture = texture.context("creating a picture")?;
        Ok(Arc::new(D3D11Surface::new(texture, visible, COLORS)))
    }

    fn scene(surface: &Arc<D3D11Surface>, width: f32, height: f32) -> Scene {
        let bounds = Bounds {
            origin: point(0.0.into(), 0.0.into()),
            size: size(width.into(), height.into()),
        };
        let mut scene = Scene::default();
        scene.insert_primitive(PaintSurface {
            order: 0,
            bounds,
            content_mask: ContentMask { bounds },
            surface: surface.clone(),
        });
        scene.finish();
        scene
    }

    fn renderer(devices: &DirectXDevices, width: i32, height: i32) -> Result<D3D11Renderer> {
        let mut renderer =
            D3D11Renderer::new_offscreen(devices, headless::headless_font_rendering_params())?;
        renderer.try_resize(size(DevicePixels(width), DevicePixels(height)))?;
        Ok(renderer)
    }

    fn draw(renderer: &mut D3D11Renderer, scene: &Scene) -> Result<BgraImage> {
        renderer.render(scene, [0.0, 0.0, 0.0, 1.0])?;
        renderer.read_render_target(WindowBackgroundAppearance::Opaque)
    }

    /// The color of a pixel as red, green and blue from 0 to 1.
    fn color(x: usize, y: usize) -> [f32; 3] {
        let [u, v] = chroma(
            (x as f32 / 2.0).min(WIDTH as f32 / 2.0 - 1.0),
            (y as f32 / 2.0 - 0.25).clamp(0.0, HEIGHT as f32 / 2.0 - 1.0),
        );
        let yuv = [luma(x, y) as f32 / 255.0, u / 255.0, v / 255.0, 1.0];
        COLORS.map(|row| {
            let sum: f32 = row.iter().zip(yuv).map(|(k, value)| k * value).sum();
            sum.clamp(0.0, 1.0)
        })
    }

    fn assert_close(image: &BgraImage, width: usize, expected: impl Fn(usize, usize) -> [f32; 3]) {
        for (index, pixel) in image.as_bytes().chunks_exact(4).enumerate() {
            let (x, y) = (index % width, index / width);
            let [red, green, blue] = expected(x, y);
            for (got, wanted) in pixel.iter().zip([blue, green, red]) {
                let wanted = wanted * 255.0;
                assert!(
                    (f32::from(*got) - wanted).abs() <= 1.5,
                    "{got} instead of {wanted} at {x}, {y}"
                );
            }
        }
    }

    #[test]
    fn a_surface_has_the_colors_of_its_picture() -> Result<()> {
        let devices = DirectXDevices::new()?;
        let surface = picture(&devices, [0, 0, WIDTH as i32, HEIGHT as i32])?;
        let mut renderer = renderer(&devices, WIDTH as i32, HEIGHT as i32)?;
        let image = draw(&mut renderer, &scene(&surface, WIDTH as f32, HEIGHT as f32))?;
        assert_close(&image, WIDTH, color);
        Ok(())
    }

    #[test]
    fn only_the_visible_part_is_shown() -> Result<()> {
        let devices = DirectXDevices::new()?;
        let surface = picture(&devices, [8, 4, 40, 20])?;
        let mut renderer = renderer(&devices, 40, 20)?;
        let image = draw(&mut renderer, &scene(&surface, 40.0, 20.0))?;
        // The chroma of its last row doesn't mix with what is below it.
        let rows = 19 * 40 * 4;
        for (index, pixel) in image.as_bytes()[..rows].chunks_exact(4).enumerate() {
            let (x, y) = (index % 40, index / 40);
            if x == 39 || y == 0 {
                continue;
            }
            let wanted = color(x + 8, y + 4)[1] * 255.0;
            assert!((f32::from(pixel[1]) - wanted).abs() <= 1.5, "at {x}, {y}");
        }
        Ok(())
    }

    #[test]
    fn a_smaller_surface_is_filtered_over_all_its_pixels() -> Result<()> {
        const SMALL: [usize; 2] = [36, 25];
        let devices = DirectXDevices::new()?;
        let surface = picture(&devices, [0, 0, WIDTH as i32, HEIGHT as i32])?;
        let mut renderer = renderer(&devices, SMALL[0] as i32, SMALL[1] as i32)?;
        let image = draw(
            &mut renderer,
            &scene(&surface, SMALL[0] as f32, SMALL[1] as f32),
        )?;

        let catmull_rom = |x: f32| {
            let x = x.abs();
            if x < 1.0 {
                1.5 * x.powi(3) - 2.5 * x.powi(2) + 1.0
            } else if x < 2.0 {
                -0.5 * x.powi(3) + 2.5 * x.powi(2) - 4.0 * x + 2.0
            } else {
                0.0
            }
        };
        let weights = |at: usize, from: usize, to: usize| {
            let scale = from as f32 / to as f32;
            let center = (at as f32 + 0.5) * scale;
            let weights: Vec<f32> = (0..from)
                .map(|index| catmull_rom((index as f32 + 0.5 - center) / scale))
                .collect();
            let sum: f32 = weights.iter().sum();
            weights.into_iter().map(move |weight| weight / sum)
        };
        assert_close(&image, SMALL[0], |x, y| {
            let mut sum = [0.0; 3];
            for (row, down) in weights(y, HEIGHT, SMALL[1]).enumerate() {
                for (column, across) in weights(x, WIDTH, SMALL[0]).enumerate() {
                    for (sum, value) in sum.iter_mut().zip(color(column, row)) {
                        *sum += value * across * down;
                    }
                }
            }
            sum.map(|value| value.clamp(0.0, 1.0))
        });
        Ok(())
    }

    #[test]
    fn a_released_renderer_lets_go_of_the_pictures_in_the_scene() -> Result<()> {
        let devices = DirectXDevices::new()?;
        let surface = picture(&devices, [0, 0, WIDTH as i32, HEIGHT as i32])?;
        let mut renderer = renderer(&devices, 48, 32)?;
        let scene = scene(&surface, 48.0, 32.0);
        draw(&mut renderer, &scene)?;
        assert_eq!(renderer.device().as_ref(), Some(&devices.device));

        renderer.release();
        assert!(surface.texture().is_none());
        Ok(())
    }

    #[test]
    fn a_picture_of_another_device_is_not_drawn() -> Result<()> {
        let devices = DirectXDevices::new()?;
        let surface = picture(&DirectXDevices::new()?, [0, 0, 32, 32])?;
        let mut renderer = renderer(&devices, 32, 32)?;
        let image = draw(&mut renderer, &scene(&surface, 32.0, 32.0))?;
        assert!(
            image
                .as_bytes()
                .chunks_exact(4)
                .all(|pixel| pixel[..3] == [0, 0, 0])
        );
        Ok(())
    }
}
