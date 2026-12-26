use crate::geometry::RenderImageFrame;
use std::{borrow::Cow, collections::BTreeMap, sync::Arc};

const MAX_RETAINED_TEXTURE_BYTES: usize = 128 * 1024 * 1024;
const MAX_RETAINED_TEXTURES: usize = 256;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ImageUploadStats {
    pub count: u64,
    pub bytes: u64,
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
struct TextureKey {
    allocation: usize,
    width: u32,
    height: u32,
    opacity_milli: u16,
}

struct Entry {
    // Keep the allocation alive for as long as its address is a cache key.
    pixels: Arc<Vec<u8>>,
    view: wgpu::TextureView,
    last_used: u64,
}

#[derive(Default)]
pub(crate) struct ImageTextureCache {
    entries: BTreeMap<TextureKey, Entry>,
    retained_bytes: usize,
    usage: u64,
    stats: ImageUploadStats,
}

impl ImageTextureCache {
    pub(crate) const fn stats(&self) -> ImageUploadStats {
        self.stats
    }

    pub(crate) fn view(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &RenderImageFrame,
        opacity_milli: u16,
    ) -> wgpu::TextureView {
        let key = TextureKey {
            allocation: Arc::as_ptr(&frame.rgba) as usize,
            width: frame.width,
            height: frame.height,
            opacity_milli: opacity_milli.min(1000),
        };
        self.usage = self.usage.saturating_add(1);
        if let Some(entry) = self.entries.get_mut(&key) {
            debug_assert!(Arc::ptr_eq(&entry.pixels, &frame.rgba));
            entry.last_used = self.usage;
            return entry.view.clone();
        }

        let rgba = if key.opacity_milli == 1000 {
            Cow::Borrowed(frame.rgba.as_slice())
        } else {
            let mut rgba = frame.rgba.as_ref().clone();
            for pixel in rgba.as_chunks_mut::<4>().0 {
                pixel[3] = (u32::from(pixel[3]) * u32::from(key.opacity_milli) / 1000)
                    .try_into()
                    .expect("opacity never raises the original u8 alpha");
            }
            Cow::Owned(rgba)
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("arcweft-retained-rgba-image"),
            size: wgpu::Extent3d {
                width: frame.width,
                height: frame.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(frame.width * 4),
                rows_per_image: Some(frame.height),
            },
            texture.size(),
        );
        self.stats.count = self.stats.count.saturating_add(1);
        self.stats.bytes = self.stats.bytes.saturating_add(rgba.len() as u64);
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bytes = frame.rgba.len();
        if bytes <= MAX_RETAINED_TEXTURE_BYTES {
            while self.retained_bytes > MAX_RETAINED_TEXTURE_BYTES - bytes
                || self.entries.len() == MAX_RETAINED_TEXTURES
            {
                let (&oldest, _) = self
                    .entries
                    .iter()
                    .min_by_key(|(_, entry)| entry.last_used)
                    .expect("a non-empty cache exceeded its budget");
                let entry = self.entries.remove(&oldest).expect("selected cache entry");
                self.retained_bytes -= entry.pixels.len();
            }
            self.entries.insert(
                key,
                Entry {
                    pixels: Arc::clone(&frame.rgba),
                    view: view.clone(),
                    last_used: self.usage,
                },
            );
            self.retained_bytes += bytes;
        }
        view
    }
}
