//! The GPUI binding: walks a [`ScenePlan`] and issues the corresponding `gpui::Window` calls.
//!
//! Compiled only with the `gpui-backend` feature. Everything interesting already happened in
//! [`crate::executor`]; this module is deliberately a thin, order-preserving translation so there
//! is exactly one place where GPUI types appear.
//!
//! # Coordinate conversion
//!
//! `Window::paint_quad` and `Window::paint_path` multiply their inputs by the window's scale factor
//! before inserting into the scene. Aeris's IR is already in device px, so every coordinate is
//! divided by the scale factor here and offset by the element's offset. The round trip
//! (`device / sf * sf`) is accurate to ~1e-5 px at chart scale — orders of magnitude below one
//! pixel of coverage — and [`crate::GpuiChartRenderer::plan_frame`] refuses to paint a frame whose
//! `pixel_ratio` disagrees with the window, so the two never drift apart.
//!
//! # Why no `paint_layer`
//!
//! GPUI derives a primitive's draw order from a bounds tree: a primitive that overlaps existing
//! ones gets a strictly higher order, and `Scene::finish` sorts by it. That preserves insertion
//! order wherever it is observable. `Window::paint_layer`, by contrast, forces every primitive
//! inside it to share one order — which would flatten the chart's z-order. Clipping therefore goes
//! through `with_content_mask`, which affects masking only.

use std::{
    borrow::Borrow,
    collections::HashMap,
    hash::{Hash, Hasher},
    rc::Rc,
    sync::Arc,
};

use gpui::{
    App, Background, Bounds, ContentMask, FillOptions, FillRule, Font, FontStyle, FontWeight, Hsla,
    LineCap, LineJoin, Path, PathBuilder, PathStyle, Pixels, RenderImage, Rgba, ShapedLine,
    SharedString, TransformationMatrix, Window, fill, linear_color_stop, linear_gradient, point,
    px, radians, size,
};
use image::{Frame, RgbaImage};
use smallvec::SmallVec;

use aeris_charts_render::color::Color;
use aeris_charts_render::draw_list::ImageSampling;

use crate::metrics::GpuiFrameMetrics;
use crate::quad_batch::{QUAD_BATCH_THRESHOLD, QuadBatcher, plain_quad_run};
use crate::scene::{DeviceRect, Paint, PathCommand, PathStyleSpec, SceneOp, ScenePlan, TextRun};
use crate::text;
use crate::{AerisViewport, GpuiChartRenderer, GpuiRenderError, PreparedAerisFrame};

/// The gradient angle for a top-to-bottom ramp.
///
/// GPUI documents `linear_gradient`'s angle as CSS `linear-gradient`'s: 0 points to the top and
/// values increase clockwise, so 180° is "to bottom" — the direction every vertical gradient in the
/// `Prim` IR runs (`Gradient { top, bottom }`).
const TO_BOTTOM_DEGREES: f32 = 180.0;

/// Aeris's 8-bit sRGB color as a GPUI `Hsla`.
///
/// GPUI stores colors as `Hsla`, so this round-trip is unavoidable. It is lossless in practice:
/// `Rgba -> Hsla -> Rgba` is exact in real arithmetic and carries ~1e-7 relative error in f32,
/// which cannot move an 8-bit channel.
pub fn to_hsla(color: Color) -> Hsla {
    Hsla::from(Rgba {
        r: color.r() as f32 / 255.0,
        g: color.g() as f32 / 255.0,
        b: color.b() as f32 / 255.0,
        a: color.a() as f32 / 255.0,
    })
}

/// A [`Paint`] as a GPUI `Background`.
pub fn to_background(paint: Paint) -> Background {
    match paint {
        Paint::Solid(c) => to_hsla(c).into(),
        Paint::VGradient { top, bottom } => linear_gradient(
            TO_BOTTOM_DEGREES,
            linear_color_stop(to_hsla(top), 0.0),
            linear_color_stop(to_hsla(bottom), 1.0),
        ),
    }
}

/// Maps device px to the window's logical px.
#[derive(Clone, Copy, Debug)]
struct Transform {
    offset_x: f32,
    offset_y: f32,
    inv_scale: f32,
}

impl Transform {
    /// The element's top-left corner is snapped to the device-pixel grid. A scrolled or fractionally laid
    /// out element otherwise shifts every integer-aligned device rect by a sub-pixel phase, and
    /// GPUI antialiases a one-pixel rule across two lighter pixels.
    fn new(viewport: AerisViewport, scale_factor: f32) -> Self {
        let inv_scale = 1.0 / scale_factor;
        Self {
            offset_x: (viewport.offset_x * scale_factor).round() * inv_scale,
            offset_y: (viewport.offset_y * scale_factor).round() * inv_scale,
            inv_scale,
        }
    }

    fn x(&self, device_x: f32) -> Pixels {
        px(self.offset_x + device_x * self.inv_scale)
    }

    fn y(&self, device_y: f32) -> Pixels {
        px(self.offset_y + device_y * self.inv_scale)
    }

    fn len(&self, device_len: f32) -> Pixels {
        px(device_len * self.inv_scale)
    }

    fn point(&self, device_x: f32, device_y: f32) -> gpui::Point<Pixels> {
        point(self.x(device_x), self.y(device_y))
    }

    fn bounds(&self, rect: DeviceRect) -> Bounds<Pixels> {
        Bounds {
            origin: self.point(rect.x, rect.y),
            size: size(self.len(rect.w), self.len(rect.h)),
        }
    }
}

/// A GPUI `Font` for one text run.
///
/// The `Prim` IR carries a CSS family *list*; GPUI's `Font::family` takes a single name with
/// separate `fallbacks`, so the list is split on commas — the first entry becomes the family and
/// the rest become fallbacks, which is what the CSS list means.
pub fn to_font(run: &TextRun) -> Font {
    // CSS `system-ui` (the chart's default family) is GPUI's `.SystemUIFont` alias for the
    // platform UI font.
    let mut parts = run
        .family
        .split(',')
        .map(|p| p.trim().trim_matches(['"', '\''].as_ref()))
        .filter(|p| !p.is_empty())
        .map(|p| if p == "system-ui" { ".SystemUIFont" } else { p });
    let family = parts.next().unwrap_or(".SystemUIFont").to_string();
    let fallbacks: Vec<String> = parts.map(|p| p.to_string()).collect();
    Font {
        family: family.into(),
        features: Default::default(),
        fallbacks: (!fallbacks.is_empty()).then(|| gpui::FontFallbacks::from_fonts(fallbacks)),
        weight: FontWeight(run.weight as f32),
        style: if run.italic {
            FontStyle::Italic
        } else {
            FontStyle::Normal
        },
    }
}

/// Logical-pixel metrics from GPUI's native text shaper.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GpuiTextMetrics {
    pub width: f32,
    pub ascent: f32,
    pub descent: f32,
}

/// Measure one text run with the same GPUI font resolution and shaping used by chart painting.
///
/// Hosts use this during prepaint for price-axis width negotiation and tick density. The returned
/// values are logical pixels; frame construction applies DPR exactly once afterward.
pub fn measure_text(
    window: &Window,
    text: &str,
    family: &str,
    size: f32,
    weight: u16,
    italic: bool,
) -> GpuiTextMetrics {
    measure_with(window.text_system(), text, family, size, weight, italic)
}

/// A live engine text measurer (`ChartEngine::set_text_measure`) backed by the window's native
/// shaper. Every engine request is shaped exactly as painting shapes it — full labels, caret
/// prefixes, the trend `+ Add text` prompt, and device-scaled frame runs alike — the native
/// counterpart of the browser host's canvas `measureText` hook. It holds only the shared text
/// system, so it stays valid across frames without borrowing the window.
pub fn text_measurer(
    window: &Window,
) -> impl Fn(&str, f64, &str, u16, bool) -> f64 + 'static + use<> {
    let text_system = window.text_system().clone();
    move |text, size, family, weight, italic| {
        if text.is_empty() || !(size.is_finite() && size > 0.0) {
            return 0.0;
        }
        f64::from(measure_with(&text_system, text, family, size as f32, weight, italic).width)
    }
}

/// A live engine glyph metric (`ChartEngine::set_text_cap_center`) backed by the window's native
/// font metrics, the counterpart of the browser host's `measureText` ink bounds. GPUI font
/// metrics report `descent` negative below the baseline, the convention `paint_text` places with.
pub fn text_cap_centerer(
    window: &Window,
) -> impl Fn(f64, &str, u16, bool) -> aeris_charts_engine::TextCapMetrics + 'static + use<> {
    let text_system = window.text_system().clone();
    move |size, family, weight, italic| {
        if !(size.is_finite() && size > 0.0) {
            return aeris_charts_engine::TextCapMetrics::default();
        }
        let font = to_font(&TextRun {
            x: 0.0,
            y: 0.0,
            text: String::new(),
            color: Color::rgb(0, 0, 0),
            size: size as f32,
            family: family.to_owned(),
            align: aeris_charts_render::draw_list::TextAlign::Left,
            weight,
            italic,
            angle: 0.0,
        });
        let font_size = px(size as f32);
        let font_id = text_system.resolve_font(&font);
        let ascent: f32 = text_system.ascent(font_id, font_size).into();
        let descent: f32 = text_system.descent(font_id, font_size).into();
        let cap_height: f32 = text_system.cap_height(font_id, font_size).into();
        aeris_charts_engine::TextCapMetrics {
            center_offset: f64::from(text::cap_center_offset(ascent, descent, cap_height)),
            cap_height: f64::from(cap_height),
        }
    }
}

