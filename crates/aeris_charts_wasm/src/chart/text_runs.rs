//! WebGPU `Prim::Text` path: browser-rasterized glyph runs. Each run is drawn into an
//! offscreen 2D canvas with the exact font string the Canvas2D backend's `fillText` uses
//! ([`text_font_spec`]) **and in the run's own color** — Chrome's glyph anti-aliasing is
//! color-dependent (sRGB mask gamma), so a shared white raster tinted at draw time visibly
//! diverges from direct `fillText` for non-white text. The tex-quad shader folds the
//! straight-alpha texels into premultiplied form with a white tint, reproducing the browser's
//! blend exactly. Runs shelf-pack into the shared label atlas and draw as texture quads at the
//! prim's position in the layer order. Same rasterizer, same font, same color, same AA ⇒ same
//! pixels as the Canvas2D backend (measured 0-diff by the prim-text parity spec).
//!
//! The cache/placement logic is pure and lives in [`crate::text_cache`]; this module is the
//! DOM seam (offscreen canvas + GPU `copyExternalImageToTexture` upload) and therefore wasm-only.

use aeris_charts_render::color::Color;
use aeris_charts_render::draw_list::{Prim, TextAlign, text_font_spec};
use aeris_charts_render_wgpu::{ATLAS_SIZE, AtlasSlot, LabelAtlas, TexQuadInstance};
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement, OffscreenCanvas};

use crate::text_cache::{
    CachedRun, MeasureCache, RunBBox, TextRunCache, TextRunKey, frac_bits, left_edge, place_run,
};

enum RasterCanvas {
    Html(HtmlCanvasElement),
    Offscreen(OffscreenCanvas),
}

impl RasterCanvas {
    fn set_size(&self, width: u32, height: u32) {
        match self {
            Self::Html(canvas) => {
                canvas.set_width(width);
                canvas.set_height(height);
            }
            Self::Offscreen(canvas) => {
                canvas.set_width(width);
                canvas.set_height(height);
            }
        }
    }

    fn image_source(&self) -> wgpu::ExternalImageSource {
        match self {
            Self::Html(canvas) => wgpu::ExternalImageSource::HTMLCanvasElement(canvas.clone()),
            Self::Offscreen(canvas) => wgpu::ExternalImageSource::OffscreenCanvas(canvas.clone()),
        }
    }
}

/// Atlas texels rasterized this frame and not yet uploaded. The staging canvas uses the atlas's
/// own coordinates, and the shelf packer only appends, so the runs a frame adds to one shelf are
/// contiguous up to its right edge: one rectangle per touched shelf covers them, and the rest of
/// that rectangle is unallocated atlas space no quad samples.
#[derive(Default)]
struct PendingUpload {
    epoch: u64,
    regions: Vec<AtlasSlot>,
}

impl PendingUpload {
    fn include(&mut self, slot: AtlasSlot, epoch: u64) {
        if self.epoch != epoch {
            // The atlas reset under this frame's earlier runs; their slots are free again.
            self.regions.clear();
            self.epoch = epoch;
        }
        match self.regions.iter_mut().find(|region| region.y == slot.y) {
            Some(region) => {
                let right = region.x + region.w;
                region.x = region.x.min(slot.x);
                region.w = right.max(slot.x + slot.w) - region.x;
                region.h = region.h.max(slot.h);
            }
            None => self.regions.push(slot),
        }
    }
}

pub(super) struct TextRunStore {
    canvas: RasterCanvas,
    ctx: CanvasRenderingContext2d,
    cache: TextRunCache,
    /// Browser metrics per (font, align, text). Cache hits for unchanged labels then cross no JS
    /// boundary at all; only a raster miss touches the canvas.
    metrics: MeasureCache<(String, TextAlign, String), RunBBox>,
    /// Font, align and fill the raster context holds, so consecutive runs in one style skip
    /// the redundant JS calls.
    state: RasterState,
    pending: PendingUpload,
}

#[derive(Default)]
struct RasterState {
    font: String,
    align: Option<TextAlign>,
    fill: Option<Color>,
}

