use std::collections::HashMap;
use std::sync::Arc;

use etagere::{size2, AllocId, AtlasAllocator};

use crate::scene::FnvHasher;
use crate::{Bitmap, Mask};

const ATLAS_DIM: u32 = 2048;
const PADDING: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct MaskKey {
    ptr: usize,
    width: u32,
    height: u32,
    hash: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct BitmapKey {
    ptr: usize,
    width: u32,
    height: u32,
    hash: u64,
}

#[derive(Clone, Copy, Debug)]
struct AtlasEntry {
    alloc_id: AllocId,
    uv_rect: [f32; 4],
    last_frame: u64,
}

fn hash_bytes_fast(bytes: &[u8]) -> u64 {
    let mut h = FnvHasher::new();
    h.write_u64(bytes.len() as u64);
    if bytes.len() <= 256 {
        h.write_bytes(bytes);
    } else {
        // Sample head, middle, tail + strided bytes for large bitmaps to keep hashing sub-microsecond.
        h.write_bytes(&bytes[..64]);
        let mid = bytes.len() / 2;
        h.write_bytes(&bytes[mid.saturating_sub(32)..(mid + 32).min(bytes.len())]);
        h.write_bytes(&bytes[bytes.len() - 64..]);
        let step = (bytes.len() / 32).max(1);
        let mut idx = 0;
        while idx < bytes.len() {
            h.write_u8(bytes[idx]);
            idx += step;
        }
    }
    h.finish()
}

/// Manages GPU R8 glyph/coverage mask atlas and RGBA8 bitmap atlas with automatic LRU eviction.
pub struct GpuAtlas {
    r8_tex: wgpu::Texture,
    r8_view: wgpu::TextureView,
    r8_alloc: AtlasAllocator,
    r8_entries: HashMap<MaskKey, AtlasEntry>,

    rgba_tex: wgpu::Texture,
    rgba_view: wgpu::TextureView,
    rgba_alloc: AtlasAllocator,
    rgba_entries: HashMap<BitmapKey, AtlasEntry>,

    bind_group: wgpu::BindGroup,
    frame_index: u64,
    uploads_this_frame: u32,
}

impl GpuAtlas {
    pub fn new(
        device: &wgpu::Device,
        bind_group_layout: &wgpu::BindGroupLayout,
        linear_sampler: &wgpu::Sampler,
        nearest_sampler: &wgpu::Sampler,
    ) -> Self {
        let r8_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("purloom_r8_glyph_atlas"),
            size: wgpu::Extent3d {
                width: ATLAS_DIM,
                height: ATLAS_DIM,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let r8_view = r8_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let rgba_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("purloom_rgba_bitmap_atlas"),
            size: wgpu::Extent3d {
                width: ATLAS_DIM,
                height: ATLAS_DIM,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let rgba_view = rgba_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("purloom_atlas_bind_group"),
            layout: bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&r8_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&rgba_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(linear_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(nearest_sampler),
                },
            ],
        });

        Self {
            r8_tex,
            r8_view,
            r8_alloc: AtlasAllocator::new(size2(ATLAS_DIM as i32, ATLAS_DIM as i32)),
            r8_entries: HashMap::new(),
            rgba_tex,
            rgba_view,
            rgba_alloc: AtlasAllocator::new(size2(ATLAS_DIM as i32, ATLAS_DIM as i32)),
            rgba_entries: HashMap::new(),
            bind_group,
            frame_index: 0,
            uploads_this_frame: 0,
        }
    }

    pub fn begin_frame(&mut self) {
        self.frame_index = self.frame_index.wrapping_add(1);
        self.uploads_this_frame = 0;
    }

    pub fn uploads_this_frame(&self) -> u32 {
        self.uploads_this_frame
    }

    pub fn bind_group(&self) -> &wgpu::BindGroup {
        &self.bind_group
    }

    #[allow(dead_code)]
    pub fn r8_view(&self) -> &wgpu::TextureView {
        &self.r8_view
    }

    #[allow(dead_code)]
    pub fn rgba_view(&self) -> &wgpu::TextureView {
        &self.rgba_view
    }

    /// Uploads or fetches an R8 coverage mask in the glyph atlas, returning normalized `(u0, v0, uw, vh)`.
    pub fn resolve_mask(&mut self, queue: &wgpu::Queue, mask: &Arc<Mask>) -> Option<[f32; 4]> {
        let w = mask.width();
        let h = mask.height();
        if w == 0 || h == 0 || w + PADDING * 2 > ATLAS_DIM || h + PADDING * 2 > ATLAS_DIM {
            return None;
        }
        let key = MaskKey {
            ptr: Arc::as_ptr(mask) as usize,
            width: w,
            height: h,
            hash: hash_bytes_fast(mask.coverage()),
        };
        if let Some(entry) = self.r8_entries.get_mut(&key) {
            entry.last_frame = self.frame_index;
            return Some(entry.uv_rect);
        }

        let req = size2((w + PADDING * 2) as i32, (h + PADDING * 2) as i32);
        let alloc = match self.r8_alloc.allocate(req) {
            Some(a) => a,
            None => {
                self.evict_stale_r8();
                match self.r8_alloc.allocate(req) {
                    Some(a) => a,
                    None => {
                        self.r8_alloc.clear();
                        self.r8_entries.clear();
                        self.r8_alloc.allocate(req)?
                    }
                }
            }
        };

        let x = alloc.rectangle.min.x as u32 + PADDING;
        let y = alloc.rectangle.min.y as u32 + PADDING;
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.r8_tex,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            mask.coverage(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        self.uploads_this_frame = self.uploads_this_frame.saturating_add(1);

        let inv = 1.0 / ATLAS_DIM as f32;
        let uv_rect = [
            x as f32 * inv,
            y as f32 * inv,
            w as f32 * inv,
            h as f32 * inv,
        ];
        self.r8_entries.insert(
            key,
            AtlasEntry {
                alloc_id: alloc.id,
                uv_rect,
                last_frame: self.frame_index,
            },
        );
        Some(uv_rect)
    }

    /// Uploads or fetches a premultiplied RGBA8 bitmap in the bitmap atlas.
    pub fn resolve_bitmap(
        &mut self,
        queue: &wgpu::Queue,
        bitmap: &Arc<Bitmap>,
    ) -> Option<[f32; 4]> {
        let w = bitmap.width();
        let h = bitmap.height();
        if w == 0 || h == 0 || w + PADDING * 2 > ATLAS_DIM || h + PADDING * 2 > ATLAS_DIM {
            return None;
        }
        let key = BitmapKey {
            ptr: Arc::as_ptr(bitmap) as usize,
            width: w,
            height: h,
            hash: hash_bytes_fast(bitmap.rgba_premul()),
        };
        if let Some(entry) = self.rgba_entries.get_mut(&key) {
            entry.last_frame = self.frame_index;
            return Some(entry.uv_rect);
        }

        let req = size2((w + PADDING * 2) as i32, (h + PADDING * 2) as i32);
        let alloc = match self.rgba_alloc.allocate(req) {
            Some(a) => a,
            None => {
                self.evict_stale_rgba();
                match self.rgba_alloc.allocate(req) {
                    Some(a) => a,
                    None => {
                        self.rgba_alloc.clear();
                        self.rgba_entries.clear();
                        self.rgba_alloc.allocate(req)?
                    }
                }
            }
        };

        let x = alloc.rectangle.min.x as u32 + PADDING;
        let y = alloc.rectangle.min.y as u32 + PADDING;
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.rgba_tex,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            bitmap.rgba_premul(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 4),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        self.uploads_this_frame = self.uploads_this_frame.saturating_add(1);

        let inv = 1.0 / ATLAS_DIM as f32;
        let uv_rect = [
            x as f32 * inv,
            y as f32 * inv,
            w as f32 * inv,
            h as f32 * inv,
        ];
        self.rgba_entries.insert(
            key,
            AtlasEntry {
                alloc_id: alloc.id,
                uv_rect,
                last_frame: self.frame_index,
            },
        );
        Some(uv_rect)
    }

    fn evict_stale_r8(&mut self) {
        let cutoff = self.frame_index.saturating_sub(4);
        let mut stale = Vec::new();
        for (&k, e) in &self.r8_entries {
            if e.last_frame <= cutoff {
                stale.push((k, e.alloc_id));
            }
        }
        for (k, id) in stale {
            self.r8_entries.remove(&k);
            self.r8_alloc.deallocate(id);
        }
    }

    fn evict_stale_rgba(&mut self) {
        let cutoff = self.frame_index.saturating_sub(4);
        let mut stale = Vec::new();
        for (&k, e) in &self.rgba_entries {
            if e.last_frame <= cutoff {
                stale.push((k, e.alloc_id));
            }
        }
        for (k, id) in stale {
            self.rgba_entries.remove(&k);
            self.rgba_alloc.deallocate(id);
        }
    }
}
