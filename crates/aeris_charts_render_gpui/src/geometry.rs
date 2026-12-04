//! Quad and contour conversion for the GPUI executor.
//!
//! Every helper here reuses Aeris's own pixel math rather than recomputing it:
//! - the integer-rect subset copies the exact expansion the wgpu quad executor and the Canvas2D
//!   executor already agree on (`fillRectInnerBorder`, half-width line centering, dash phase);
//! - the contour subset reuses `aeris_charts_render::line`'s shared curve expansion and emits the
//!   resulting points as [`crate::scene::PathCommand`] runs for `gpui::PathBuilder` to build and
//!   stroke/fill natively. GPUI's own analytic path rasterizer (`path_winding.rs`) supplies
//!   anti-aliasing; this module no longer hand-rolls coverage geometry.
//!
//! Uses Aeris's coordinate, bar-width, and snapping calculations.

use aeris_charts_render::color::Color;
use aeris_charts_render::draw_list::{IRect, LineStyle, LineType};
pub(crate) use aeris_charts_render::line::round_rect_polygon;
use aeris_charts_render::line::{LinePoint, RoundRectBorder, expand_line_into};

use crate::scene::{DeviceRect, Paint, PathCommand};

/// An integer rect as a device rect, or `None` when degenerate.
///
/// Matches `fill_irect` in the Canvas2D executor and `push_rect` in the wgpu quad executor: a
/// non-positive width or height paints nothing (it is *not* clamped to 1 px).
pub(crate) fn irect(rect: IRect) -> Option<DeviceRect> {
    if rect.w <= 0 || rect.h <= 0 {
        return None;
    }
    Some(DeviceRect::new(
        rect.x as f32,
        rect.y as f32,
        rect.w as f32,
        rect.h as f32,
    ))
}

/// The four edge rects of a `RectFrame`, in the same order both existing executors emit them
/// (top, bottom, left, right) — a port of the reference `fillRectInnerBorder`.
pub(crate) fn rect_frame_edges(rect: IRect, border: i32) -> [IRect; 4] {
    let IRect { x, y, w, h } = rect;
    [
        IRect {
            x: x + border,
            y,
            w: w - border * 2,
            h: border,
        },
        IRect {
            x: x + border,
            y: y + h - border,
            w: w - border * 2,
            h: border,
        },
        IRect { x, y, w: border, h },
        IRect {
            x: x + w - border,
            y,
            w: border,
            h,
        },
    ]
}

/// Emit the filled dash spans of `[from, to)` for `style` at `width`.
///
/// Byte-for-byte the same routine as the wgpu and Canvas2D executors, including the `round()` on
/// each span edge and the phase starting at the path start — so dashed grid lines, price lines and
/// crosshairs land on identical pixels in all three backends.
pub(crate) fn dash_spans(
    style: LineStyle,
    width: i32,
    from: i32,
    to: i32,
    mut emit: impl FnMut(i32, i32),
) {
    let pattern = style.dash_pattern(width as f32);
    if pattern.is_empty() {
        emit(from, to);
        return;
    }
    let mut pos = from as f32;
    let mut i = 0usize;
    let mut on = true;
    while pos < to as f32 {
        let seg = pattern[i % pattern.len()];
        if on {
            let a = pos.round() as i32;
            let b = ((pos + seg).min(to as f32)).round() as i32;
            if b > a {
                emit(a, b);
            }
        }
        pos += seg;
        i += 1;
        on = !on;
    }
}

/// The top edge of a horizontal line of `width` centered on integer `y` — and, transposed, the
/// left edge of a vertical line. `y - width / 2` with integer division, exactly as both existing
/// executors compute it (the half-pixel translate in the reference's `strokeInPixel` makes odd
/// widths symmetric around `y`).
pub(crate) fn line_span_start(center: i32, width: i32) -> i32 {
    center - width / 2
}

/// Append an open contour (`MoveTo` then `LineTo` per remaining point, no `Close`) — the shape a
/// stroked polyline is built from. Returns a zero-length range for fewer than two points.
fn push_open_contour(
    pool: &mut Vec<PathCommand>,
    points: impl IntoIterator<Item = [f32; 2]>,
) -> (u32, u32) {
    let first = pool.len() as u32;
    let mut iter = points.into_iter();
    let Some([x, y]) = iter.next() else {
        return (first, 0);
    };
    pool.push(PathCommand::MoveTo { x, y });
    let mut n = 1u32;
    for [x, y] in iter {
        pool.push(PathCommand::LineTo { x, y });
        n += 1;
    }
    if n < 2 {
        pool.truncate(first as usize);
        return (first, 0);
    }
    (first, pool.len() as u32 - first)
}

