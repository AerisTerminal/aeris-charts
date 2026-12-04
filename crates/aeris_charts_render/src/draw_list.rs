//! Draw-list IR consumed by rendering backends.
//!
//! Two coordinate flavors, based on the media-space/device-space distinction shared by every
//! executor:
//! - integer **bitmap** rects (`Rect`, `RectFrame`, `HLine`, `VLine`) — crisp, no AA;
//! - float bitmap-space geometry (`Polyline`, `AreaFill`, `RoundRect`, `Circle`, `Text`) — AA'd.

use std::sync::Arc;

use crate::color::Color;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineStyle {
    Solid,
    Dotted,
    Dashed,
}

impl LineStyle {
    /// Dash pattern in bitmap px for a given line width:
    /// `Dotted` is the SPARSE pattern and `Dashed` the LARGE one — the reference's normal
    /// dotted `[w, w]` and dashed `[2w, 2w]` patterns do not exist in this engine (dots too
    /// close / dashes too short), and neither do its `LargeDashed`/`SparseDotted` variants.
    pub fn dash_pattern(&self, line_width: f32) -> Vec<f32> {
        let w = line_width;
        match self {
            LineStyle::Solid => vec![],
            LineStyle::Dotted => vec![w, 4.0 * w],
            LineStyle::Dashed => vec![6.0 * w, 6.0 * w],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LineType {
    Simple,
    WithSteps,
    StepBefore,
    StepMiddle,
    Curved,
    Monotone,
    Natural,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gradient {
    pub top: Color,
    pub bottom: Color,
}

/// Horizontal alignment of a [`Prim::Text`] run around its anchor x.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

impl TextAlign {
    /// The Canvas `textAlign` keyword both browser backends set before drawing/measuring.
    pub fn canvas_keyword(&self) -> &'static str {
        match self {
            TextAlign::Left => "left",
            TextAlign::Center => "center",
            TextAlign::Right => "right",
        }
    }
}

/// CSS font shorthand for a text run: `"[{italic} ]{weight} {size}px {family}"` with `weight`
/// the numeric CSS font weight (100–900; 400 normal, 700 bold). `size` is in the IR's bitmap
/// px; `family` is the resolved family list (the layout `fontFamily` default is folded in by
/// the decoder). One string shared by the Canvas2D executor's `fillText` and the WebGPU host
/// rasterizer, so both draw the same glyphs.
pub fn text_font_spec(size: f32, family: &str, weight: u16, italic: bool) -> String {
    format!(
        "{}{} {}px {}",
        if italic { "italic " } else { "" },
        weight,
        size,
        family
    )
}

/// Immutable straight-alpha RGBA8 pixels shared by retained frames and every executor.
///
/// `key` is chart-local and immutable for the lifetime of the pixels. Backends use it to retain
/// decoded/uploaded image resources without hashing or copying the payload every frame.
#[derive(Clone, Debug)]
pub struct RasterImage {
    pub key: u64,
    pub width: u32,
    pub height: u32,
    pub pixels: Arc<[u8]>,
}

/// Snap each image destination edge to a device pixel, rounding exact half pixels toward zero.
/// GPUI applies this rule to polychrome sprites; all other executors use it before drawing.
pub fn snap_image_rect([x, y, width, height]: [f32; 4]) -> Option<[f32; 4]> {
    let right = x + width;
    let bottom = y + height;
    if width <= 0.0 || height <= 0.0 || ![x, y, right, bottom].iter().all(|value| value.is_finite())
    {
        return None;
    }
    let round = |value: f32| (value.abs() - 0.5).ceil().copysign(value);
    let (left, top, right, bottom) = (round(x), round(y), round(right), round(bottom));
    (right > left && bottom > top).then_some([left, top, right - left, bottom - top])
}

/// Image alpha is one rounded byte on every executor, including float-alpha backends.
/// Non-finite input has no meaningful coverage and is treated as transparent.
#[inline]
pub fn quantize_image_opacity(opacity: f32) -> f32 {
    if !opacity.is_finite() {
        return 0.0;
    }
    (opacity.clamp(0.0, 1.0) * 255.0).round() / 255.0
}

/// Convert straight RGBA8 to premultiplied RGBA8 before bilinear filtering.
pub fn premultiply_rgba8(pixels: &mut [u8]) {
    debug_assert_eq!(pixels.len() % 4, 0);
    for rgba in pixels.as_chunks_mut::<4>().0 {
        let alpha = u16::from(rgba[3]);
        for channel in &mut rgba[..3] {
            *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
        }
    }
}

impl PartialEq for RasterImage {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key && self.width == other.width && self.height == other.height
    }
}

/// See [`RasterImage::contains_source`].
pub const SOURCE_EDGE_SLACK: f32 = 1.0 / 1024.0;

impl RasterImage {
    /// The whole image as a [`Prim::Image`] source rectangle.
    pub fn full_source(&self) -> [f32; 4] {
        [0.0, 0.0, self.width as f32, self.height as f32]
    }

    /// A source rectangle is drawable when it is finite, non-empty, and inside the image.
    /// Its far edges may overshoot by [`SOURCE_EDGE_SLACK`] texels, the rounding of
    /// fractional texel positions computed in `f64` and stored as `f32`.
    pub fn contains_source(&self, [x, y, width, height]: [f32; 4]) -> bool {
        [x, y, width, height].iter().all(|value| value.is_finite())
            && width > 0.0
            && height > 0.0
            && x >= 0.0
            && y >= 0.0
            && x + width <= self.width as f32 + SOURCE_EDGE_SLACK
            && y + height <= self.height as f32 + SOURCE_EDGE_SLACK
    }
}

/// How an executor reconstructs image texels between destination pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ImageSampling {
    /// Bilinear filtering over premultiplied texels, for icons and photographic content.
    #[default]
    Linear,
    /// Each destination pixel shows the one texel under its center, so data cells such as
    /// depth-heatmap buckets keep hard rectangular edges at any magnification.
    Nearest,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Prim {
    /// Integer bitmap-space filled rect (Canvas2D `fillRect` semantics).
    Rect { rect: IRect, color: Color },
    /// Integer bitmap-space rect with a top-to-bottom gradient over its own bounds.
    GradientRect { rect: IRect, gradient: Gradient },
    /// Hollow frame filled inside `rect` (Canvas2D `fillRectInnerBorder` semantics).
    RectFrame {
        rect: IRect,
        border: i32,
        color: Color,
    },
    /// Full-length 1px-class horizontal line at integer y (with half-pixel handling in backend).
    HLine {
        y: i32,
        x0: i32,
        x1: i32,
        width: i32,
        style: LineStyle,
        color: Color,
    },
    VLine {
        x: i32,
        y0: i32,
        y1: i32,
        width: i32,
        style: LineStyle,
        color: Color,
    },
    /// Anti-aliased polyline over `points[range]`, round joins / butt caps. A non-finite or
    /// non-positive width emits nothing on every executor.
    Polyline {
        first_point: u32,
        point_count: u32,
        width: f32,
        style: LineStyle,
        line_type: LineType,
        color: Color,
    },
    /// Fill between polyline and a horizontal base with a vertical gradient.
    /// `line_type` matches the companion `Polyline` so stepped/curved areas trace the same edge.
    AreaFill {
        first_point: u32,
        point_count: u32,
        base_y: f32,
        line_type: LineType,
        gradient: Gradient,
    },
    /// Solid fill between two polylines over the same x sequence (Bollinger-style band
    /// fills). Both ranges index the shared point pool and hold `point_count` entries; the
    /// path closes upper-forward + lower-backward. `line_type` expands both boundaries at one
    /// coupled sample sequence so the fill stays aligned with its companion strokes.
    BandFill {
        upper_first: u32,
        lower_first: u32,
        point_count: u32,
        line_type: LineType,
        fill: Color,
    },
    /// The same coupled band geometry painted with a vertical gradient over its exact bounds.
    BandGradientFill {
        upper_first: u32,
        lower_first: u32,
        point_count: u32,
        line_type: LineType,
        gradient: Gradient,
    },
    RoundRect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        /// left-top, right-top, right-bottom, left-bottom
        radii: [f32; 4],
        fill: Color,
        border_width: f32,
        border_color: Color,
    },
    /// Rounded fill with a top-to-bottom gradient over the full outer rectangle.
    GradientRoundRect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radii: [f32; 4],
        gradient: Gradient,
    },
    /// Filled disc with an optional centered stroke. A non-finite or non-positive radius emits
    /// nothing, including its stroke, on every executor.
    Circle {
        cx: f32,
        cy: f32,
        radius: f32,
        fill: Color,
        stroke_width: f32,
        stroke: Color,
    },
    /// Filled full circle or circular sector wedge with an optional arc/circumference stroke.
    /// When `sweep_angle_rad >= TAU - 1e-4`, paints a closed circle + full stroke; otherwise paints
    /// a closed pie wedge from `start_angle_rad` to `start_angle_rad + sweep_angle_rad` when filled
    /// and an arc stroke along that span when stroked.
    CircleSector {
        cx: f32,
        cy: f32,
        radius: f32,
        start_angle_rad: f32,
        sweep_angle_rad: f32,
        fill: Color,
        stroke_width: f32,
        stroke: Color,
    },
    /// Filled triangle in bitmap space (markers/arrows and other small annotations).
    Triangle {
        a: [f32; 2],
        b: [f32; 2],
        c: [f32; 2],
        color: Color,
    },
    /// One fill operation over a nonoverlapping triangle mesh in `points[range]`.
    /// `point_count` is a multiple of three. Executors must blend the mesh as one shape so
    /// internal triangle edges do not double-apply translucent alpha.
    MeshFill {
        first_point: u32,
        point_count: u32,
        color: Color,
    },
    /// Triangles in `points[range]` painted in order, triangle `i` filled with `colors[i]`;
    /// `point_count` is three times `colors.len()`. Each maximal run of consecutive triangles
    /// with one color ([`color_mesh_runs`]) is one fill with [`Prim::MeshFill`] semantics, and
    /// runs composite source-over in order. Frame builders paint depth-sorted 3D geometry with
    /// it, so every executor draws the same picture without a depth buffer.
    ColorMesh {
        first_point: u32,
        point_count: u32,
        colors: Arc<[Color]>,
    },
    /// Vertical gradient over `rect` (bitmap px) — the reference `layout.background`
    /// `VerticalGradient` painted per pane (pane-widget.ts `_drawBackground` spans the pane's
    /// own bitmap, so a stacked pane each gets the full top→bottom ramp).
    Background { rect: [f32; 4], gradient: Gradient },
    /// A run of text anchored at (x, y) bitmap px: x is the aligned edge (`align`), y the
    /// vertical center (Canvas `textBaseline: "middle"`, the axis-label convention). `size` is
    /// bitmap px and `family` fully resolved (layout defaults folded in by the decoder), so
    /// [`text_font_spec`] yields the exact font string both browser backends rasterize with.
    Text {
        x: f32,
        y: f32,
        text: String,
        color: Color,
        size: f32,
        family: String,
        align: TextAlign,
        /// Numeric CSS font weight (100–900; 400 normal, 700 bold).
        weight: u16,
        italic: bool,
    },
    /// A text run rotated clockwise around its aligned `(x, y)` anchor. Used by geometry whose
    /// label follows a segment; keeping the angle in the ordered frame makes every executor obey
    /// the same placement instead of reconstructing drawing semantics in a backend.
    RotatedText {
        x: f32,
        y: f32,
        text: String,
        color: Color,
        size: f32,
        family: String,
        align: TextAlign,
        weight: u16,
        italic: bool,
        angle: f32,
    },
    /// The `source` texel rectangle (x, y, w, h in image pixels, possibly fractional) of a
    /// straight-alpha RGBA8 image scaled into `rect` in bitmap pixels. Executors snap each
    /// destination edge to a device pixel with [`snap_image_rect`], map the source onto the
    /// snapped rectangle, and sample with `sampling`; a source outside the image
    /// ([`RasterImage::contains_source`]) draws nothing. Under `Linear`, texels just outside a
    /// partial source may blend into its edge pixels, so frame builders that draw sub-images
    /// side by side use `Nearest`. Every executor first applies [`quantize_image_opacity`],
    /// skips images with zero quantized opacity, then multiplies source alpha before
    /// source-over blending. Resource decoding belongs to the host boundary; placement remains
    /// in the shared frame.
    Image {
        image: RasterImage,
        source: [f32; 4],
        rect: [f32; 4],
        opacity: f32,
        sampling: ImageSampling,
    },
    /// Push a bitmap-space rectangular clip region balanced by [`Prim::PopClip`].
    PushClip { rect: IRect },
    /// Restore the clip region saved by the matching [`Prim::PushClip`].
    PopClip,
}