impl TextRunStore {
    pub(super) fn new() -> Result<Self, JsValue> {
        let document = web_sys::window()
            .and_then(|window| window.document())
            .ok_or_else(|| JsValue::from_str("no document"))?;
        let canvas = document
            .create_element("canvas")?
            .dyn_into::<HtmlCanvasElement>()?;
        let ctx = canvas
            .get_context("2d")?
            .ok_or_else(|| JsValue::from_str("no 2d text-raster context"))?
            .dyn_into::<CanvasRenderingContext2d>()?;
        Ok(Self::from_parts(RasterCanvas::Html(canvas), ctx))
    }

    /// Worker-safe text rasterizer. `OffscreenCanvasRenderingContext2D` implements the same 2D
    /// methods used here; the unchecked cast only selects web-sys's shared method bindings and
    /// does not reinterpret memory.
    pub(super) fn new_offscreen() -> Result<Self, JsValue> {
        let canvas = OffscreenCanvas::new(1, 1)?;
        let ctx = canvas
            .get_context("2d")?
            .ok_or_else(|| JsValue::from_str("no offscreen 2d text-raster context"))?
            .unchecked_into::<CanvasRenderingContext2d>();
        Ok(Self::from_parts(RasterCanvas::Offscreen(canvas), ctx))
    }

    fn from_parts(canvas: RasterCanvas, ctx: CanvasRenderingContext2d) -> Self {
        // The raster canvas uses atlas coordinates. Sizing it once keeps the context state,
        // which every resize would reset.
        canvas.set_size(ATLAS_SIZE, ATLAS_SIZE);
        ctx.set_text_baseline("middle");
        Self {
            canvas,
            ctx,
            cache: TextRunCache::default(),
            metrics: MeasureCache::new(crate::text_cache::TEXT_RUN_CACHE_CAPACITY),
            state: RasterState::default(),
            pending: PendingUpload::default(),
        }
    }

    fn use_font(&mut self, font: &str, align: TextAlign) {
        if self.state.font != font {
            self.ctx.set_font(font);
            font.clone_into(&mut self.state.font);
        }
        if self.state.align != Some(align) {
            self.ctx.set_text_align(align.canvas_keyword());
            self.state.align = Some(align);
        }
    }

    /// Resolve one prim to its atlas quad, rasterizing on a cache miss. `None` for non-text
    /// prims, empty/inkless runs, measurement failures, and runs larger than the atlas. The
    /// render owner switches the whole frame to Canvas2D when a non-empty text run fails.
    pub(super) fn resolve(
        &mut self,
        atlas: &mut LabelAtlas,
        prim: &Prim,
    ) -> Option<TexQuadInstance> {
        let (x, y, text, color, size, family, align, weight, italic, angle, rotated) = match prim {
            Prim::Text {
                x,
                y,
                text,
                color,
                size,
                family,
                align,
                weight,
                italic,
            } => (
                x, y, text, color, size, family, align, weight, italic, 0.0, false,
            ),
            Prim::RotatedText {
                x,
                y,
                text,
                color,
                size,
                family,
                align,
                weight,
                italic,
                angle,
            } => (
                x, y, text, color, size, family, align, weight, italic, *angle, true,
            ),
            _ => return None,
        };
        if text.is_empty() {
            return None;
        }
        let (x, y) = (*x, *y);
        let font = text_font_spec(*size, family, *weight, *italic);
        let metrics_key = (font, *align, text.clone());
        let bbox = match self.metrics.get(&metrics_key) {
            Some(bbox) => bbox,
            None => {
                self.use_font(&metrics_key.0, *align);
                let metrics = self.ctx.measure_text(text).ok()?;
                let bbox = crate::text_cache::RunBBox {
                    width: metrics.width() as f32,
                    abl: metrics.actual_bounding_box_left() as f32,
                    abr: metrics.actual_bounding_box_right() as f32,
                    asc: metrics.actual_bounding_box_ascent() as f32,
                    desc: metrics.actual_bounding_box_descent() as f32,
                };
                self.metrics.insert(metrics_key.clone(), bbox);
                bbox
            }
        };
        let (font, _, text) = metrics_key;
        let key = TextRunKey {
            text,
            font,
            color: *color,
            align: *align,
            frac_x: frac_bits(left_edge(x, *align, bbox.width)),
            frac_y: frac_bits(y),
        };
        let epoch = atlas.epoch();
        let run = match self.cache.get(&key, epoch) {
            Some(run) => run,
            None => {
                let run = self.rasterize(atlas, &key, x, y, bbox)?;
                // Rasterization may safely reset an atlas before the first insertion of this
                // frame. Cache the slot against the resulting epoch, never the stale pre-reset one.
                self.cache.insert(key, run, atlas.epoch());
                run
            }
        };
        Some(TexQuadInstance {
            rect: [x + run.dx, y + run.dy, run.slot.w as f32, run.slot.h as f32],
            uv: run.slot.uv(),
            // The raster bakes the run color (module docs). The dedicated rotated pipeline
            // interprets this otherwise-white tint slot as its canonical transform.
            color: if rotated {
                [x, y, angle.cos(), angle.sin()]
            } else {
                [1.0, 1.0, 1.0, 1.0]
            },
        })
    }