/// Append a closed contour (`MoveTo`, `LineTo` per remaining point, `Close`). Returns a
/// zero-length range for fewer than two points — callers that need a minimum vertex count (a
/// triangle, a polygon) check their own threshold first.
fn push_closed_contour(
    pool: &mut Vec<PathCommand>,
    points: impl IntoIterator<Item = [f32; 2]>,
) -> (u32, u32) {
    let (first, count) = push_open_contour(pool, points);
    if count == 0 {
        return (first, 0);
    }
    pool.push(PathCommand::Close);
    (first, pool.len() as u32 - first)
}

/// Append a full circle as two semicircular arcs sharing one `sweep` direction, which traces a
/// continuous loop rather than retracing the first half. `gpui::PathBuilder` has no single-call
/// "circle" primitive; this is the standard two-arc construction.
fn push_circle_contour(pool: &mut Vec<PathCommand>, cx: f32, cy: f32, radius: f32) {
    pool.push(PathCommand::MoveTo {
        x: cx + radius,
        y: cy,
    });
    pool.push(PathCommand::ArcTo {
        radius_x: radius,
        radius_y: radius,
        x_rotation: 0.0,
        large_arc: false,
        sweep: true,
        x: cx - radius,
        y: cy,
    });
    pool.push(PathCommand::ArcTo {
        radius_x: radius,
        radius_y: radius,
        x_rotation: 0.0,
        large_arc: false,
        sweep: true,
        x: cx + radius,
        y: cy,
    });
    pool.push(PathCommand::Close);
}

/// Reusable tessellation buffers, owned by the renderer and cleared (never freed) per prim.
///
/// Tessellation writes into caller-provided `Vec`s. Allocating those fresh per prim made scene
/// construction allocation-bound: a single dense polyline grows a large expansion buffer from
/// empty every frame, and doubling reallocations copy its contents. Retaining these buffers avoids
/// that repeated allocation while keeping the produced geometry unchanged.
#[derive(Default)]
pub struct Scratch {
    /// The point window sliced out of the frame's shared pool.
    points: Vec<LinePoint>,
    /// Curve expansion of the window, reused across prims.
    expanded: Vec<LinePoint>,
    /// Coupled curve expansions for band boundaries.
    band_upper: Vec<LinePoint>,
    band_lower: Vec<LinePoint>,
}

impl Scratch {
    /// Approximate retained bytes, so a host can assert the scratch stays bounded across a replay.
    pub fn capacity_bytes(&self) -> usize {
        self.points.capacity() * std::mem::size_of::<LinePoint>()
            + self.expanded.capacity() * std::mem::size_of::<LinePoint>()
            + self.band_upper.capacity() * std::mem::size_of::<LinePoint>()
            + self.band_lower.capacity() * std::mem::size_of::<LinePoint>()
    }
}

/// Copy a `[first, first+count)` window of the shared pool into `out`, reusing its allocation.
fn slice_into(out: &mut Vec<LinePoint>, points: &[[f32; 2]], first: u32, count: u32) {
    out.clear();
    let a = first as usize;
    let b = a.saturating_add(count as usize);
    out.extend(points.get(a..b).unwrap_or(&[]).iter().map(|p| LinePoint {
        x: p[0] as f64,
        y: p[1] as f64,
    }));
}

/// Tessellate a polyline's centerline into an open contour in `pool`. The caller supplies the
/// stroke style (width, caps, joins, dashing); this only produces the point sequence GPUI strokes.
/// Returns a zero-length range for a run with fewer than two points, which the caller reports as a
/// dropped prim.
pub(crate) fn polyline_mesh(
    scratch: &mut Scratch,
    pool: &mut Vec<PathCommand>,
    points: &[[f32; 2]],
    first: u32,
    count: u32,
    line_type: LineType,
) -> (u32, u32) {
    let Scratch {
        points: window,
        expanded,
        ..
    } = scratch;
    slice_into(window, points, first, count);
    if window.len() < 2 {
        return (pool.len() as u32, 0);
    }
    // The pool already carries the DPR, so expansion adapts to device px directly.
    expand_line_into(window, line_type, 1.0, 1.0, expanded);
    push_open_contour(pool, expanded.iter().map(|p| [p.x as f32, p.y as f32]))
}

