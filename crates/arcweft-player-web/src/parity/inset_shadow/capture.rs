//! WGPU readback and the observation shared by both inset-shadow probes.

use super::{HEIGHT, InsetShadowExactFrame, InsetShadowExactStats, WIDTH, has_exact_card_pixels};
use arcweft_render_wgpu::renderer::{SharedRenderer, SharedRendererError};
use serde::Serialize;
use serde_json::{Value, json};
use thiserror::Error;
use wgpu_types::{AdapterInfo, Backend, TextureFormat};

const ROW_BYTES: u32 = WIDTH * 4;
const STRIDE: u32 = ROW_BYTES.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);

/// One validated RGBA readback and its rendering provenance.
pub struct InsetShadowCapture {
    rgba: Vec<u8>,
    stats: InsetShadowExactStats,
    bundle_artifact: String,
    adapter: AdapterInfo,
    format: TextureFormat,
}

#[derive(Debug, Error)]
pub enum InsetShadowCaptureError {
    #[error("the shadow fixture requires an RGBA8 target")]
    Format,
    #[error(transparent)]
    Adapter(#[from] wgpu::RequestAdapterError),
    #[error(transparent)]
    Device(#[from] wgpu::RequestDeviceError),
    #[error(transparent)]
    Render(#[from] SharedRendererError),
    #[error("invalid GPU commands: {0}")]
    Validation(wgpu::Error),
    #[cfg(not(target_arch = "wasm32"))]
    #[error(transparent)]
    Poll(#[from] wgpu::PollError),
    #[error("readback callback was dropped")]
    CallbackDropped,
    #[error(transparent)]
    Map(#[from] wgpu::BufferAsyncError),
    #[error("the readback must contain both shadow cards")]
    Incomplete,
}

#[derive(Default, Serialize)]
struct ContentStats {
    non_transparent_pixels: u32,
    max_alpha: u8,
    max_channel: u8,
}

impl ContentStats {
    fn from_rgba(rgba: &[u8]) -> Self {
        let mut result = Self::default();
        for &[red, green, blue, alpha] in rgba.as_chunks::<4>().0 {
            result.non_transparent_pixels += u32::from(alpha > 0);
            result.max_alpha = result.max_alpha.max(alpha);
            result.max_channel = result.max_channel.max(red).max(green).max(blue);
        }
        result
    }
}

impl InsetShadowExactFrame {
    /// Submits the retained frame and maps its texture without a window or canvas.
    pub async fn capture(
        self,
        format: TextureFormat,
    ) -> Result<InsetShadowCapture, InsetShadowCaptureError> {
        if !matches!(
            format,
            TextureFormat::Rgba8Unorm | TextureFormat::Rgba8UnormSrgb
        ) {
            return Err(InsetShadowCaptureError::Format);
        }
        let adapter = wgpu::Instance::default()
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                ..Default::default()
            })
            .await?;
        let info = adapter.get_info();
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("arcweft-inset-shadow-device"),
                required_limits: if info.backend == Backend::BrowserWebGpu {
                    wgpu::Limits::default()
                } else {
                    wgpu::Limits::downlevel_defaults()
                },
                ..Default::default()
            })
            .await?;
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let readback = self.submit(&device, &queue, format)?;
        let validation = validation.pop();
        let slice = readback.slice(..);
        let (sender, receiver) = futures_channel::oneshot::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        // Browser WebGPU delivers the mapping callback on its event loop.
        #[cfg(not(target_arch = "wasm32"))]
        device.poll(wgpu::PollType::wait_indefinitely())?;
        if let Some(error) = validation.await {
            return Err(InsetShadowCaptureError::Validation(error));
        }
        receiver
            .await
            .map_err(|_| InsetShadowCaptureError::CallbackDropped)??;
        let mapped = slice.get_mapped_range();
        let mut rgba = Vec::with_capacity((ROW_BYTES * HEIGHT) as usize);
        for row in mapped.as_chunks::<{ STRIDE as usize }>().0 {
            rgba.extend_from_slice(&row[..ROW_BYTES as usize]);
        }
        drop(mapped);
        readback.unmap();
        if !has_exact_card_pixels(&rgba) {
            return Err(InsetShadowCaptureError::Incomplete);
        }
        Ok(InsetShadowCapture {
            rgba,
            stats: self.stats,
            bundle_artifact: self.bundle_identity.digest().to_hex(),
            adapter: info,
            format,
        })
    }

    fn submit(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: TextureFormat,
    ) -> Result<wgpu::Buffer, SharedRendererError> {
        let extent = wgpu::Extent3d {
            width: WIDTH,
            height: HEIGHT,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("arcweft-inset-shadow-target"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        SharedRenderer::new(device, queue, format).render_to_view(
            device,
            queue,
            &view,
            &self.frame,
        )?;

        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("arcweft-inset-shadow-readback"),
            size: u64::from(STRIDE) * u64::from(HEIGHT),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(STRIDE),
                    rows_per_image: Some(HEIGHT),
                },
            },
            extent,
        );
        queue.submit([encoder.finish()]);
        Ok(buffer)
    }
}

impl InsetShadowCapture {
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    /// Hosts add the output path and local environment after saving the PNG.
    pub fn observation(&self, generated_unix_seconds: u64) -> Value {
        let adapter = &self.adapter;
        let target = if adapter.backend == Backend::BrowserWebGpu {
            "web"
        } else {
            "native"
        };
        json!({
            "schema": format!("arcweft.seq06.13e1.inset_box_shadow.{target}_observe.v1"),
            "target": target,
            "generated_unix_seconds": generated_unix_seconds,
            "fixture": "seq06_13e1_inset_box_shadow",
            "bundle_artifact": self.bundle_artifact,
            "viewport": {"width": WIDTH, "height": HEIGHT, "device_pixel_ratio": 1.0},
            "readback": {"operation": "copy_texture_to_buffer", "format": self.format},
            "stats": self.stats,
            "content": ContentStats::from_rgba(&self.rgba),
            "adapter": {
                "name": adapter.name,
                "vendor": adapter.vendor,
                "device": adapter.device,
                "device_type": adapter.device_type,
                "backend": adapter.backend,
                "driver": adapter.driver,
                "driver_info": adapter.driver_info,
            },
        })
    }
}