fn measure_with(
    text_system: &Rc<gpui::WindowTextSystem>,
    text: &str,
    family: &str,
    size: f32,
    weight: u16,
    italic: bool,
) -> GpuiTextMetrics {
    let run = TextRun {
        x: 0.0,
        y: 0.0,
        text: text.to_owned(),
        color: Color::rgb(0, 0, 0),
        size,
        family: family.to_owned(),
        align: aeris_charts_render::draw_list::TextAlign::Left,
        weight,
        italic,
        angle: 0.0,
    };
    let font = to_font(&run);
    let font_size = px(size);
    let font_id = text_system.resolve_font(&font);
    let ascent: f32 = text_system.ascent(font_id, font_size).into();
    let descent: f32 = text_system.descent(font_id, font_size).into();
    let gpui_run = gpui::TextRun {
        len: text.len(),
        font,
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = text_system.shape_line(
        SharedString::from(text.to_owned()),
        font_size,
        std::slice::from_ref(&gpui_run),
        None,
    );
    GpuiTextMetrics {
        width: line.width.into(),
        ascent,
        descent,
    }
}

/// Default capacity of [`ShapedTextCache`], sized for dense footprint charts (hundreds to low
/// thousands of distinct cell/summary/axis runs per frame) without thrashing.
pub(crate) const SHAPED_TEXT_CACHE_CAPACITY: usize = 4_096;

/// Bounded capacity of [`ResolvedFontCache`]. A chart uses only a few font face/size/weight pairs.
const RESOLVED_FONT_CACHE_CAPACITY: usize = 64;

/// Everything GPUI's shaping result depends on.
///
/// Position and alignment are intentionally absent: they are applied when the cached line is
/// painted, and GPUI chooses the glyph raster's subpixel variant from that paint offset. Keeping
/// them out lets moving crosshair labels reuse shaping without reusing wrongly positioned pixels.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ShapedTextKey {
    text: String,
    family: String,
    logical_size_bits: u32,
    color: Color,
    weight: u16,
    italic: bool,
}

#[cfg(test)]
impl ShapedTextKey {
    fn for_run(run: &TextRun, logical_size: Pixels) -> Self {
        let logical_size: f32 = logical_size.into();
        Self {
            text: run.text.clone(),
            family: run.family.clone(),
            logical_size_bits: logical_size.to_bits(),
            color: run.color,
            weight: run.weight,
            italic: run.italic,
        }
    }
}

/// Borrowed lookup view for [`ShapedTextKey`] so cache hits allocate zero `String`s.
trait ShapedTextKeyLookup {
    fn key_parts(&self) -> (&str, &str, u32, Color, u16, bool);
}

impl ShapedTextKeyLookup for ShapedTextKey {
    fn key_parts(&self) -> (&str, &str, u32, Color, u16, bool) {
        (
            &self.text,
            &self.family,
            self.logical_size_bits,
            self.color,
            self.weight,
            self.italic,
        )
    }
}

struct ShapedTextKeyRef<'a> {
    text: &'a str,
    family: &'a str,
    logical_size_bits: u32,
    color: Color,
    weight: u16,
    italic: bool,
}

impl ShapedTextKeyLookup for ShapedTextKeyRef<'_> {
    fn key_parts(&self) -> (&str, &str, u32, Color, u16, bool) {
        (
            self.text,
            self.family,
            self.logical_size_bits,
            self.color,
            self.weight,
            self.italic,
        )
    }
}

impl<'a> Borrow<dyn ShapedTextKeyLookup + 'a> for ShapedTextKey {
    fn borrow(&self) -> &(dyn ShapedTextKeyLookup + 'a) {
        self
    }
}

impl PartialEq for dyn ShapedTextKeyLookup + '_ {
    fn eq(&self, other: &Self) -> bool {
        self.key_parts() == other.key_parts()
    }
}

impl Eq for dyn ShapedTextKeyLookup + '_ {}

impl Hash for dyn ShapedTextKeyLookup + '_ {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key_parts().hash(state);
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ResolvedFontKey {
    family: String,
    logical_size_bits: u32,
    weight: u16,
    italic: bool,
}

trait ResolvedFontKeyLookup {
    fn font_key_parts(&self) -> (&str, u32, u16, bool);
}

impl ResolvedFontKeyLookup for ResolvedFontKey {
    fn font_key_parts(&self) -> (&str, u32, u16, bool) {
        (
            &self.family,
            self.logical_size_bits,
            self.weight,
            self.italic,
        )
    }
}

struct ResolvedFontKeyRef<'a> {
    family: &'a str,
    logical_size_bits: u32,
    weight: u16,
    italic: bool,
}

impl ResolvedFontKeyLookup for ResolvedFontKeyRef<'_> {
    fn font_key_parts(&self) -> (&str, u32, u16, bool) {
        (
            self.family,
            self.logical_size_bits,
            self.weight,
            self.italic,
        )
    }
}

impl<'a> Borrow<dyn ResolvedFontKeyLookup + 'a> for ResolvedFontKey {
    fn borrow(&self) -> &(dyn ResolvedFontKeyLookup + 'a) {
        self
    }
}

impl PartialEq for dyn ResolvedFontKeyLookup + '_ {
    fn eq(&self, other: &Self) -> bool {
        self.font_key_parts() == other.font_key_parts()
    }
}

impl Eq for dyn ResolvedFontKeyLookup + '_ {}

impl Hash for dyn ResolvedFontKeyLookup + '_ {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.font_key_parts().hash(state);
    }
}

#[derive(Clone, Debug)]
struct ResolvedFontEntry {
    font: Font,
    ascent: f32,
    descent: f32,
}

/// Small bounded cache of resolved GPUI fonts and logical-pixel font metrics keyed by
/// `(family, logical_size, weight, italic)` so shaping misses avoid re-splitting CSS font lists
/// and re-resolving platform font faces.
struct ResolvedFontCache {
    entries: HashMap<ResolvedFontKey, ResolvedFontEntry>,
    capacity: usize,
}

impl Default for ResolvedFontCache {
    fn default() -> Self {
        Self::with_capacity(RESOLVED_FONT_CACHE_CAPACITY)
    }
}

impl ResolvedFontCache {
    fn with_capacity(capacity: usize) -> Self {
        Self {
            entries: HashMap::new(),
            capacity: capacity.max(1),
        }
    }

    fn get_or_resolve(
        &mut self,
        family: &str,
        logical_size: Pixels,
        weight: u16,
        italic: bool,
        resolve: impl FnOnce() -> ResolvedFontEntry,
    ) -> ResolvedFontEntry {
        let logical_size_bits = f32::from(logical_size).to_bits();
        let lookup = ResolvedFontKeyRef {
            family,
            logical_size_bits,
            weight,
            italic,
        };
        if let Some(entry) = self.entries.get(&lookup as &dyn ResolvedFontKeyLookup) {
            return entry.clone();
        }
        if self.entries.len() >= self.capacity {
            // Bounded small cache (<= 64); clearing amortizes to O(1) without scanning.
            self.entries.clear();
        }
        let entry = resolve();
        let key = ResolvedFontKey {
            family: family.to_owned(),
            logical_size_bits,
            weight,
            italic,
        };
        self.entries.insert(key, entry.clone());
        entry
    }

    fn invalidate(&mut self) {
        self.entries.clear();
    }
}

#[derive(Clone, Debug)]
struct CachedShapedText {
    line: ShapedLine,
    /// Logical-pixel font metrics used to place the shaped line.
    ascent: f32,
    descent: f32,
}

struct LruNode {
    key: ShapedTextKey,
    value: CachedShapedText,
    prev: Option<usize>,
    next: Option<usize>,
}

/// Bounded O(1) LRU of GPUI-native shaped lines with zero-allocation borrowed hits and a companion
/// resolved-font cache.
///
/// This stays in the feature-gated backend so the default crate remains GPUI-free. `ShapedLine`
/// shares its immutable layout through an `Arc`, making a cache hit a cheap clone and avoiding
/// `WindowTextSystem::shape_line` entirely.
pub(crate) struct ShapedTextCache {
    index: HashMap<ShapedTextKey, usize>,
    nodes: Vec<LruNode>,
    head: Option<usize>,
    tail: Option<usize>,
    capacity: usize,
    hits: u32,
    misses: u32,
    fonts: ResolvedFontCache,
}

impl Default for ShapedTextCache {
    fn default() -> Self {
        Self::with_capacity(SHAPED_TEXT_CACHE_CAPACITY)
    }
}

impl ShapedTextCache {
    fn with_capacity(capacity: usize) -> Self {
        Self {
            index: HashMap::new(),
            nodes: Vec::new(),
            head: None,
            tail: None,
            capacity: capacity.max(1),
            hits: 0,
            misses: 0,
            fonts: ResolvedFontCache::default(),
        }
    }

    fn detach(&mut self, idx: usize) {
        let prev = self.nodes[idx].prev;
        let next = self.nodes[idx].next;
        match prev {
            Some(p) => self.nodes[p].next = next,
            None => self.head = next,
        }
        match next {
            Some(n) => self.nodes[n].prev = prev,
            None => self.tail = prev,
        }
        self.nodes[idx].prev = None;
        self.nodes[idx].next = None;
    }