/// A vertical gradient rescaled onto `[y0, y1]`'s own bounds — the bounds-relative ramp GPUI's
/// single-`Background` `Path` needs in place of Aeris's per-vertex shading.
///
/// Aeris shades each point with `t = clamp((y - top) / span, 0, 1)` where
/// `span = max(bottom - top, 1.0)`. When the geometry is at least 1 px tall, `span` equals
/// `y1 - y0` and the shading is precisely a bounds-relative 0→1 ramp. When it is shorter, Aeris's
/// ramp is *wider* than the geometry, so the bottom stop is never reached; this compresses it by
/// substituting the color Aeris would actually have produced at `y1`. Both cases are exact, so no
/// fidelity is traded for the single-`Background` GPUI `Path`.
fn vertical_gradient(y0: f32, y1: f32, top: Color, bottom: Color) -> Paint {
    let height = (y1 - y0).max(0.0) as f64;
    let span = height.max(1.0);
    let end_t = (height / span).clamp(0.0, 1.0) as f32;
    Paint::VGradient {
        top,
        bottom: lerp_color(top, bottom, end_t),
    }
}

/// Tessellate an area fill into a closed contour in `pool` — the polyline's expanded points
/// followed by the base edge — and the bounds-relative gradient that reproduces
/// `build_area_fill`'s per-vertex shading exactly.
///
/// The contour is left to self-intersect wherever the polyline crosses `base_y`: GPUI always
/// fills a [`crate::scene::PathStyleSpec::Fill`] path with the even-odd rule, which turns a
/// self-crossing contour into exactly the Aeris's "N simple lobes" area fill without this module
/// tracing the lobes itself.
#[allow(clippy::too_many_arguments)] // the parameters are the prim's own fields
pub(crate) fn area_fill_mesh(
    scratch: &mut Scratch,
    pool: &mut Vec<PathCommand>,
    points: &[[f32; 2]],
    first: u32,
    count: u32,
    base_y: f32,
    line_type: LineType,
    top: Color,
    bottom: Color,
) -> ((u32, u32), Paint) {
    let Scratch {
        points: window,
        expanded,
        ..
    } = scratch;
    slice_into(window, points, first, count);
    if window.len() < 2 {
        return ((pool.len() as u32, 0), Paint::VGradient { top, bottom });
    }
    expand_line_into(window, line_type, 1.0, 1.0, expanded);
    let first_cmd = pool.len() as u32;
    let mut y0 = f32::INFINITY;
    let mut y1 = f32::NEG_INFINITY;
    for p in expanded.iter() {
        y0 = y0.min(p.y as f32);
        y1 = y1.max(p.y as f32);
    }
    y0 = y0.min(base_y);
    y1 = y1.max(base_y);
    let start = expanded[0];
    let end = expanded[expanded.len() - 1];
    pool.push(PathCommand::MoveTo {
        x: start.x as f32,
        y: start.y as f32,
    });
    for p in &expanded[1..] {
        pool.push(PathCommand::LineTo {
            x: p.x as f32,
            y: p.y as f32,
        });
    }
    pool.push(PathCommand::LineTo {
        x: end.x as f32,
        y: base_y,
    });
    pool.push(PathCommand::LineTo {
        x: start.x as f32,
        y: base_y,
    });
    pool.push(PathCommand::Close);
    let range = (first_cmd, pool.len() as u32 - first_cmd);
    (range, vertical_gradient(y0, y1, top, bottom))
}