    /// Rasterize the run on transparent in its own color at its exact subpixel phase, into the
    /// raster canvas at its atlas slot. The texels reach the atlas in [`Self::flush_uploads`].
    /// The quad's integer offset is folded into [`CachedRun::dx`]/[`CachedRun::dy`].
    fn rasterize(
        &mut self,
        atlas: &mut LabelAtlas,
        key: &TextRunKey,
        x: f32,
        y: f32,
        bbox: crate::text_cache::RunBBox,
    ) -> Option<CachedRun> {
        let placement = place_run(x, y, bbox)?;
        if placement.w > ATLAS_SIZE || placement.h > ATLAS_SIZE {
            return None;
        }
        let slot = atlas.allocate(placement.w, placement.h)?;
        self.pending.include(slot, atlas.epoch());
        let (left, top) = (f64::from(slot.x), f64::from(slot.y));
        let (w, h) = (f64::from(slot.w), f64::from(slot.h));
        // The clip keeps the run's anti-aliased edge inside its own slot, exactly as the
        // former per-run canvas bounds did; clearing drops texels of an earlier frame.
        // The style is set before `save`, so `restore` only drops the clip and `state` stays
        // accurate for the next run.
        self.use_font(&key.font, key.align);
        if self.state.fill != Some(key.color) {
            self.ctx.set_fill_style_str(&key.color.to_css());
            self.state.fill = Some(key.color);
        }
        self.ctx.clear_rect(left, top, w, h);
        self.ctx.save();
        self.ctx.begin_path();
        self.ctx.rect(left, top, w, h);
        self.ctx.clip();
        let drawn = self.ctx.fill_text(
            &key.text,
            left + f64::from(placement.draw_x),
            top + f64::from(placement.draw_y),
        );
        self.ctx.restore();
        drawn.ok()?;
        Some(CachedRun {
            slot,
            dx: placement.base_x as f32 - x,
            dy: placement.base_y as f32 - y,
        })
    }

    /// Test instrumentation (the prim-text cache spec): live entries and total rasterizations.
    pub(super) fn debug_stats(&self) -> String {
        format!(
            "{{\"entries\":{},\"rasterizations\":{}}}",
            self.cache.len(),
            self.cache.rasterizations()
        )
    }

    pub(super) fn rasterizations(&self) -> u64 {
        self.cache.rasterizations()
    }

    /// Compact a nearly full atlas before the frame begins. The runs this chart drew most
    /// recently move on the GPU, so a pan across dense text keeps them without a burst of
    /// browser rasterizations, and the frame never overflows into the Canvas2D fallback.
    pub(super) fn compact_atlas(
        &mut self,
        atlas: &mut LabelAtlas,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) {
        let epoch = atlas.epoch();
        self.cache
            .compact(epoch, |slots| atlas.compact(device, queue, slots));
    }

    /// Upload every run rasterized since the last flush, one copy per touched atlas shelf.
    /// Call once per frame after lowering and before submitting draws that sample the atlas.
    pub(super) fn flush_uploads(&mut self, atlas: &LabelAtlas, queue: &wgpu::Queue) {
        if self.pending.epoch == atlas.epoch() {
            for region in self.pending.regions.drain(..) {
                atlas.upload_external(queue, self.canvas.image_source(), region);
            }
        }
        self.pending.regions.clear();
    }

    /// Forget cached metrics and rasters after a web font load changed glyph shapes.
    pub(super) fn invalidate_fonts(&mut self) {
        self.metrics.clear();
        self.cache.clear();
        self.state = RasterState::default();
    }
}