    fn push_front(&mut self, idx: usize) {
        let old_head = self.head;
        self.nodes[idx].prev = None;
        self.nodes[idx].next = old_head;
        match old_head {
            Some(h) => self.nodes[h].prev = Some(idx),
            None => self.tail = Some(idx),
        }
        self.head = Some(idx);
    }

    fn move_to_front(&mut self, idx: usize) {
        if self.head == Some(idx) {
            return;
        }
        self.detach(idx);
        self.push_front(idx);
    }

    fn get_or_shape_run(
        &mut self,
        run: &TextRun,
        logical_size: Pixels,
        shape: impl FnOnce(&mut ResolvedFontCache) -> CachedShapedText,
    ) -> CachedShapedText {
        let logical_size_bits = f32::from(logical_size).to_bits();
        let lookup = ShapedTextKeyRef {
            text: &run.text,
            family: &run.family,
            logical_size_bits,
            color: run.color,
            weight: run.weight,
            italic: run.italic,
        };
        if let Some(&idx) = self.index.get(&lookup as &dyn ShapedTextKeyLookup) {
            self.hits += 1;
            self.move_to_front(idx);
            return self.nodes[idx].value.clone();
        }

        self.misses += 1;
        let line = shape(&mut self.fonts);
        let key = ShapedTextKey {
            text: run.text.clone(),
            family: run.family.clone(),
            logical_size_bits,
            color: run.color,
            weight: run.weight,
            italic: run.italic,
        };
        self.insert_miss(key, line.clone());
        line
    }

    #[cfg(test)]
    fn get_or_shape(
        &mut self,
        key: ShapedTextKey,
        shape: impl FnOnce() -> CachedShapedText,
    ) -> CachedShapedText {
        if let Some(&idx) = self.index.get(&key as &dyn ShapedTextKeyLookup) {
            self.hits += 1;
            self.move_to_front(idx);
            return self.nodes[idx].value.clone();
        }
        self.misses += 1;
        let line = shape();
        self.insert_miss(key, line.clone());
        line
    }

    fn insert_miss(&mut self, key: ShapedTextKey, value: CachedShapedText) {
        if self.nodes.len() < self.capacity {
            let idx = self.nodes.len();
            self.nodes.push(LruNode {
                key: key.clone(),
                value,
                prev: None,
                next: None,
            });
            self.index.insert(key, idx);
            self.push_front(idx);
        } else if let Some(evict_idx) = self.tail {
            self.detach(evict_idx);
            let old_key = std::mem::replace(&mut self.nodes[evict_idx].key, key.clone());
            self.index.remove(&old_key as &dyn ShapedTextKeyLookup);
            self.nodes[evict_idx].value = value;
            self.index.insert(key, evict_idx);
            self.push_front(evict_idx);
        }
    }

    pub(crate) fn invalidate(&mut self) {
        self.index.clear();
        self.nodes.clear();
        self.head = None;
        self.tail = None;
        self.fonts.invalidate();
    }

    fn reset_counters(&mut self) {
        self.hits = 0;
        self.misses = 0;
    }

    fn counters(&self) -> (u32, u32) {
        (self.hits, self.misses)
    }
}

/// A chart may show all 32 registered stamp images alongside depth and alert images.
const IMAGE_CACHE_ENTRIES: usize = 64;
/// Uploaded bytes retained across frames; magnified nearest images count at full size.
const IMAGE_CACHE_BYTES: usize = 64 << 20;
/// Longest uploaded image edge, within every GPUI atlas backend's texture limit.
const MAX_UPLOAD_EDGE: u32 = 4_096;

type ImageCacheKey = (u64, u8, u32, u32);

/// Bounded cache converting the shared straight-alpha RGBA8 payload into GPUI's retained image
/// resource once per immutable image, opacity, and upload magnification.
#[derive(Default)]
pub(crate) struct RasterImageCache {
    entries: HashMap<ImageCacheKey, (Arc<RenderImage>, u64, usize)>,
    bytes: usize,
    tick: u64,
    /// Evicted uploads whose atlas tiles are released before the next frame paints.
    evicted: Vec<Arc<RenderImage>>,
}

impl RasterImageCache {
    /// `upscale` repeats every texel that many times per axis; see [`nearest_upscale`].
    fn resolve(
        &mut self,
        source: &aeris_charts_render::draw_list::RasterImage,
        opacity: f32,
        (scale_x, scale_y): (u32, u32),
    ) -> Option<Arc<RenderImage>> {
        let opacity = aeris_charts_render::draw_list::quantize_image_opacity(opacity);
        let alpha = (opacity * 255.0).round() as u8;
        if alpha == 0 || scale_x == 0 || scale_y == 0 {
            return None;
        }
        let expected_len = usize::try_from(source.width)
            .ok()?
            .checked_mul(usize::try_from(source.height).ok()?)?
            .checked_mul(4)?;
        if source.width == 0 || source.height == 0 || source.pixels.len() != expected_len {
            return None;
        }
        self.tick = self.tick.wrapping_add(1);
        let key = (source.key, alpha, scale_x, scale_y);
        if let Some((image, stamp, _)) = self.entries.get_mut(&key) {
            *stamp = self.tick;
            return Some(Arc::clone(image));
        }
        // One replicated edge texel around the image keeps GPUI's bilinear sampler from
        // fading the visible edge into transparent atlas padding.
        let texel = |x: u32, y: u32| {
            let x = x.saturating_sub(1).min(source.width - 1) as usize;
            let y = y.saturating_sub(1).min(source.height - 1) as usize;
            let src = (y * source.width as usize + x) * 4;
            [
                source.pixels[src + 2],
                source.pixels[src + 1],
                source.pixels[src],
                (f32::from(source.pixels[src + 3]) * opacity).round() as u8,
            ]
        };
        let padded_width = source.width.checked_add(2)?.checked_mul(scale_x)?;
        let padded_height = source.height.checked_add(2)?.checked_mul(scale_y)?;
        let row_bytes = (padded_width as usize).checked_mul(4)?;
        let bytes = row_bytes.checked_mul(padded_height as usize)?;
        let mut pixels = Vec::with_capacity(bytes);
        for y in 0..source.height + 2 {
            let row = pixels.len();
            for x in 0..source.width + 2 {
                let bgra = texel(x, y);
                for _ in 0..scale_x {
                    pixels.extend_from_slice(&bgra);
                }
            }
            for _ in 1..scale_y {
                pixels.extend_from_within(row..row + row_bytes);
            }
        }
        let buffer = RgbaImage::from_raw(padded_width, padded_height, pixels)?;
        let image = Arc::new(RenderImage::new(SmallVec::from_elem(Frame::new(buffer), 1)));
        while !self.entries.is_empty()
            && (self.entries.len() >= IMAGE_CACHE_ENTRIES || self.bytes + bytes > IMAGE_CACHE_BYTES)
        {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, (_, stamp, _))| *stamp)
                .map(|(key, _)| *key)
            else {
                break;
            };
            if let Some((image, _, size)) = self.entries.remove(&oldest) {
                self.bytes -= size;
                self.evicted.push(image);
            }
        }
        self.bytes += bytes;
        self.entries
            .insert(key, (Arc::clone(&image), self.tick, bytes));
        Some(image)
    }

    fn take_evicted(&mut self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.evicted)
    }
}

/// Upload magnification for one axis of a nearest-sampled image. GPUI samples every sprite
/// bilinearly, so the image is uploaded with each texel repeated by the smallest power of two
/// at least as large as its on-screen magnification: blending is then confined to under one
/// device pixel at each texel edge, the hard cell edges other executors draw with a nearest
/// sampler. Powers of two keep the upload stable while zooming within a factor of two.
fn nearest_upscale(device_px_per_texel: f32, texels: u32) -> u32 {
    let wanted = if device_px_per_texel.is_finite() && device_px_per_texel > 1.0 {
        (device_px_per_texel.ceil() as u32).next_power_of_two()
    } else {
        1
    };
    let limit = (MAX_UPLOAD_EDGE / texels.saturating_add(2)).max(1);
    wanted.min(1 << (31 - limit.leading_zeros()))
}

/// Device-px placement of the padded GPUI sprite that maps `source` texels exactly onto the
/// visible `rect`; the caller clips the sprite to `rect`.
fn image_sprite_rect(rect: DeviceRect, source: [f32; 4], width: u32, height: u32) -> DeviceRect {
    let [x, y, w, h] = source;
    let texel_width = rect.w / w;
    let texel_height = rect.h / h;
    DeviceRect::new(
        rect.x - (x + 1.0) * texel_width,
        rect.y - (y + 1.0) * texel_height,
        (width as f32 + 2.0) * texel_width,
        (height as f32 + 2.0) * texel_height,
    )
}

