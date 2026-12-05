//! Label atlas: whole label strings rasterized (by the host, e.g. Canvas2D) and shelf-packed
//! into one RGBA texture. Caching whole strings mirrors the reference's `TextWidthCache` granularity —
//! axis labels are few and short, so string-level caching beats per-glyph complexity.

use std::collections::HashMap;

pub const ATLAS_SIZE: u32 = 1024;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AtlasSlot {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl AtlasSlot {
    /// Normalized UV rect [u0, v0, u1, v1].
    pub fn uv(&self) -> [f32; 4] {
        let s = ATLAS_SIZE as f32;
        [
            self.x as f32 / s,
            self.y as f32 / s,
            (self.x + self.w) as f32 / s,
            (self.y + self.h) as f32 / s,
        ]
    }
}

pub struct LabelAtlas {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    entries: HashMap<String, AtlasSlot>,
    packer: AtlasPacker,
}

#[derive(Default)]
struct AtlasPacker {
    cursor_x: u32,
    cursor_y: u32,
    shelf_h: u32,
    epoch: u64,
    frame_insertions: u32,
    frame_overflowed: bool,
    reset_before_next_frame: bool,
}

impl AtlasPacker {
    fn begin_frame(&mut self) -> bool {
        let reset = self.reset_before_next_frame;
        if reset {
            self.reset();
            self.reset_before_next_frame = false;
        }
        self.frame_insertions = 0;
        self.frame_overflowed = false;
        reset
    }

    fn reset(&mut self) {
        self.cursor_x = 0;
        self.cursor_y = 0;
        self.shelf_h = 0;
        self.epoch = self.epoch.wrapping_add(1);
    }

    fn allocate(&mut self, w: u32, h: u32) -> Option<AtlasSlot> {
        if self.cursor_x + w > ATLAS_SIZE {
            self.cursor_x = 0;
            self.cursor_y += self.shelf_h;
            self.shelf_h = 0;
        }
        if self.cursor_y + h > ATLAS_SIZE {
            if self.frame_insertions == 0 {
                self.reset();
            } else {
                self.frame_overflowed = true;
                self.reset_before_next_frame = true;
                return None;
            }
        }
        let slot = AtlasSlot {
            x: self.cursor_x,
            y: self.cursor_y,
            w,
            h,
        };
        self.cursor_x += w;
        self.shelf_h = self.shelf_h.max(h);
        self.frame_insertions += 1;
        Some(slot)
    }

    /// Rows consumed by the current shelf layout.
    fn used_height(&self) -> u32 {
        self.cursor_y + self.shelf_h
    }

    /// Restart packing for a compaction and lay `slots` out again in order, keeping each one
    /// whose new shelf stays within `budget_height`. The epoch advances: every earlier slot
    /// coordinate is stale once the relocated texels land.
    fn repack(&mut self, slots: &[AtlasSlot], budget_height: u32) -> Vec<Option<AtlasSlot>> {
        self.reset();
        self.reset_before_next_frame = false;
        let mut placed = Vec::with_capacity(slots.len());
        for slot in slots {
            let (mut x, mut y, mut shelf) = (self.cursor_x, self.cursor_y, self.shelf_h);
            if x + slot.w > ATLAS_SIZE {
                x = 0;
                y += shelf;
                shelf = 0;
            }
            if y + slot.h > budget_height {
                placed.push(None);
                continue;
            }
            self.cursor_x = x + slot.w;
            self.cursor_y = y;
            self.shelf_h = shelf.max(slot.h);
            placed.push(Some(AtlasSlot {
                x,
                y,
                w: slot.w,
                h: slot.h,
            }));
        }
        placed
    }
}

/// Packed rows at which the atlas compacts before the next frame, ahead of a mid-frame overflow
/// that would send the frame to Canvas2D and force a full re-rasterization.
const COMPACT_AT_HEIGHT: u32 = ATLAS_SIZE / 8 * 7;
/// Rows the compacted layout may occupy, leaving headroom for runs that enter afterwards.
const COMPACT_BUDGET_HEIGHT: u32 = ATLAS_SIZE / 8 * 5;
const _: () = assert!(COMPACT_BUDGET_HEIGHT < COMPACT_AT_HEIGHT && COMPACT_AT_HEIGHT < ATLAS_SIZE);

impl LabelAtlas {
    pub fn new(device: &wgpu::Device) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("label_atlas"),
            size: wgpu::Extent3d {
                width: ATLAS_SIZE,
                height: ATLAS_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            // RENDER_ATTACHMENT is required of every `copyExternalImageToTexture` destination.
            // COPY_SRC lets compaction relocate live runs on the GPU.
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            texture,
            view,
            entries: HashMap::new(),
            packer: AtlasPacker::default(),
        }
    }

    pub fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    /// Reset generation: changes every time [`Self::insert`] clears the full atlas.
    pub fn epoch(&self) -> u64 {
        self.packer.epoch
    }

    pub fn get(&self, key: &str) -> Option<AtlasSlot> {
        self.entries.get(key).copied()
    }

    /// Begin one submitted chart frame. A reset deferred by atlas pressure occurs before any
    /// quads for this frame are accepted, so no already-resolved quad can reference reused texels.
    pub fn begin_frame(&mut self) {
        if self.packer.begin_frame() {
            self.entries.clear();
        }
    }

    /// Whether every text run resolved during the current frame remains valid for submission.
    /// A false result tells the host to use its correct Canvas2D fallback for this frame.
    pub fn frame_valid(&self) -> bool {
        !self.packer.frame_overflowed
    }

    /// Record that the pending submission already contains retained quads referencing this
    /// epoch. Atlas exhaustion must then defer reset rather than overwrite those texels.
    pub fn protect_retained_frame_slots(&mut self) {
        self.packer.frame_insertions = self.packer.frame_insertions.max(1);
    }

    /// Packs `pixels` (RGBA8, w*h*4 bytes) and uploads. A full atlas resets immediately only
    /// before this frame references a slot; otherwise the reset is deferred to the next frame.
    pub fn insert(
        &mut self,
        queue: &wgpu::Queue,
        key: String,
        w: u32,
        h: u32,
        pixels: &[u8],
    ) -> Option<AtlasSlot> {
        debug_assert_eq!(pixels.len(), (w * h * 4) as usize);
        let slot = self.allocate_slot(w, h)?;
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: slot.x,
                    y: slot.y,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 4),
                rows_per_image: Some(h),
            },
            slot_extent(slot),
        );
        self.entries.insert(key, slot);
        Some(slot)
    }

    /// Reserve a `w` x `h` slot for texels the host uploads later with [`Self::upload_external`].
    /// Rasterizing hosts batch every run of a frame into one staging image and upload it in a
    /// few region copies: one browser-canvas copy per run stalls the GPU process for each label.
    pub fn allocate(&mut self, w: u32, h: u32) -> Option<AtlasSlot> {
        self.allocate_slot(w, h)
    }

    /// Copy the `region` texels of a browser image source to the same atlas coordinates, as
    /// straight-alpha sRGB (the texels `getImageData` returns, copied on the GPU).
    #[cfg(target_arch = "wasm32")]
    pub fn upload_external(
        &self,
        queue: &wgpu::Queue,
        source: wgpu::ExternalImageSource,
        region: AtlasSlot,
    ) {
        queue.copy_external_image_to_texture(
            &wgpu::CopyExternalImageSourceInfo {
                source,
                origin: wgpu::Origin2d {
                    x: region.x,
                    y: region.y,
                },
                flip_y: false,
            },
            wgpu::CopyExternalImageDestInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: region.x,
                    y: region.y,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
                color_space: wgpu::PredefinedColorSpace::Srgb,
                premultiplied_alpha: false,
            },
            slot_extent(region),
        );
    }

    /// Whether the atlas should compact before the next frame: it is close to full, or the
    /// previous frame already overflowed and scheduled a reset.
    pub fn needs_compaction(&self) -> bool {
        self.packer.reset_before_next_frame || self.packer.used_height() >= COMPACT_AT_HEIGHT
    }

    /// Relocate the live `slots` (most valuable first) into a compact layout on the GPU, so the
    /// runs a chart still draws survive an atlas reset without being re-rasterized. Returns
    /// each slot's new location (`None` when it no longer fits the budget) and the new epoch.
    /// Call before [`Self::begin_frame`]: the copies are submitted ahead of every later upload
    /// and draw on the same queue, and the epoch change makes retained groups re-resolve.
    pub fn compact(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        slots: &[AtlasSlot],
    ) -> (Vec<Option<AtlasSlot>>, u64) {
        let placed = self.packer.repack(slots, COMPACT_BUDGET_HEIGHT);
        self.entries.clear();
        let height = self.packer.used_height();
        if height > 0 {
            // A texture cannot copy onto itself, so the kept runs pack into a staging texture
            // sized to the new layout and return in one copy.
            let staging = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("label_atlas_compaction"),
                size: wgpu::Extent3d {
                    width: ATLAS_SIZE,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("label_atlas_compaction"),
            });
            for (from, to) in slots.iter().zip(&placed) {
                if let Some(to) = to {
                    encoder.copy_texture_to_texture(
                        texel_origin(&self.texture, from.x, from.y),
                        texel_origin(&staging, to.x, to.y),
                        slot_extent(*to),
                    );
                }
            }
            encoder.copy_texture_to_texture(
                texel_origin(&staging, 0, 0),
                texel_origin(&self.texture, 0, 0),
                wgpu::Extent3d {
                    width: ATLAS_SIZE,
                    height,
                    depth_or_array_layers: 1,
                },
            );
            queue.submit(Some(encoder.finish()));
        }
        (placed, self.packer.epoch)
    }

    fn allocate_slot(&mut self, w: u32, h: u32) -> Option<AtlasSlot> {
        assert!(
            w <= ATLAS_SIZE && h <= ATLAS_SIZE,
            "label larger than atlas"
        );
        let epoch = self.packer.epoch;
        let slot = self.packer.allocate(w, h)?;
        if self.packer.epoch != epoch {
            self.entries.clear();
        }
        Some(slot)
    }
}