/// Channel-wise linear interpolation, rounding the way `build_area_fill`'s f32 shading does once
/// the GPU quantizes it back to 8 bits.
pub(crate) fn lerp_color(a: Color, b: Color, t: f32) -> Color {
    if t >= 1.0 {
        return b;
    }
    if t <= 0.0 {
        return a;
    }
    let ch = |x: u8, y: u8| {
        (x as f32 + (y as f32 - x as f32) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color::rgba(
        ch(a.r(), b.r()),
        ch(a.g(), b.g()),
        ch(a.b(), b.b()),
        ch(a.a(), b.a()),
    )
}

/// A filled disc as one circular contour, exact at the nominal radius: GPUI's own path
/// rasterizer supplies the edge antialiasing.
pub(crate) fn disc_mesh(pool: &mut Vec<PathCommand>, cx: f32, cy: f32, radius: f32) -> (u32, u32) {
    let first = pool.len() as u32;
    push_circle_contour(pool, cx, cy, radius);
    (first, pool.len() as u32 - first)
}

/// A circle's centerline contour, stroked by the caller at `stroke_width` through
/// [`crate::scene::PathStyleSpec::Stroke`] — GPUI strokes the exact nominal radius itself rather
/// than this module tessellating an annulus.
pub(crate) fn ring_mesh(pool: &mut Vec<PathCommand>, cx: f32, cy: f32, radius: f32) -> (u32, u32) {
    if radius <= 0.0 {
        return (pool.len() as u32, 0);
    }
    let first = pool.len() as u32;
    push_circle_contour(pool, cx, cy, radius);
    (first, pool.len() as u32 - first)
}

fn sector_segments(radius: f32, sweep_rad: f32) -> usize {
    let arc_len = radius * sweep_rad.abs();
    ((arc_len * 0.65).ceil() as usize).clamp(8, 64)
}

/// Closed circular pie-wedge contour from `center` along `start_rad .. start_rad + sweep_rad`.
pub(crate) fn sector_wedge_mesh(
    pool: &mut Vec<PathCommand>,
    cx: f32,
    cy: f32,
    radius: f32,
    start_rad: f32,
    sweep_rad: f32,
) -> (u32, u32) {
    if radius <= 0.0 || sweep_rad <= 0.0 {
        return (pool.len() as u32, 0);
    }
    let segments = sector_segments(radius, sweep_rad);
    let first = pool.len() as u32;
    pool.push(PathCommand::MoveTo { x: cx, y: cy });
    for i in 0..=segments {
        let t = i as f32 / segments as f32;
        let angle = start_rad + sweep_rad * t;
        pool.push(PathCommand::LineTo {
            x: cx + radius * angle.cos(),
            y: cy + radius * angle.sin(),
        });
    }
    pool.push(PathCommand::Close);
    (first, pool.len() as u32 - first)
}

/// Open circular arc contour along `start_rad .. start_rad + sweep_rad`.
pub(crate) fn sector_arc_mesh(
    pool: &mut Vec<PathCommand>,
    cx: f32,
    cy: f32,
    radius: f32,
    start_rad: f32,
    sweep_rad: f32,
) -> (u32, u32) {
    if radius <= 0.0 || sweep_rad <= 0.0 {
        return (pool.len() as u32, 0);
    }
    let segments = sector_segments(radius, sweep_rad);
    let first = pool.len() as u32;
    for i in 0..=segments {
        let t = i as f32 / segments as f32;
        let angle = start_rad + sweep_rad * t;
        let x = cx + radius * angle.cos();
        let y = cy + radius * angle.sin();
        if i == 0 {
            pool.push(PathCommand::MoveTo { x, y });
        } else {
            pool.push(PathCommand::LineTo { x, y });
        }
    }
    (first, pool.len() as u32 - first)
}

/// A closed polygon contour. Matches `fill_polygon`'s old fan-triangulated shape pixel-for-pixel
/// (both fill the identical polygon area), without needing the fan at all: GPUI fills the
/// boundary directly.
pub(crate) fn fill_polygon(pool: &mut Vec<PathCommand>, poly: &[[f32; 2]]) -> (u32, u32) {
    if poly.len() < 3 {
        return (pool.len() as u32, 0);
    }
    push_closed_contour(pool, poly.iter().copied())
}

/// One closed contour per triangle of an arbitrary triangle-soup mesh (`MeshFill`/`ColorMesh`/a
/// polar sector's fan). Adjoining triangles share an edge of zero area, so filling each
/// independently under the even-odd rule reproduces their union exactly — no boundary tracing or
/// coverage fringe is needed the way the old triangle-mesh executor needed one.
pub(crate) fn mesh_fill_mesh(pool: &mut Vec<PathCommand>, mesh: &[[f32; 2]]) -> (u32, u32) {
    let first = pool.len() as u32;
    for triangle in mesh.as_chunks::<3>().0 {
        push_closed_contour(pool, triangle.iter().copied());
    }
    (first, pool.len() as u32 - first)
}

/// A round rect's border ring as its outer contour plus its inner contour in the same path: an
/// even-odd fill of the two punches the hole directly, replacing the old ring triangle mesh.
pub(crate) fn round_rect_ring_mesh(
    pool: &mut Vec<PathCommand>,
    geometry: &RoundRectBorder,
) -> (u32, u32) {
    let first = pool.len() as u32;
    push_closed_contour(pool, geometry.outer.iter().copied());
    if !geometry.inner.is_empty() {
        push_closed_contour(pool, geometry.inner.iter().copied());
    }
    (first, pool.len() as u32 - first)
}

/// A band fill between two polylines over the same x sequence as one closed contour: the upper
/// edge forward, then the lower edge in reverse, closed. Left to self-intersect at crossings —
/// the same even-odd lobe handling [`area_fill_mesh`] relies on — and the bounds-relative gradient
/// for [`crate::executor`]'s `BandGradientFill` arm.
#[allow(clippy::too_many_arguments)] // the parameters are the prim's own fields
pub(crate) fn band_fill_mesh_parts(
    scratch: &mut Scratch,
    pool: &mut Vec<PathCommand>,
    points: &[[f32; 2]],
    upper_first: u32,
    lower_first: u32,
    count: u32,
    line_type: LineType,
    top: Color,
    bottom: Color,
) -> ((u32, u32), Paint) {
    let at = |first: u32, i: u32| -> Option<[f32; 2]> {
        points.get(first as usize + i as usize).copied()
    };
    let fallback = Paint::VGradient { top, bottom };
    if count < 2 || at(upper_first, count - 1).is_none() || at(lower_first, count - 1).is_none() {
        return ((pool.len() as u32, 0), fallback);
    }
    scratch.points.clear();
    scratch.expanded.clear();
    for i in 0..count {
        let (Some(upper), Some(lower)) = (at(upper_first, i), at(lower_first, i)) else {
            break;
        };
        scratch.points.push(LinePoint {
            x: f64::from(upper[0]),
            y: f64::from(upper[1]),
        });
        scratch.expanded.push(LinePoint {
            x: f64::from(lower[0]),
            y: f64::from(lower[1]),
        });
    }
    aeris_charts_render::line::expand_band_into(
        &scratch.points,
        &scratch.expanded,
        line_type,
        1.0,
        1.0,
        &mut scratch.band_upper,
        &mut scratch.band_lower,
    );
    let n = scratch.band_upper.len().min(scratch.band_lower.len());
    if n < 2 {
        return ((pool.len() as u32, 0), fallback);
    }
    let mut y0 = f32::INFINITY;
    let mut y1 = f32::NEG_INFINITY;
    for p in scratch.band_upper[..n]
        .iter()
        .chain(&scratch.band_lower[..n])
    {
        y0 = y0.min(p.y as f32);
        y1 = y1.max(p.y as f32);
    }
    let first_cmd = pool.len() as u32;
    pool.push(PathCommand::MoveTo {
        x: scratch.band_upper[0].x as f32,
        y: scratch.band_upper[0].y as f32,
    });
    for p in &scratch.band_upper[1..n] {
        pool.push(PathCommand::LineTo {
            x: p.x as f32,
            y: p.y as f32,
        });
    }
    for p in scratch.band_lower[..n].iter().rev() {
        pool.push(PathCommand::LineTo {
            x: p.x as f32,
            y: p.y as f32,
        });
    }
    pool.push(PathCommand::Close);
    let range = (first_cmd, pool.len() as u32 - first_cmd);
    (range, vertical_gradient(y0, y1, top, bottom))
}

#[allow(clippy::too_many_arguments)] // the parameters are the prim's own fields
pub(crate) fn band_fill_mesh(
    scratch: &mut Scratch,
    pool: &mut Vec<PathCommand>,
    points: &[[f32; 2]],
    upper_first: u32,
    lower_first: u32,
    count: u32,
    line_type: LineType,
) -> (u32, u32) {
    // The solid-fill caller has no gradient of its own; feed a degenerate one through so the
    // shared contour builder runs unchanged and discard the paint it computes.
    let transparent = Color::rgba(0, 0, 0, 0);
    let (range, _) = band_fill_mesh_parts(
        scratch,
        pool,
        points,
        upper_first,
        lower_first,
        count,
        line_type,
        transparent,
        transparent,
    );
    range
}

#[cfg(test)]
mod tests {
    use super::*;

    fn points_of(pool: &[PathCommand], first: u32, count: u32) -> Vec<(f32, f32)> {
        pool[first as usize..(first + count) as usize]
            .iter()
            .filter_map(|cmd| match *cmd {
                PathCommand::MoveTo { x, y } | PathCommand::LineTo { x, y } => Some((x, y)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn fill_polygon_emits_a_closed_contour_in_vertex_order() {
        let mut pool = Vec::new();
        let (first, count) = fill_polygon(
            &mut pool,
            &[[10.0, 10.0], [30.0, 10.0], [30.0, 30.0], [10.0, 30.0]],
        );
        assert_eq!(
            points_of(&pool, first, count),
            vec![(10.0, 10.0), (30.0, 10.0), (30.0, 30.0), (10.0, 30.0)]
        );
        assert_eq!(pool[(first + count - 1) as usize], PathCommand::Close);
    }

    #[test]
    fn fill_polygon_rejects_fewer_than_three_points() {
        let mut pool = Vec::new();
        assert_eq!(fill_polygon(&mut pool, &[[0.0, 0.0], [1.0, 1.0]]), (0, 0));
        assert!(pool.is_empty());
    }

    #[test]
    fn mesh_fill_mesh_emits_one_closed_triangle_per_input_triangle() {
        let mesh = [
            [0.0, 0.0],
            [10.0, 0.0],
            [0.0, 10.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [0.0, 10.0],
        ];
        let mut pool = Vec::new();
        let (first, count) = mesh_fill_mesh(&mut pool, &mesh);
        assert_eq!(first, 0);
        // Each triangle: MoveTo + 2 LineTo + Close = 4 commands.
        assert_eq!(count, 8);
        let closes = pool[..count as usize]
            .iter()
            .filter(|c| matches!(c, PathCommand::Close))
            .count();
        assert_eq!(closes, 2, "one Close per triangle");
    }

    #[test]
    fn disc_mesh_traces_a_two_arc_circle_at_the_exact_radius() {
        let mut pool = Vec::new();
        let (first, count) = disc_mesh(&mut pool, 5.0, 5.0, 3.0);
        let cmds = &pool[first as usize..(first + count) as usize];
        assert_eq!(cmds.len(), 4);
        assert_eq!(cmds[0], PathCommand::MoveTo { x: 8.0, y: 5.0 });
        assert!(matches!(cmds[1], PathCommand::ArcTo { x: 2.0, y: 5.0, .. }));
        assert!(matches!(cmds[2], PathCommand::ArcTo { x: 8.0, y: 5.0, .. }));
        assert_eq!(cmds[3], PathCommand::Close);
    }

    #[test]
    fn ring_mesh_is_the_same_circle_contour_for_the_caller_to_stroke() {
        let mut fill_pool = Vec::new();
        disc_mesh(&mut fill_pool, 0.0, 0.0, 10.0);
        let mut ring_pool = Vec::new();
        ring_mesh(&mut ring_pool, 0.0, 0.0, 10.0);
        assert_eq!(fill_pool, ring_pool);
    }

    #[test]
    fn degenerate_ring_radius_emits_nothing() {
        let mut pool = Vec::new();
        assert_eq!(ring_mesh(&mut pool, 0.0, 0.0, 0.0), (0, 0));
        assert!(pool.is_empty());
    }

    #[test]
    fn round_rect_ring_mesh_emits_outer_then_inner_contour() {
        let geometry =
            aeris_charts_render::line::round_rect_border(0.0, 0.0, 20.0, 20.0, [0.0; 4], 2.0);
        let mut pool = Vec::new();
        let (first, count) = round_rect_ring_mesh(&mut pool, &geometry);
        let cmds = &pool[first as usize..(first + count) as usize];
        let closes = cmds
            .iter()
            .filter(|c| matches!(c, PathCommand::Close))
            .count();
        assert_eq!(closes, 2, "outer contour and inner contour each close once");
    }

    #[test]
    fn polyline_mesh_emits_an_open_contour_without_a_close() {
        let mut pool = Vec::new();
        let (first, count) = polyline_mesh(
            &mut Scratch::default(),
            &mut pool,
            &[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]],
            0,
            3,
            LineType::Simple,
        );
        let cmds = &pool[first as usize..(first + count) as usize];
        assert!(matches!(cmds[0], PathCommand::MoveTo { .. }));
        assert!(!cmds.iter().any(|c| matches!(c, PathCommand::Close)));
        assert_eq!(
            points_of(&pool, first, count),
            vec![(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)]
        );
    }

    #[test]
    fn a_polyline_window_out_of_range_yields_an_empty_contour() {
        let mut pool = Vec::new();
        let (_, count) = polyline_mesh(
            &mut Scratch::default(),
            &mut pool,
            &[[0.0f32, 0.0], [1.0, 1.0]],
            9,
            5,
            LineType::Simple,
        );
        assert_eq!(count, 0);
    }

    #[test]
    fn area_fill_closes_the_polyline_down_to_the_base() {
        let mut pool = Vec::new();
        let (_, paint) = area_fill_mesh(
            &mut Scratch::default(),
            &mut pool,
            &[[0.0, 0.0], [10.0, 10.0]],
            0,
            2,
            5.0,
            LineType::Simple,
            Color::rgb(1, 2, 3),
            Color::rgb(1, 2, 3),
        );
        assert_eq!(
            pool,
            vec![
                PathCommand::MoveTo { x: 0.0, y: 0.0 },
                PathCommand::LineTo { x: 10.0, y: 10.0 },
                PathCommand::LineTo { x: 10.0, y: 5.0 },
                PathCommand::LineTo { x: 0.0, y: 5.0 },
                PathCommand::Close,
            ]
        );
        assert_eq!(
            paint,
            Paint::VGradient {
                top: Color::rgb(1, 2, 3),
                bottom: Color::rgb(1, 2, 3)
            }
        );
    }

    #[test]
    fn area_gradient_is_a_plain_ramp_when_the_mesh_is_tall_enough() {
        let top = Color::rgba(0x2e, 0xdc, 0x87, 102);
        let bottom = Color::rgba(0x28, 0xdd, 0x64, 0);
        let mut pool = Vec::new();
        let (_, paint) = area_fill_mesh(
            &mut Scratch::default(),
            &mut pool,
            &[[0.0f32, 10.0], [20.0, 4.0]],
            0,
            2,
            40.0,
            LineType::Simple,
            top,
            bottom,
        );
        assert_eq!(paint, Paint::VGradient { top, bottom });
    }

    #[test]
    fn area_gradient_compresses_when_base_floors_its_span() {
        // A fill only 0.5 px tall: Aeris's `span` floors at 1.0, so its bottom stop is only half
        // reached. The equivalent bounds-relative ramp ends at the midpoint color.
        let top = Color::rgba(0, 0, 0, 0xff);
        let bottom = Color::rgba(0xff, 0xff, 0xff, 0xff);
        let mut pool = Vec::new();
        let (_, paint) = area_fill_mesh(
            &mut Scratch::default(),
            &mut pool,
            &[[0.0f32, 10.0], [20.0, 10.0]],
            0,
            2,
            10.5,
            LineType::Simple,
            top,
            bottom,
        );
        let Paint::VGradient { top: t, bottom: b } = paint else {
            panic!("expected a gradient, got {paint:?}");
        };
        assert_eq!(t, top);
        assert_eq!(b, Color::rgba(0x80, 0x80, 0x80, 0xff));
    }

    #[test]
    fn lerp_color_hits_both_endpoints_exactly() {
        let a = Color::rgba(0, 10, 20, 30);
        let b = Color::rgba(200, 210, 220, 230);
        assert_eq!(lerp_color(a, b, 0.0), a);
        assert_eq!(lerp_color(a, b, 1.0), b);
        assert_eq!(lerp_color(a, b, -5.0), a);
        assert_eq!(lerp_color(a, b, 5.0), b);
    }

    #[test]
    fn band_fill_closes_upper_forward_then_lower_in_reverse() {
        let mut pool = Vec::new();
        let pts = [[0.0f32, 0.0], [10.0, 0.0], [0.0, 5.0], [10.0, 5.0]];
        let (first, count) = band_fill_mesh(
            &mut Scratch::default(),
            &mut pool,
            &pts,
            0,
            2,
            2,
            LineType::Simple,
        );
        assert_eq!(
            points_of(&pool, first, count),
            vec![(0.0, 0.0), (10.0, 0.0), (10.0, 5.0), (0.0, 5.0)]
        );
        assert_eq!(pool[(first + count - 1) as usize], PathCommand::Close);
    }

    #[test]
    fn band_fill_needs_two_points_per_edge() {
        let mut pool = Vec::new();
        let one = [[0.0f32, 0.0]];
        assert_eq!(
            band_fill_mesh(
                &mut Scratch::default(),
                &mut pool,
                &one,
                0,
                0,
                1,
                LineType::Simple,
            )
            .1,
            0
        );
    }

    #[test]
    fn round_rect_radii_clamp_to_half_the_shorter_side() {
        let poly = round_rect_polygon(0.0, 0.0, 10.0, 4.0, [99.0, 99.0, 99.0, 99.0]);
        for p in &poly {
            assert!(p[0] >= -0.01 && p[0] <= 10.01, "x out of bounds: {p:?}");
            assert!(p[1] >= -0.01 && p[1] <= 4.01, "y out of bounds: {p:?}");
        }
    }

    #[test]
    fn degenerate_integer_rects_are_dropped() {
        assert_eq!(
            irect(IRect {
                x: 1,
                y: 2,
                w: 0,
                h: 5
            }),
            None
        );
        assert_eq!(
            irect(IRect {
                x: 1,
                y: 2,
                w: 5,
                h: -1
            }),
            None
        );
        assert_eq!(
            irect(IRect {
                x: 1,
                y: 2,
                w: 3,
                h: 4
            }),
            Some(DeviceRect::new(1.0, 2.0, 3.0, 4.0))
        );
    }

    #[test]
    fn rect_frame_edges_match_the_existing_executors() {
        // Same expectation as `canvas2d::tests::rect_frame_expands_to_four_edges`.
        let edges = rect_frame_edges(
            IRect {
                x: 10,
                y: 20,
                w: 8,
                h: 6,
            },
            1,
        );
        assert_eq!(
            edges[0],
            IRect {
                x: 11,
                y: 20,
                w: 6,
                h: 1
            }
        );
        assert_eq!(
            edges[1],
            IRect {
                x: 11,
                y: 25,
                w: 6,
                h: 1
            }
        );
        assert_eq!(
            edges[2],
            IRect {
                x: 10,
                y: 20,
                w: 1,
                h: 6
            }
        );
        assert_eq!(
            edges[3],
            IRect {
                x: 17,
                y: 20,
                w: 1,
                h: 6
            }
        );
    }

    #[test]
    fn dashed_spans_match_the_existing_executors() {
        // Same expectation as `canvas2d::tests::large_dashed_vline_emits_on_segments_only`.
        let mut spans = Vec::new();
        dash_spans(LineStyle::Dashed, 1, 0, 24, |a, b| spans.push((a, b)));
        assert_eq!(spans, vec![(0, 6), (12, 18)]);

        let mut solid = Vec::new();
        dash_spans(LineStyle::Solid, 1, 3, 9, |a, b| solid.push((a, b)));
        assert_eq!(solid, vec![(3, 9)]);
    }

    #[test]
    fn odd_line_widths_center_on_the_coordinate() {
        assert_eq!(line_span_start(50, 1), 50);
        assert_eq!(line_span_start(50, 2), 49);
        assert_eq!(line_span_start(50, 3), 49);
        assert_eq!(line_span_start(50, 4), 48);
    }

    #[test]
    fn out_of_range_windows_are_clamped_not_panics() {
        let pts = [[0.0f32, 1.0], [2.0, 3.0]];
        let mut out = Vec::new();
        slice_into(&mut out, &pts, 0, 2);
        assert_eq!(out.len(), 2);
        slice_into(&mut out, &pts, 5, 2);
        assert!(out.is_empty());
        slice_into(&mut out, &pts, 0, u32::MAX);
        assert!(out.is_empty());
    }

    #[test]
    fn scratch_buffers_are_reused_across_calls_not_regrown() {
        // The point of `Scratch`: after the first frame the capacity is already there.
        let mut scratch = Scratch::default();
        let mut pool = Vec::new();
        let pts: Vec<[f32; 2]> = (0..512).map(|i| [i as f32, (i % 7) as f32]).collect();
        polyline_mesh(&mut scratch, &mut pool, &pts, 0, 512, LineType::Simple);
        let after_first = scratch.capacity_bytes();
        assert!(after_first > 0);
        for _ in 0..20 {
            pool.clear();
            polyline_mesh(&mut scratch, &mut pool, &pts, 0, 512, LineType::Simple);
        }
        assert_eq!(
            scratch.capacity_bytes(),
            after_first,
            "repeated identical frames must not grow the scratch"
        );
    }
}