impl GpuiChartRenderer {
    /// Lower a prepared frame and paint it into `window`.
    ///
    /// Call from a GPUI element's `paint` phase. The frame must already be built (see
    /// [`PreparedAerisFrame`]): this method only reads it, so no model, layout, or indicator
    /// recomputation happens during paint, and no engine lock is held while the scene is emitted.
    ///
    /// Returns [`GpuiRenderError::ScaleFactorMismatch`] if the frame was built for a different DPR
    /// than the window reports, rather than silently painting a mis-scaled chart.
    pub fn paint_frame(
        &mut self,
        prepared: &PreparedAerisFrame<'_>,
        viewport: AerisViewport,
        scale_factor: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<GpuiFrameMetrics, GpuiRenderError> {
        let metrics = self.plan_frame(prepared, scale_factor)?;
        self.paint_planned_frame(prepared, viewport, scale_factor, window, cx, metrics)
    }

    /// Paint the already-lowered plan again without rebuilding it. Hosts use this when GPUI asks
    /// for presentation but neither the canonical engine frame nor renderer options changed.
    pub fn paint_planned_frame(
        &mut self,
        prepared: &PreparedAerisFrame<'_>,
        viewport: AerisViewport,
        scale_factor: f32,
        window: &mut Window,
        cx: &mut App,
        mut metrics: GpuiFrameMetrics,
    ) -> Result<GpuiFrameMetrics, GpuiRenderError> {
        if !scale_factor.is_finite() || scale_factor <= 0.0 {
            return Err(GpuiRenderError::InvalidScaleFactor(scale_factor));
        }
        if (prepared.frame.pixel_ratio - f64::from(scale_factor)).abs() > crate::SCALE_EPSILON {
            return Err(GpuiRenderError::ScaleFactorMismatch {
                frame: prepared.frame.pixel_ratio,
                window: scale_factor,
            });
        }
        let started = std::time::Instant::now();
        self.shaped_text.reset_counters();
        let background_bounds = Bounds::new(
            Transform::new(viewport, scale_factor).point(0.0, 0.0),
            size(px(viewport.width), px(viewport.height)),
        );
        window.paint_quad(fill(background_bounds, to_background(prepared.background)));
        // Move the plan out so the borrow checker allows both caches alongside it; the allocation
        // returns to `self` before the method ends, so nothing is reallocated.
        let plan = std::mem::take(&mut self.plan);
        paint_plan(
            &plan,
            &mut self.shaped_text,
            &mut self.images,
            &mut self.quad_batcher,
            viewport,
            scale_factor,
            window,
            cx,
            &mut metrics,
        );
        self.plan = plan;
        let (hits, misses) = self.shaped_text.counters();
        metrics.text_cache_hits = hits;
        metrics.text_cache_misses = misses;
        metrics.paint_nanos = started.elapsed().as_nanos() as u64;
        Ok(metrics)
    }
}

impl GpuiChartRenderer {
    /// Paint a bare `Prim` layer into `window`, with no frame or clip around it.
    ///
    /// The counterpart of [`GpuiChartRenderer::plan_prims`]: used by the pixel-parity harness, which
    /// must put the *identical* prim list through GPUI and through `aeris_charts_native` to attribute any
    /// residual. Hosts should use [`GpuiChartRenderer::paint_frame`].
    pub fn paint_prims(
        &mut self,
        prims: &[aeris_charts_render::draw_list::Prim],
        points: &[[f32; 2]],
        viewport: AerisViewport,
        scale_factor: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> GpuiFrameMetrics {
        let mut metrics = self.plan_prims(prims, points);
        let started = std::time::Instant::now();
        self.shaped_text.reset_counters();
        let plan = std::mem::take(&mut self.plan);
        paint_plan(
            &plan,
            &mut self.shaped_text,
            &mut self.images,
            &mut self.quad_batcher,
            viewport,
            scale_factor,
            window,
            cx,
            &mut metrics,
        );
        self.plan = plan;
        let (hits, misses) = self.shaped_text.counters();
        metrics.text_cache_hits = hits;
        metrics.text_cache_misses = misses;
        metrics.paint_nanos = started.elapsed().as_nanos() as u64;
        metrics
    }
}

/// Walk a plan and issue its GPUI calls, in order.
///
/// Clip ops are handled by recursing into the masked range rather than by mutating a stack:
/// `Window::with_content_mask` is a scoped call, so the nesting has to be expressed as nesting.
#[allow(clippy::too_many_arguments)] // one context bundle per GPUI paint call; a wrapper struct
// would only move these borrows behind another name
fn paint_plan(
    plan: &ScenePlan,
    shaped_text: &mut ShapedTextCache,
    images: &mut RasterImageCache,
    quad_batcher: &mut QuadBatcher,
    viewport: AerisViewport,
    scale_factor: f32,
    window: &mut Window,
    cx: &mut App,
    metrics: &mut GpuiFrameMetrics,
) {
    // The previous frame has been presented, so its evicted uploads can leave the atlas.
    for image in images.take_evicted() {
        // Removal only fails for an image the atlas never received; nothing is retained then.
        let _ = window.drop_image(image);
    }
    let transform = Transform::new(viewport, scale_factor);
    paint_range(
        plan,
        0,
        plan.ops.len(),
        transform,
        shaped_text,
        images,
        quad_batcher,
        window,
        cx,
        metrics,
    );
}

#[allow(clippy::too_many_arguments)] // one context bundle per GPUI paint call; splitting it would
// only move the arguments behind a struct with no gain
fn paint_range(
    plan: &ScenePlan,
    start: usize,
    end: usize,
    transform: Transform,
    shaped_text: &mut ShapedTextCache,
    images: &mut RasterImageCache,
    quad_batcher: &mut QuadBatcher,
    window: &mut Window,
    cx: &mut App,
    metrics: &mut GpuiFrameMetrics,
) {
    let mut i = start;
    while i < end {
        match &plan.ops[i] {
            SceneOp::PushClip(rect) => {
                let inner_start = i + 1;
                let inner_end = matching_pop(plan, inner_start, end);
                let mask = ContentMask {
                    bounds: transform.bounds(*rect),
                };
                window.with_content_mask(Some(mask), |window| {
                    paint_range(
                        plan,
                        inner_start,
                        inner_end,
                        transform,
                        shaped_text,
                        images,
                        quad_batcher,
                        window,
                        cx,
                        metrics,
                    );
                });
                // Skip the block and its PopClip.
                i = if inner_end < end { inner_end + 1 } else { end };
            }
            SceneOp::PopClip => {
                // Only reachable for an unbalanced plan, which the executor never produces.
                i += 1;
            }
            SceneOp::Quad { .. } => {
                // Each `paint_quad` inserts into GPUI's bounds tree, and quads interleaved with
                // paths split the paths into separately rasterized batches. Long runs of plain
                // quads are therefore submitted as one path per order-safe group; see
                // `quad_batch` for why the regrouping cannot change the output.
                let run = plain_quad_run(&plan.ops, i, end);
                if run < QUAD_BATCH_THRESHOLD {
                    paint_single_quad(&plan.ops[i], transform, window);
                    i += 1;
                    continue;
                }
                let ops = &plan.ops[i..i + run];
                quad_batcher.group(ops);
                for group in quad_batcher.groups() {
                    let members = quad_batcher.members(group);
                    if members.len() >= QUAD_BATCH_THRESHOLD
                        && let Some(path) = build_quad_group_path(ops, members, transform)
                    {
                        window.paint_path(path, to_background(group.paint));
                        metrics.batched_quads += members.len() as u32;
                        metrics.quad_batches += 1;
                    } else {
                        for &member in members {
                            paint_single_quad(&ops[member as usize], transform, window);
                        }
                    }
                }
                i += run;
            }
            SceneOp::Path {
                first_command,
                command_count,
                style,
                fill: paint,
            } => {
                if let Some(path) =
                    build_path(plan, *first_command, *command_count, style, transform)
                {
                    window.paint_path(path, to_background(*paint));
                }
                i += 1;
            }
            SceneOp::Text(run) => {
                if run.angle == 0.0 {
                    paint_text(run, transform, shaped_text, window, cx, metrics);
                } else {
                    paint_rotated_text(run, transform, shaped_text, window, cx, metrics);
                }
                i += 1;
            }
            SceneOp::Image {
                image,
                source,
                rect,
                opacity,
                sampling,
            } => {
                let upscale = match sampling {
                    ImageSampling::Linear => (1, 1),
                    ImageSampling::Nearest => (
                        nearest_upscale(rect.w / source[2], image.width),
                        nearest_upscale(rect.h / source[3], image.height),
                    ),
                };
                if let Some(data) = images.resolve(image, *opacity, upscale) {
                    let bounds = transform.bounds(*rect);
                    let image_bounds = transform.bounds(image_sprite_rect(
                        *rect,
                        *source,
                        image.width,
                        image.height,
                    ));
                    match window.paint_image(
                        bounds,
                        image_bounds,
                        gpui::Corners::default(),
                        data,
                        0,
                        false,
                    ) {
                        Ok(()) => metrics.image_runs_painted += 1,
                        Err(_) => metrics.image_paint_failures += 1,
                    }
                } else {
                    metrics.image_paint_failures += 1;
                }
                i += 1;
            }
        }
    }
}

fn escape_svg_text(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// The SVG renderer may resolve a different font face from GPUI's text shaper. Leave one em
/// around the measured run so descenders, italic overhang, and antialiasing are not cut by the
/// SVG viewport. The sprite corner moves by the same amount, keeping the visible text at its anchor.
fn rotated_text_sprite_bounds(
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    pad: f32,
) -> Bounds<Pixels> {
    Bounds {
        origin: point(px(left - pad), px(top - pad)),
        size: size(px(width + 2.0 * pad), px(height + 2.0 * pad)),
    }
}

/// The `ShapedLine::paint` offset that puts a run's baseline on the shared Canvas2D contract,
/// in logical px. Painting with `line_height = ascent - descent` places the baseline at exactly
/// `offset.y + ascent` (see [`paint_text`]).
fn text_paint_offset(
    run: &TextRun,
    transform: Transform,
    width: f32,
    ascent: f32,
    descent: f32,
) -> gpui::Point<Pixels> {
    let anchor_x: f32 = transform.x(run.x).into();
    let anchor_y: f32 = transform.y(run.y).into();
    let left = text::aligned_left(anchor_x, width, run.align);
    let baseline = text::middle_baseline(anchor_y, ascent, descent);
    point(px(left), px(baseline - ascent))
}

/// Unrotated layout of a rotated run's SVG sprite, in logical px.
struct RotatedTextSprite {
    bounds: Bounds<Pixels>,
    /// Sprite viewport size, including the ink margin on every side.
    width: f32,
    height: f32,
    /// The SVG `<text>` anchor (left edge, baseline) inside the sprite.
    text_x: f32,
    text_y: f32,
}

/// The sprite reuses the plain-text paint offset, so at zero degrees its glyph anchor is the
/// one [`paint_text`] uses for the same run and metrics.
fn rotated_text_sprite(
    run: &TextRun,
    transform: Transform,
    width: f32,
    ascent: f32,
    descent: f32,
) -> RotatedTextSprite {
    let width = width.max(1.0);
    let offset = text_paint_offset(run, transform, width, ascent, descent);
    let height = (ascent - descent).max(f32::from(transform.len(run.size)));
    // Use a whole device-pixel margin so GPUI's bounds snapping does not shift the glyphs.
    let pad = run.size.ceil().max(1.0) * transform.inv_scale;
    RotatedTextSprite {
        bounds: rotated_text_sprite_bounds(
            f32::from(offset.x),
            f32::from(offset.y),
            width,
            height,
            pad,
        ),
        width: width + 2.0 * pad,
        height: height + 2.0 * pad,
        text_x: pad,
        text_y: pad + ascent,
    }
}

fn shape_cached_run(
    run: &TextRun,
    font_size: Pixels,
    shaped_text: &mut ShapedTextCache,
    window: &Window,
) -> CachedShapedText {
    shaped_text.get_or_shape_run(run, font_size, |fonts| {
        let text_system = window.text_system();
        let resolved = fonts.get_or_resolve(&run.family, font_size, run.weight, run.italic, || {
            let font = to_font(run);
            let font_id = text_system.resolve_font(&font);
            let ascent: f32 = text_system.ascent(font_id, font_size).into();
            let descent: f32 = text_system.descent(font_id, font_size).into();
            ResolvedFontEntry {
                font,
                ascent,
                descent,
            }
        });
        let gpui_run = gpui::TextRun {
            len: run.text.len(),
            font: resolved.font,
            color: to_hsla(run.color),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = text_system.shape_line(
            SharedString::from(run.text.clone()),
            font_size,
            std::slice::from_ref(&gpui_run),
            None,
        );
        CachedShapedText {
            line,
            ascent: resolved.ascent,
            descent: resolved.descent,
        }
    })
}

/// GPUI's shaped-line painter has no affine-transform parameter. Rotated runs therefore use
/// GPUI's transformed monochrome-sprite path: the same system font is rasterized once into the
/// sprite atlas and the sprite is rotated around the canonical aligned anchor. The atlas key
/// excludes the angle, so dragging an endpoint reuses glyph coverage instead of rerasterizing it.
#[allow(clippy::too_many_arguments)]
fn paint_rotated_text(
    run: &TextRun,
    transform: Transform,
    shaped_text: &mut ShapedTextCache,
    window: &mut Window,
    cx: &mut App,
    metrics: &mut GpuiFrameMetrics,
) {
    let font_size = transform.len(run.size);
    let cached = shape_cached_run(run, font_size, shaped_text, window);

    let font_size_value = f32::from(font_size);
    let anchor_x = f32::from(transform.x(run.x));
    let anchor_y = f32::from(transform.y(run.y));
    let RotatedTextSprite {
        bounds,
        width: sprite_width,
        height: sprite_height,
        text_x,
        text_y,
    } = rotated_text_sprite(
        run,
        transform,
        f32::from(cached.line.width),
        cached.ascent,
        cached.descent,
    );
    // SVG resolves the requested CSS family independently of GPUI's font resolver. A missing
    // family can therefore fall back to a different face; the shared baseline still uses GPUI's
    // measured metrics, but glyph shapes/advances are only guaranteed when both resolve that face.
    let family = escape_svg_text(&run.family);
    let value = escape_svg_text(&run.text);
    let style = if run.italic { "italic" } else { "normal" };
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{sprite_width}" height="{sprite_height}" viewBox="0 0 {sprite_width} {sprite_height}"><text x="{text_x}" y="{text_y}" font-family="{family}" font-size="{font_size_value}" font-weight="{weight}" font-style="{style}" fill="white">{value}</text></svg>"#,
        weight = run.weight,
    );
    let scale_factor = 1.0 / transform.inv_scale;
    let pivot = point(
        gpui::ScaledPixels(anchor_x * scale_factor),
        gpui::ScaledPixels(anchor_y * scale_factor),
    );
    let matrix = TransformationMatrix::unit()
        .translate(pivot)
        .rotate(radians(run.angle))
        .translate(point(
            gpui::ScaledPixels(-pivot.x.0),
            gpui::ScaledPixels(-pivot.y.0),
        ));
    let key = SharedString::from(format!("Aeris-rotated-text:{svg}"));
    match window.paint_svg(
        bounds,
        key,
        Some(svg.as_bytes()),
        matrix,
        to_hsla(run.color),
        cx,
    ) {
        Ok(()) => metrics.glyph_runs_painted += 1,
        Err(_) => metrics.dropped_prims += 1,
    }
}

fn paint_single_quad(op: &SceneOp, transform: Transform, window: &mut Window) {
    let SceneOp::Quad {
        rect,
        fill: paint,
        corner_radii,
        border_width,
        border_color,
    } = op
    else {
        return;
    };
    let mut quad = fill(transform.bounds(*rect), to_background(*paint));
    let [lt, rt, rb, lb] = *corner_radii;
    if lt != 0.0 || rt != 0.0 || rb != 0.0 || lb != 0.0 {
        quad.corner_radii = gpui::Corners {
            top_left: transform.len(lt),
            top_right: transform.len(rt),
            bottom_right: transform.len(rb),
            bottom_left: transform.len(lb),
        };
    }
    if *border_width > 0.0 {
        quad.border_widths = gpui::Edges::all(transform.len(*border_width));
        quad.border_color = to_hsla(*border_color);
    }
    window.paint_quad(quad);
}

/// One closed rect contour per member quad of `ops`, filled non-zero in a single `gpui::Path`.
///
/// Non-zero, not even-odd: every member shares one paint and is independently opaque, so two
/// members that happen to overlap (adjacent grid lines crossing, abutting candle bodies) must
/// still paint as solid coverage over the whole union. Every contour here winds the same
/// direction (`move_to` then three `line_to`s clockwise in device space), so non-zero and
/// even-odd agree everywhere except such an overlap, where even-odd would wrongly punch a hole.
fn build_quad_group_path(ops: &[SceneOp], members: &[u32], transform: Transform) -> Option<Path> {
    let mut builder: Option<PathBuilder> = None;
    for &member in members {
        let Some(SceneOp::Quad { rect, .. }) = ops.get(member as usize) else {
            continue;
        };
        let (x0, y0) = (rect.x, rect.y);
        let (x1, y1) = (rect.x + rect.w, rect.y + rect.h);
        let b = builder.get_or_insert_with(|| {
            PathBuilder::fill().with_style(PathStyle::Fill(FillOptions {
                fill_rule: FillRule::NonZero,
            }))
        });
        b.move_to(transform.point(x0, y0));
        b.line_to(transform.point(x1, y0));
        b.line_to(transform.point(x1, y1));
        b.line_to(transform.point(x0, y1));
        b.close();
    }
    builder.and_then(|b| b.build().ok())
}

/// Index of the `PopClip` matching the `PushClip` that opened at `start - 1`, or `end`.
fn matching_pop(plan: &ScenePlan, start: usize, end: usize) -> usize {
    let mut depth = 0usize;
    for (offset, op) in plan.ops[start..end].iter().enumerate() {
        match op {
            SceneOp::PushClip(_) => depth += 1,
            SceneOp::PopClip => {
                if depth == 0 {
                    return start + offset;
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    end
}

/// Build a GPUI `Path` by replaying one [`PathCommand`] run through a real `gpui::PathBuilder`.
///
/// A fill always closes every contour and uses even-odd (see [`SceneOp::Path`]'s doc comment on
/// holes); a stroke carries its width, caps, joins and dash array exactly as recorded. GPUI's own
/// analytic rasterizer (`path_winding.rs`) supplies the edge antialiasing — this adapter no longer
/// encodes any coverage itself.
fn build_path(
    plan: &ScenePlan,
    first_command: u32,
    command_count: u32,
    style: &PathStyleSpec,
    transform: Transform,
) -> Option<Path> {
    let commands = plan.path_command_range(first_command, command_count);
    if commands.is_empty() {
        return None;
    }
    let mut builder = match style {
        PathStyleSpec::Fill => PathBuilder::fill(),
        PathStyleSpec::Stroke {
            line_width,
            line_cap,
            line_join,
            miter_limit,
            dash_array,
        } => {
            let mut b = PathBuilder::stroke(transform.len(*line_width)).with_style(
                PathStyle::Stroke(gpui::StrokeOptions {
                    line_width: f32::from(transform.len(*line_width)),
                    line_cap: match line_cap {
                        crate::scene::LineCap::Butt => LineCap::Butt,
                        crate::scene::LineCap::Square => LineCap::Square,
                        crate::scene::LineCap::Round => LineCap::Round,
                    },
                    line_join: match line_join {
                        crate::scene::LineJoin::Miter => LineJoin::Miter,
                        crate::scene::LineJoin::MiterClip => LineJoin::MiterClip,
                        crate::scene::LineJoin::Round => LineJoin::Round,
                        crate::scene::LineJoin::Bevel => LineJoin::Bevel,
                    },
                    miter_limit: *miter_limit,
                }),
            );
            if !dash_array.is_empty() {
                let dashes: Vec<Pixels> = dash_array.iter().map(|&d| transform.len(d)).collect();
                b = b.dash_array(&dashes);
            }
            b
        }
    };
    for cmd in commands {
        match *cmd {
            PathCommand::MoveTo { x, y } => builder.move_to(transform.point(x, y)),
            PathCommand::LineTo { x, y } => builder.line_to(transform.point(x, y)),
            PathCommand::QuadTo {
                ctrl_x,
                ctrl_y,
                x,
                y,
            } => {
                builder.curve_to(transform.point(x, y), transform.point(ctrl_x, ctrl_y));
            }
            PathCommand::CubicTo {
                ctrl_a_x,
                ctrl_a_y,
                ctrl_b_x,
                ctrl_b_y,
                x,
                y,
            } => {
                builder.cubic_bezier_to(
                    transform.point(x, y),
                    transform.point(ctrl_a_x, ctrl_a_y),
                    transform.point(ctrl_b_x, ctrl_b_y),
                );
            }
            PathCommand::ArcTo {
                radius_x,
                radius_y,
                x_rotation,
                large_arc,
                sweep,
                x,
                y,
            } => {
                builder.arc_to(
                    point(transform.len(radius_x), transform.len(radius_y)),
                    px(x_rotation),
                    large_arc,
                    sweep,
                    transform.point(x, y),
                );
            }
            PathCommand::Close => builder.close(),
        }
    }
    // `FillOptions::fill_rule` already defaults to `EvenOdd` (see `PathStyleSpec`'s doc comment),
    // so only the explicit `with_style` call above is needed; a fill has no further style to set.
    builder.build().ok()
}

/// Shape and paint one text run (§8 Stage 2: GPUI's own text system).
///
/// Placement reproduces the Canvas2D contract the other backends implement: `x` is the aligned
/// edge, `y` is the run's vertical center, and the baseline is
/// `y + (ascent + descent) / 2` in `ab_glyph` sign convention, which GPUI font metrics share
/// (`descent` negative below the baseline).
///
/// `ShapedLine::paint` positions glyphs at `offset.y + (line_height - ascent - descent) / 2 +
/// ascent` with its layout's positive descent. Passing `line_height = ascent - descent` (the full
/// line box) zeroes that padding term, so the baseline is exactly `offset.y + ascent` and the
/// offset follows directly from the target baseline.
fn paint_text(
    run: &TextRun,
    transform: Transform,
    shaped_text: &mut ShapedTextCache,
    window: &mut Window,
    cx: &mut App,
    metrics: &mut GpuiFrameMetrics,
) {
    // GPUI's text system works in logical px, so the run's device-px size converts too.
    let font_size = transform.len(run.size);
    let cached = shape_cached_run(run, font_size, shaped_text, window);

    // Placement in logical px, from the cached GPUI metrics.
    let offset = text_paint_offset(
        run,
        transform,
        cached.line.width.into(),
        cached.ascent,
        cached.descent,
    );
    let line_height = px(cached.ascent - cached.descent);

    if cached
        .line
        .paint(offset, line_height, gpui::TextAlign::Left, None, window, cx)
        .is_ok()
    {
        metrics.glyph_runs_painted += 1;
    } else {
        metrics.dropped_prims += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aeris_charts_render::draw_list::TextAlign;

    #[test]
    fn zero_degree_rotated_text_paints_its_glyph_origin_where_plain_text_does() {
        // Logical-px GPUI metrics for one shaped run at a fractional window scale.
        let (width, ascent, descent) = (47.6f32, 11.2f32, -2.9f32);
        for scale in [1.0f32, 1.5, 2.0] {
            let transform = Transform::new(AerisViewport::new(12.0, 34.0, 800.0, 600.0), scale);
            for align in [TextAlign::Left, TextAlign::Center, TextAlign::Right] {
                let mut text_run = run("Inter");
                text_run.x = 101.3;
                text_run.y = 57.8;
                text_run.size = 13.0;
                text_run.text = "Trend 42".into();
                text_run.align = align;
                // `paint_text` puts the baseline at `offset.y + ascent`.
                let offset = text_paint_offset(&text_run, transform, width, ascent, descent);
                let (plain_left, plain_baseline) =
                    (f32::from(offset.x), f32::from(offset.y) + ascent);
                let sprite = rotated_text_sprite(&text_run, transform, width, ascent, descent);
                let glyph_left = f32::from(sprite.bounds.origin.x) + sprite.text_x;
                let glyph_baseline = f32::from(sprite.bounds.origin.y) + sprite.text_y;
                // GPUI snaps both paint origins to device pixels; the computed placements must
                // agree well inside that rounding.
                let tolerance = 1e-3 / scale;
                assert!(
                    (glyph_left - plain_left).abs() < tolerance,
                    "scale {scale} {align:?}: left {glyph_left} vs {plain_left}"
                );
                assert!(
                    (glyph_baseline - plain_baseline).abs() < tolerance,
                    "scale {scale} {align:?}: baseline {glyph_baseline} vs {plain_baseline}"
                );
                // The sprite keeps a whole-device-pixel ink margin on every side.
                let pad_device = sprite.text_x * scale;
                assert!((pad_device - pad_device.round()).abs() < 1e-4 && pad_device >= 1.0);
                assert!(sprite.width > width && sprite.height > ascent - descent);
            }
        }
    }

    #[test]
    fn raster_image_cache_passes_bgra_pixels_to_gpui() {
        let source = aeris_charts_render::draw_list::RasterImage {
            key: 1,
            width: 2,
            height: 1,
            pixels: Arc::from([255, 0, 0, 255, 0, 0, 255, 128]),
        };
        let image = RasterImageCache::default()
            .resolve(&source, 1.0, (1, 1))
            .expect("valid image");
        let expected_row = [
            0, 0, 255, 255, 0, 0, 255, 255, 255, 0, 0, 128, 255, 0, 0, 128,
        ];
        let bytes = image.as_bytes(0).expect("GPUI image payload");
        assert_eq!(bytes.len(), expected_row.len() * 3);
        assert!(
            bytes
                .chunks_exact(expected_row.len())
                .all(|row| row == expected_row)
        );
        assert_eq!(source.pixels.as_ref(), &[255, 0, 0, 255, 0, 0, 255, 128]);
    }

    #[test]
    fn raster_image_cache_skips_zero_alpha_and_reuses_the_quantized_byte_key() {
        let source = aeris_charts_render::draw_list::RasterImage {
            key: 2,
            width: 1,
            height: 1,
            pixels: Arc::from([255, 0, 0, 255]),
        };
        let mut cache = RasterImageCache::default();
        for opacity in [-0.1, 0.0, 0.001] {
            assert!(cache.resolve(&source, opacity, (1, 1)).is_none());
            assert!(cache.entries.is_empty());
        }
        let first = cache.resolve(&source, 0.72, (1, 1)).unwrap();
        let same_byte = cache.resolve(&source, 184.0 / 255.0, (1, 1)).unwrap();
        assert!(Arc::ptr_eq(&first, &same_byte));
        assert_eq!(cache.entries.len(), 1);
        assert!(cache.entries.contains_key(&(source.key, 184, 1, 1)));
        assert_eq!(first.as_bytes(0).unwrap()[3], 184);
        assert!(cache.resolve(&source, 1.0 / 255.0, (1, 1)).is_some());
        assert_eq!(cache.entries.len(), 2);
    }

    #[test]
    fn nearest_upload_repeats_each_texel_by_its_magnification() {
        let source = aeris_charts_render::draw_list::RasterImage {
            key: 3,
            width: 2,
            height: 1,
            pixels: Arc::from([255, 0, 0, 255, 0, 0, 255, 255]),
        };
        let mut cache = RasterImageCache::default();
        let image = cache.resolve(&source, 1.0, (4, 2)).unwrap();
        let bytes = image.as_bytes(0).unwrap();
        // (2 + 2) * 4 texels wide, (1 + 2) * 2 rows; BGRA red then blue, edges replicated.
        let red = [0, 0, 255, 255];
        let blue = [255, 0, 0, 255];
        let row: Vec<u8> = [red; 8].into_iter().chain([blue; 8]).flatten().collect();
        assert_eq!(bytes.len(), row.len() * 6);
        assert!(bytes.chunks_exact(row.len()).all(|line| line == row));
        assert_eq!(cache.bytes, bytes.len());
        assert!(!Arc::ptr_eq(
            &image,
            &cache.resolve(&source, 1.0, (1, 1)).unwrap()
        ));
    }

    #[test]
    fn image_cache_evicts_to_its_byte_budget_and_releases_evicted_uploads() {
        let source = |key| aeris_charts_render::draw_list::RasterImage {
            key,
            width: 1,
            height: 1,
            pixels: Arc::from([255; 4]),
        };
        let mut cache = RasterImageCache::default();
        // Each padded 3 x 3 upload magnified 341x is 1023 x 1023 x 4 bytes (just under 4 MiB),
        // so the 64 MiB budget holds 16.
        for key in 0..17 {
            cache.resolve(&source(key), 1.0, (341, 341)).unwrap();
        }
        assert_eq!(cache.entries.len(), 16);
        assert!(cache.bytes <= IMAGE_CACHE_BYTES);
        assert!(!cache.entries.keys().any(|key| key.0 == 0));
        assert_eq!(cache.take_evicted().len(), 1);
        assert!(cache.take_evicted().is_empty());
    }

    #[test]
    fn nearest_upscale_covers_the_magnification_in_powers_of_two_within_the_upload_limit() {
        assert_eq!(nearest_upscale(0.5, 32), 1);
        assert_eq!(nearest_upscale(1.0, 32), 1);
        assert_eq!(nearest_upscale(1.2, 32), 2);
        assert_eq!(nearest_upscale(9.0, 32), 16);
        assert_eq!(nearest_upscale(f32::NAN, 32), 1);
        // 4096 / (1000 + 2) = 4 texels per source texel at most.
        assert_eq!(nearest_upscale(30.0, 1_000), 4);
        assert_eq!(nearest_upscale(30.0, 5_000), 1);
    }

    #[test]
    fn sprite_maps_its_source_texels_onto_the_visible_rect() {
        let visible = DeviceRect::new(40.0, 40.0, 20.0, 20.0);
        let full = image_sprite_rect(visible, [0.0, 0.0, 2.0, 2.0], 2, 2);
        assert_eq!(full, DeviceRect::new(30.0, 30.0, 40.0, 40.0));
        // Texels 1..3 of a 4-wide image: 10 px each, sprite starts two texels left.
        let partial = image_sprite_rect(visible, [1.0, 0.0, 2.0, 1.0], 4, 1);
        assert_eq!(partial, DeviceRect::new(20.0, 20.0, 60.0, 60.0));
    }

    fn run(family: &str) -> TextRun {
        TextRun {
            x: 0.0,
            y: 0.0,
            text: "x".into(),
            color: Color::rgb(0, 0, 0),
            size: 12.0,
            family: family.into(),
            align: TextAlign::Left,
            weight: 400,
            italic: false,
            angle: 0.0,
        }
    }

    fn plain_quad(color: Color) -> SceneOp {
        SceneOp::Quad {
            rect: DeviceRect::new(0.0, 0.0, 4.0, 4.0),
            fill: Paint::Solid(color),
            corner_radii: [0.0; 4],
            border_width: 0.0,
            border_color: Color::rgba(0, 0, 0, 0),
        }
    }

    const OPAQUE: Color = Color::rgb(0x26, 0xa6, 0x9a);

    #[test]
    fn rotated_label_sprite_leaves_ink_room_without_moving_the_run() {
        let bounds = rotated_text_sprite_bounds(23.5, 36.0, 42.0, 15.0, 12.0);
        assert_eq!(f32::from(bounds.origin.x), 11.5);
        assert_eq!(f32::from(bounds.origin.y), 24.0);
        assert_eq!(f32::from(bounds.size.width), 66.0);
        assert_eq!(f32::from(bounds.size.height), 39.0);
        // The SVG text starts at (pad, pad + ascent), retaining the original ink anchor.
        assert_eq!(f32::from(bounds.origin.x) + 12.0, 23.5);
        assert_eq!(f32::from(bounds.origin.y) + 12.0, 36.0);
    }

    #[test]
    fn the_batch_path_has_one_closed_rect_contour_per_member_quad() {
        let ops = vec![plain_quad(OPAQUE); 5];
        let t = Transform::new(AerisViewport::new(0.0, 0.0, 100.0, 100.0), 1.0);
        let path = build_quad_group_path(&ops, &[0, 2, 4], t).expect("a path");
        // Each closed rect contour is 4 straight edges, so built `Path` holds 4 `PathCurve`s
        // per member quad: 3 members x 4 edges.
        assert_eq!(format!("{path:?}").matches("PathCurve").count(), 12);
    }

    #[test]
    fn the_batch_path_uses_non_zero_fill_so_overlapping_members_never_punch_a_hole() {
        // Two opaque same-paint quads that overlap (adjacent grid lines crossing, abutting
        // candle bodies) must still cover their union solidly. Even-odd would cancel the
        // overlap region to a hole; non-zero does not, because every rect contour here winds
        // the same direction.
        let overlapping = SceneOp::Quad {
            rect: DeviceRect::new(1.0, 1.0, 4.0, 4.0),
            fill: Paint::Solid(OPAQUE),
            corner_radii: [0.0; 4],
            border_width: 0.0,
            border_color: Color::rgba(0, 0, 0, 0),
        };
        let ops = vec![plain_quad(OPAQUE), overlapping];
        let t = Transform::new(AerisViewport::new(0.0, 0.0, 100.0, 100.0), 1.0);
        let path = build_quad_group_path(&ops, &[0, 1], t).expect("a path");
        assert!(
            !format!("{path:?}").contains("even_odd: true"),
            "the batch path must not use even-odd fill"
        );
    }

    #[test]
    fn font_family_list_splits_into_family_plus_fallbacks() {
        let f = to_font(&run("sans-serif, \"Helvetica Neue\", monospace"));
        assert_eq!(f.family.as_ref(), "sans-serif");
        assert!(f.fallbacks.is_some());
    }

    #[test]
    fn a_single_family_has_no_fallbacks() {
        let f = to_font(&run("sans-serif"));
        assert_eq!(f.family.as_ref(), "sans-serif");
        assert!(f.fallbacks.is_none());
    }

    #[test]
    fn css_system_ui_resolves_to_the_gpui_system_font() {
        let f = to_font(&run("system-ui, sans-serif"));
        assert_eq!(f.family.as_ref(), ".SystemUIFont");
    }

    #[test]
    fn an_empty_family_falls_back_to_the_system_ui_font() {
        let f = to_font(&run("  "));
        assert_eq!(f.family.as_ref(), ".SystemUIFont");
    }

    #[test]
    fn weight_and_style_map_onto_gpui() {
        let mut r = run("sans-serif");
        r.weight = 700;
        r.italic = true;
        let f = to_font(&r);
        assert_eq!(f.weight, FontWeight(700.0));
        assert_eq!(f.style, FontStyle::Italic);
    }

    #[test]
    fn rgba_survives_the_hsla_round_trip_for_every_chart_palette_color() {
        // The engine's palette plus the greys and alphas the chart actually paints.
        let palette = [
            Color::rgb(0x26, 0xa6, 0x9a),
            Color::rgb(0xef, 0x53, 0x50),
            Color::rgb(0xd6, 0xdc, 0xde),
            Color::rgb(0x21, 0x96, 0xf3),
            Color::rgb(0x33, 0xd7, 0x78),
            Color::rgba(0x2e, 0xdc, 0x87, 102),
            Color::rgba(0x28, 0xdd, 0x64, 0),
            Color::rgba(0x26, 0xa6, 0x9a, 0x80),
            Color::rgb(0x13, 0x17, 0x22),
            Color::rgb(0x95, 0x98, 0xa1),
            Color::rgb(0x00, 0x00, 0x00),
            Color::rgb(0xff, 0xff, 0xff),
        ];
        for c in palette {
            let back = Rgba::from(to_hsla(c));
            let q = |v: f32| (v * 255.0).round() as u8;
            assert_eq!(
                (q(back.r), q(back.g), q(back.b), q(back.a)),
                (c.r(), c.g(), c.b(), c.a()),
                "{c:?} did not survive the Hsla round trip"
            );
        }
    }

    #[test]
    fn rgba_hsla_round_trip_is_exact_across_the_grey_ramp_and_hue_wheel() {
        for v in 0..=255u8 {
            let grey = Color::rgb(v, v, v);
            let back = Rgba::from(to_hsla(grey));
            assert_eq!((back.r * 255.0).round() as u8, v, "grey {v}");
        }
        for step in 0..64u8 {
            let c = Color::rgb(step.wrapping_mul(4), 255 - step * 4, 128);
            let back = Rgba::from(to_hsla(c));
            let q = |x: f32| (x * 255.0).round() as u8;
            assert_eq!((q(back.r), q(back.g), q(back.b)), (c.r(), c.g(), c.b()));
        }
    }

    #[test]
    fn solid_and_gradient_paints_map_to_the_right_background_kinds() {
        let solid = to_background(Paint::Solid(Color::rgb(1, 2, 3)));
        let grad = to_background(Paint::VGradient {
            top: Color::rgb(1, 2, 3),
            bottom: Color::rgb(4, 5, 6),
        });
        assert_ne!(
            format!("{solid:?}"),
            format!("{grad:?}"),
            "a gradient must not collapse to a solid"
        );
        assert!(format!("{solid:?}").starts_with("Solid"));
        assert!(format!("{grad:?}").starts_with("LinearGradient"));
        assert!(
            format!("{grad:?}").contains("180"),
            "the ramp must run top-to-bottom: {grad:?}"
        );
    }

    #[test]
    fn transform_maps_device_px_into_logical_px() {
        let t = Transform::new(AerisViewport::new(10.0, 20.0, 800.0, 600.0), 2.0);
        assert_eq!(f32::from(t.x(100.0)), 60.0);
        assert_eq!(f32::from(t.y(100.0)), 70.0);
        assert_eq!(f32::from(t.len(100.0)), 50.0);

        let b = t.bounds(DeviceRect::new(0.0, 0.0, 200.0, 100.0));
        assert_eq!(f32::from(b.origin.x), 10.0);
        assert_eq!(f32::from(b.size.width), 100.0);
    }

    #[test]
    fn transform_snaps_a_scrolled_origin_to_whole_device_pixels() {
        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            for offset in [0.0_f32, 10.3, 117.61, -42.45] {
                let t = Transform::new(AerisViewport::new(offset, offset, 800.0, 600.0), scale);
                for device in [0.0_f32, 1.0, 37.0] {
                    let x = f32::from(t.x(device)) * scale;
                    assert!(
                        (x - x.round()).abs() < 1e-3,
                        "scale {scale} offset {offset} device {device} lands at {x}"
                    );
                    assert!((f32::from(t.x(0.0)) - offset).abs() <= 0.5 / scale + 1e-4);
                }
            }
        }
    }

    #[test]
    fn matching_pop_finds_the_balanced_close_across_nesting() {
        let mut plan = ScenePlan::default();
        plan.ops
            .push(SceneOp::PushClip(DeviceRect::new(0.0, 0.0, 1.0, 1.0)));
        plan.ops
            .push(SceneOp::PushClip(DeviceRect::new(0.0, 0.0, 1.0, 1.0)));
        plan.ops.push(SceneOp::PopClip);
        plan.ops.push(SceneOp::PopClip);
        // The outer PushClip opened at 0, so its block starts at 1 and closes at index 3.
        assert_eq!(matching_pop(&plan, 1, plan.ops.len()), 3);
    }

    #[test]
    fn matching_pop_returns_end_for_an_unterminated_clip() {
        let mut plan = ScenePlan::default();
        plan.ops
            .push(SceneOp::PushClip(DeviceRect::new(0.0, 0.0, 1.0, 1.0)));
        assert_eq!(matching_pop(&plan, 1, plan.ops.len()), 1);
    }

    #[test]
    fn build_path_emits_a_closed_contour_for_a_fill_triangle() {
        let mut plan = ScenePlan::default();
        plan.path_commands.extend([
            PathCommand::MoveTo { x: 0.0, y: 0.0 },
            PathCommand::LineTo { x: 10.0, y: 0.0 },
            PathCommand::LineTo { x: 10.0, y: 10.0 },
            PathCommand::Close,
        ]);
        let t = Transform::new(AerisViewport::new(0.0, 0.0, 100.0, 100.0), 1.0);
        let path = build_path(&plan, 0, 4, &PathStyleSpec::Fill, t).expect("a triangle path");
        // 3 line edges: p0->p1, p1->p2, and the implicit close back to p0.
        assert_eq!(format!("{path:?}").matches("PathCurve").count(), 3);
    }

    #[test]
    fn build_path_rejects_an_empty_command_range() {
        let plan = ScenePlan::default();
        let t = Transform::new(AerisViewport::new(0.0, 0.0, 100.0, 100.0), 1.0);
        assert!(build_path(&plan, 0, 0, &PathStyleSpec::Fill, t).is_none());
    }

    #[test]
    fn build_path_builds_an_open_stroke_for_a_polyline() {
        let mut plan = ScenePlan::default();
        plan.path_commands.extend([
            PathCommand::MoveTo { x: 0.0, y: 0.0 },
            PathCommand::LineTo { x: 10.0, y: 0.0 },
            PathCommand::LineTo { x: 10.0, y: 10.0 },
        ]);
        let t = Transform::new(AerisViewport::new(0.0, 0.0, 100.0, 100.0), 1.0);
        let style = PathStyleSpec::stroke(2.0);
        let path = build_path(&plan, 0, 3, &style, t).expect("a stroked path");
        // A stroke's outline has its own geometry (not raw PathCurves == input edges), but it
        // must still build successfully and non-trivially.
        assert!(!format!("{path:?}").is_empty());
    }

    fn cached_line(ascent: f32) -> CachedShapedText {
        CachedShapedText {
            line: ShapedLine::default(),
            ascent,
            descent: 3.0,
        }
    }

    #[test]
    fn shaped_text_cache_avoids_reinvoking_the_shaper_on_a_hit() {
        let key = ShapedTextKey::for_run(&run("sans-serif"), px(12.0));
        let mut cache = ShapedTextCache::with_capacity(4);
        let first = cache.get_or_shape(key.clone(), || cached_line(9.0));
        let hit = cache.get_or_shape(key, || panic!("a cache hit must not shape again"));
        assert_eq!((first.ascent, hit.ascent), (9.0, 9.0));
        assert_eq!(cache.counters(), (1, 1));
    }

    #[test]
    fn shaped_text_cache_is_bounded_and_evicts_the_lru_entry() {
        let mut cache = ShapedTextCache::with_capacity(2);
        let mut a = run("sans-serif");
        a.text = "a".into();
        let mut b = run("sans-serif");
        b.text = "b".into();
        let mut c = run("sans-serif");
        c.text = "c".into();
        let (ka, kb, kc) = (
            ShapedTextKey::for_run(&a, px(12.0)),
            ShapedTextKey::for_run(&b, px(12.0)),
            ShapedTextKey::for_run(&c, px(12.0)),
        );
        cache.get_or_shape(ka.clone(), || cached_line(1.0));
        cache.get_or_shape(kb.clone(), || cached_line(2.0));
        cache.get_or_shape_run(&a, px(12.0), |_| panic!("a should hit via borrowed key"));
        cache.get_or_shape(kc.clone(), || cached_line(3.0));

        assert_eq!(cache.index.len(), 2);
        assert_eq!(cache.nodes.len(), 2);
        assert!(cache.index.contains_key(&ka as &dyn ShapedTextKeyLookup));
        assert!(cache.index.contains_key(&kc as &dyn ShapedTextKeyLookup));
        assert!(
            !cache.index.contains_key(&kb as &dyn ShapedTextKeyLookup),
            "b was least recently used"
        );
    }

    #[test]
    fn shaped_text_cache_holds_footprint_scale_runs_without_evicting() {
        let mut cache = ShapedTextCache::default();
        assert!(cache.capacity >= 4_096);
        let mut r = run("Manrope");
        for i in 0..2_048 {
            r.text = format!("{i}");
            cache.get_or_shape_run(&r, px(11.0), |_| cached_line(8.0));
        }
        assert_eq!(cache.counters(), (0, 2_048));
        cache.reset_counters();
        for i in 0..2_048 {
            r.text = format!("{i}");
            cache.get_or_shape_run(&r, px(11.0), |_| {
                panic!("footprint run {i} must stay cached")
            });
        }
        assert_eq!(cache.counters(), (2_048, 0));
    }

    #[test]
    fn resolved_font_cache_reuses_entries_and_bounds_capacity() {
        let mut fonts = ResolvedFontCache::with_capacity(2);
        let entry = |ascent: f32| ResolvedFontEntry {
            font: to_font(&run("Inter")),
            ascent,
            descent: -3.0,
        };
        let mut resolves = 0;
        let first = fonts.get_or_resolve("Inter", px(12.0), 400, false, || {
            resolves += 1;
            entry(10.0)
        });
        let hit = fonts.get_or_resolve("Inter", px(12.0), 400, false, || {
            panic!("matching (family, size, weight, italic) must hit")
        });
        assert_eq!(resolves, 1);
        assert_eq!((first.ascent, hit.ascent), (10.0, 10.0));

        // Different weight and size resolve separately and stay bounded.
        fonts.get_or_resolve("Inter", px(12.0), 700, false, || {
            resolves += 1;
            entry(11.0)
        });
        fonts.get_or_resolve("Inter", px(14.0), 400, false, || {
            resolves += 1;
            entry(12.0)
        });
        assert_eq!(resolves, 3);
        assert!(fonts.entries.len() <= 2);
    }

    #[test]
    fn shaped_text_key_reuses_layout_across_position_and_alignment_changes() {
        let a = run("sans-serif");
        let mut b = a.clone();
        b.x = 41.25;
        b.y = 99.75;
        b.align = TextAlign::Right;
        assert_eq!(
            ShapedTextKey::for_run(&a, px(12.0)),
            ShapedTextKey::for_run(&b, px(12.0))
        );

        b.color = Color::rgb(1, 2, 3);
        assert_ne!(
            ShapedTextKey::for_run(&a, px(12.0)),
            ShapedTextKey::for_run(&b, px(12.0)),
            "the shaped line owns its decoration colour"
        );
    }
}