/// Geometry admission rule shared by Canvas2D, WebGPU, GPUI, and native CPU execution.
#[inline]
pub fn positive_finite_extent(value: f32) -> bool {
    value.is_finite() && value > 0.0
}

/// The drawable triangles of a [`Prim::ColorMesh`] as `(points, color)` runs in paint order:
/// each run is a maximal sequence of consecutive triangles sharing one color. A mesh whose range
/// is out of bounds, whose point and color counts disagree, or that holds a non-finite point
/// draws nothing, like [`Prim::MeshFill`].
pub fn color_mesh_runs<'a>(
    points: &'a [[f32; 2]],
    first_point: u32,
    point_count: u32,
    colors: &'a [Color],
) -> impl Iterator<Item = (&'a [[f32; 2]], Color)> + 'a {
    let first = first_point as usize;
    let mesh = first
        .checked_add(point_count as usize)
        .and_then(|end| points.get(first..end))
        .filter(|mesh| {
            mesh.len() == colors.len() * 3 && mesh.iter().flatten().all(|value| value.is_finite())
        })
        .unwrap_or_default();
    let colors = if mesh.is_empty() { &[][..] } else { colors };
    let mut start = 0;
    std::iter::from_fn(move || {
        let color = *colors.get(start)?;
        let end = colors[start..]
            .iter()
            .position(|next| *next != color)
            .map_or(colors.len(), |offset| start + offset);
        let run = &mesh[start * 3..end * 3];
        start = end;
        Some((run, color))
    })
}

#[cfg(test)]
mod tests {
    use super::{
        Color, LineStyle, color_mesh_runs, premultiply_rgba8, quantize_image_opacity,
        snap_image_rect,
    };

    #[test]
    fn color_mesh_runs_split_on_color_changes_and_reject_bad_ranges() {
        let points: Vec<[f32; 2]> = (0..12).map(|index| [index as f32, 0.0]).collect();
        let (red, blue) = (Color::rgb(255, 0, 0), Color::rgb(0, 0, 255));
        let colors = [red, red, blue, red];
        let runs: Vec<_> = color_mesh_runs(&points, 0, 12, &colors)
            .map(|(run, color)| (run.len(), run[0][0], color))
            .collect();
        assert_eq!(runs, [(6, 0.0, red), (3, 6.0, blue), (3, 9.0, red)]);
        assert_eq!(color_mesh_runs(&points, 3, 9, &colors[..3]).count(), 2);
        assert_eq!(color_mesh_runs(&points, 0, 9, &colors).count(), 0);
        assert_eq!(color_mesh_runs(&points, 6, 12, &colors).count(), 0);
        let mut bad = points.clone();
        bad[4][1] = f32::NAN;
        assert_eq!(color_mesh_runs(&bad, 0, 12, &colors).count(), 0);
    }

    #[test]
    fn dotted_lines_use_sparse_dot_and_gap_pattern() {
        assert_eq!(LineStyle::Dotted.dash_pattern(1.0), vec![1.0, 4.0]);
        assert_eq!(LineStyle::Dotted.dash_pattern(2.0), vec![2.0, 8.0]);
        assert_eq!(LineStyle::Dashed.dash_pattern(1.0), vec![6.0, 6.0]);
        assert!(LineStyle::Solid.dash_pattern(1.0).is_empty());
    }

    #[test]
    fn image_opacity_uses_one_rounded_byte_for_every_executor() {
        assert_eq!(quantize_image_opacity(0.72), 184.0 / 255.0);
        for (input, expected) in [
            (0.0, 0.0),
            (1.0, 1.0),
            (-0.5, 0.0),
            (1.5, 1.0),
            (0.001, 0.0),
            (1.0 / 255.0, 1.0 / 255.0),
        ] {
            assert_eq!(quantize_image_opacity(input), expected, "{input}");
        }
        assert_eq!(quantize_image_opacity(f32::NAN), 0.0);
        assert_eq!(quantize_image_opacity(f32::INFINITY), 0.0);
    }

    #[test]
    fn image_rect_rounds_each_edge_with_gpui_half_toward_zero_rule() {
        assert_eq!(
            snap_image_rect([10.25, 20.75, 9.5, 9.5]),
            Some([10.0, 21.0, 10.0, 9.0])
        );
        assert_eq!(
            snap_image_rect([-0.5, -1.5, 20.0, 20.0]),
            Some([-0.0, -1.0, 19.0, 19.0])
        );
        assert_eq!(snap_image_rect([0.0, 0.0, 0.4, 20.0]), None);
    }

    #[test]
    fn image_premultiplication_preserves_opaque_and_scales_translucent_channels() {
        let mut pixels = [255, 128, 0, 128, 20, 40, 60, 255];
        premultiply_rgba8(&mut pixels);
        assert_eq!(pixels, [128, 64, 0, 128, 20, 40, 60, 255]);
    }
}

/// One pane's frame output: `main` is redrawn on Light/Full invalidation; `top`
/// (crosshair + top primitives) is redrawn on every Cursor invalidation.
#[derive(Clone, Debug, Default)]
pub struct PaneLayers {
    pub main: Vec<Prim>,
    pub top: Vec<Prim>,
    /// Shared point pool referenced by Polyline/AreaFill ranges.
    pub points: Vec<[f32; 2]>,
}

#[derive(Clone, Debug, Default)]
pub struct DrawList {
    pub panes: Vec<PaneLayers>,
    pub time_axis: PaneLayers,
    pub left_price_axes: Vec<PaneLayers>,
    pub right_price_axes: Vec<PaneLayers>,
}