fn texel_origin(texture: &wgpu::Texture, x: u32, y: u32) -> wgpu::TexelCopyTextureInfo<'_> {
    wgpu::TexelCopyTextureInfo {
        texture,
        mip_level: 0,
        origin: wgpu::Origin3d { x, y, z: 0 },
        aspect: wgpu::TextureAspect::All,
    }
}

fn slot_extent(slot: AtlasSlot) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width: slot.w,
        height: slot.h,
        depth_or_array_layers: 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_frame_pressure_never_reuses_an_accepted_slot() {
        let mut packer = AtlasPacker::default();
        packer.begin_frame();
        let first = packer.allocate(ATLAS_SIZE, ATLAS_SIZE / 2).unwrap();
        let second = packer.allocate(ATLAS_SIZE, ATLAS_SIZE / 2).unwrap();
        assert_ne!(first, second);
        assert!(packer.allocate(1, 1).is_none());
        assert!(packer.frame_overflowed);
        assert_eq!(packer.epoch, 0, "the live frame's texels were not reset");

        assert!(packer.begin_frame());
        assert_eq!(packer.epoch, 1);
        assert_eq!(packer.allocate(1, 1).unwrap().x, 0);
        assert!(packer.cursor_x <= ATLAS_SIZE && packer.cursor_y <= ATLAS_SIZE);
    }

    #[test]
    fn repack_keeps_slots_in_order_within_the_budget_and_clears_the_pending_reset() {
        let mut packer = AtlasPacker::default();
        packer.begin_frame();
        packer.allocate(ATLAS_SIZE, ATLAS_SIZE).unwrap();
        assert!(packer.allocate(1, 1).is_none());
        assert!(packer.reset_before_next_frame);

        let slot = |w, h| AtlasSlot { x: 7, y: 9, w, h };
        let wide = ATLAS_SIZE / 2 + 1;
        let placed = packer.repack(&[slot(wide, 10), slot(wide, 20), slot(wide, 11)], 40);
        assert_eq!(
            placed[0],
            Some(AtlasSlot {
                x: 0,
                y: 0,
                w: wide,
                h: 10
            })
        );
        // Each wide run needs its own shelf: the second fits at row 10, while the third would
        // end at row 41, past the 40-row budget, so it is dropped.
        assert_eq!(
            placed[1],
            Some(AtlasSlot {
                x: 0,
                y: 10,
                w: wide,
                h: 20
            })
        );
        assert_eq!(placed[2], None);
        assert_eq!(packer.epoch, 1);
        assert_eq!(packer.used_height(), 30);
        assert!(!packer.reset_before_next_frame);
        assert!(
            !packer.begin_frame(),
            "a compaction replaces the deferred reset"
        );
    }

    #[test]
    fn retained_quads_defer_a_reset_until_the_next_frame() {
        let mut packer = AtlasPacker::default();
        packer.begin_frame();
        packer.allocate(ATLAS_SIZE, ATLAS_SIZE).unwrap();
        packer.begin_frame();
        packer.frame_insertions = 1;
        assert!(packer.allocate(1, 1).is_none());
        assert_eq!(packer.epoch, 0);
        assert!(packer.begin_frame());
        assert_eq!(packer.epoch, 1);
    }
}
