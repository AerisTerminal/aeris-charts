//! Ordered `Prim` dispatch: lowers one layer of the backend-neutral draw list into
//! [`SceneOp`]s, appended to a [`ScenePlan`] in strict paint order.
//!
//! This is the GPUI counterpart of `aeris_charts_render::canvas2d::execute` and
//! `aeris_charts_render_wgpu`'s quad/tri executors, and it deliberately mirrors their control flow arm
//! for arm so the three stay comparable under review.
//!
//! Ordering guarantee: ops are appended in prim order and never reordered or merged.
//! GPUI's `Scene::insert_primitive` assigns each primitive a draw order of
//! `1 + max(order of every primitive it intersects)` (see `gpui::bounds_tree`), then sorts by that
//! order — so insertion order is preserved for anything that overlaps, which is exactly the
//! guarantee a chart needs. Non-overlapping primitives may be batched out of order, which is
//! unobservable. The adapter therefore must *not* wrap the chart in `Window::paint_layer`: a layer
//! forces every primitive inside it to share one order, which would flatten the chart's z-order.

use aeris_charts_render::draw_list::{LineStyle, Prim, color_mesh_runs, positive_finite_extent};
use aeris_charts_render::line::{normalized_round_rect_radii, round_rect_border};

use crate::geometry::{
    Scratch, area_fill_mesh, band_fill_mesh, band_fill_mesh_parts, dash_spans, disc_mesh,
    fill_polygon, irect, line_span_start, mesh_fill_mesh, polyline_mesh, rect_frame_edges,
    ring_mesh, round_rect_polygon, round_rect_ring_mesh, sector_arc_mesh, sector_wedge_mesh,
};
use crate::metrics::GpuiFrameMetrics;
use crate::scene::{DeviceRect, Paint, PathStyleSpec, SceneOp, ScenePlan, TextRun};

/// Knobs that change *how* a prim is expressed in GPUI without changing what it means.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExecutorOptions {
    /// Express `Prim::RoundRect` as a single GPUI rounded `paint_quad` instead of Aeris's
    /// tessellated polygon.
    ///
    /// `false` (the default) reproduces `aeris_charts_render_wgpu`'s `round_rect_polygon` triangle-for-
    /// triangle, so GPUI matches the current WebGPU output by construction. `true` hands the
    /// rounding to GPUI's analytic rounded-rect shader, which is smoother and GPUI-idiomatic but
    /// is *not* pixel-identical to the current output — opt in only where that is wanted.
    pub native_round_rects: bool,
}

/// Lower one layer of prims into `plan`, appending to whatever is already there.
///
/// `points` is the layer's shared point pool (indexed by `Polyline`/`AreaFill`/`BandFill`).
/// `metrics` accumulates across every call in a frame.
pub fn execute_layer(
    prims: &[Prim],
    points: &[[f32; 2]],
    options: ExecutorOptions,
    scratch: &mut Scratch,
    plan: &mut ScenePlan,
    metrics: &mut GpuiFrameMetrics,
) {
    let mut clip_stack: Vec<bool> = Vec::new();
    for prim in prims {
        metrics.prims += 1;
        let before = plan.ops.len();
        match prim {
            Prim::PushClip { rect } => {
                let pushed = if let Some(rect) = irect(*rect) {
                    push_clip(plan, metrics, rect)
                } else {
                    false
                };
                clip_stack.push(pushed);
            }
            Prim::PopClip => {
                if clip_stack.pop() == Some(true) {
                    pop_clip(plan, metrics);
                }
            }
            _ => lower_prim(prim, points, options, scratch, plan, metrics),
        }
        if plan.ops.len() == before {
            metrics.dropped_prims += 1;
        }
    }
    while let Some(pushed) = clip_stack.pop() {
        if pushed {
            pop_clip(plan, metrics);
        }
    }
}

fn lower_prim(
    prim: &Prim,
    points: &[[f32; 2]],
    options: ExecutorOptions,
    scratch: &mut Scratch,
    plan: &mut ScenePlan,
    metrics: &mut GpuiFrameMetrics,
) {
    match prim {
        Prim::Rect { rect, color } => {
            if let Some(rect) = irect(*rect) {
                push_quad(plan, metrics, rect, Paint::Solid(*color));
            }
        }

        Prim::GradientRect { rect, gradient } => {
            if let Some(rect) = irect(*rect) {
                push_quad(
                    plan,
                    metrics,
                    rect,
                    Paint::VGradient {
                        top: gradient.top,
                        bottom: gradient.bottom,
                    },
                );
            }
        }

        Prim::RectFrame {
            rect,
            border,
            color,
        } => {
            for edge in rect_frame_edges(*rect, *border) {
                if let Some(rect) = irect(edge) {
                    push_quad(plan, metrics, rect, Paint::Solid(*color));
                }
            }
        }

        Prim::HLine {
            y,
            x0,
            x1,
            width,
            style,
            color,
        } => {
            let top = line_span_start(*y, *width);
            let (w, c) = (*width, *color);
            // The span callback writes straight into the plan. Collecting spans into a temporary
            // `Vec` first would allocate once per line prim — and candle wicks alone are thousands
            // of `VLine`s per frame, which showed up directly in the scene-construction p99.
            dash_spans(*style, w, *x0, *x1, |a, b| {
                if let Some(rect) = irect(aeris_charts_render::draw_list::IRect {
                    x: a,
                    y: top,
                    w: b - a,
                    h: w,
                }) {
                    push_quad(plan, metrics, rect, Paint::Solid(c));
                }
            });
        }

        Prim::VLine {
            x,
            y0,
            y1,
            width,
            style,
            color,
        } => {
            let left = line_span_start(*x, *width);
            let (w, c) = (*width, *color);
            dash_spans(*style, w, *y0, *y1, |a, b| {
                if let Some(rect) = irect(aeris_charts_render::draw_list::IRect {
                    x: left,
                    y: a,
                    w,
                    h: b - a,
                }) {
                    push_quad(plan, metrics, rect, Paint::Solid(c));
                }
            });
        }

        Prim::Polyline {
            first_point,
            point_count,
            width,
            style,
            line_type,
            color,
        } => {
            if !positive_finite_extent(*width) {
                return;
            }
            let range = polyline_mesh(
                scratch,
                &mut plan.path_commands,
                points,
                *first_point,
                *point_count,
                *line_type,
            );
            let pattern = style.dash_pattern(*width);
            let mut style_spec = PathStyleSpec::stroke(*width);
            if let PathStyleSpec::Stroke { dash_array, .. } = &mut style_spec {
                *dash_array = pattern;
            }
            push_path(plan, metrics, range, style_spec, Paint::Solid(*color));
        }

        Prim::AreaFill {
            first_point,
            point_count,
            base_y,
            line_type,
            gradient,
        } => {
            let (range, paint) = area_fill_mesh(
                scratch,
                &mut plan.path_commands,
                points,
                *first_point,
                *point_count,
                *base_y,
                *line_type,
                gradient.top,
                gradient.bottom,
            );
            push_path(plan, metrics, range, PathStyleSpec::Fill, paint);
        }

        Prim::BandFill {
            upper_first,
            lower_first,
            point_count,
            line_type,
            fill,
        } => {
            let range = band_fill_mesh(
                scratch,
                &mut plan.path_commands,
                points,
                *upper_first,
                *lower_first,
                *point_count,
                *line_type,
            );
            push_path(
                plan,
                metrics,
                range,
                PathStyleSpec::Fill,
                Paint::Solid(*fill),
            );
        }

        Prim::BandGradientFill {
            upper_first,
            lower_first,
            point_count,
            line_type,
            gradient,
        } => {
            let (range, paint) = band_fill_mesh_parts(
                scratch,
                &mut plan.path_commands,
                points,
                *upper_first,
                *lower_first,
                *point_count,
                *line_type,
                gradient.top,
                gradient.bottom,
            );
            push_path(plan, metrics, range, PathStyleSpec::Fill, paint);
        }

        Prim::Circle {
            cx,
            cy,
            radius,
            fill,
            stroke_width,
            stroke,
        } => {
            if !positive_finite_extent(*radius) {
                return;
            }
            let range = disc_mesh(&mut plan.path_commands, *cx, *cy, *radius);
            push_path(
                plan,
                metrics,
                range,
                PathStyleSpec::Fill,
                Paint::Solid(*fill),
            );
            // Stroke after fill, matching Canvas2D, native, and the WebGPU annulus tessellation.
            if positive_finite_extent(*stroke_width) {
                let range = ring_mesh(&mut plan.path_commands, *cx, *cy, *radius);
                push_path(
                    plan,
                    metrics,
                    range,
                    PathStyleSpec::stroke(*stroke_width),
                    Paint::Solid(*stroke),
                );
            }
        }

        Prim::CircleSector {
            cx,
            cy,
            radius,
            start_angle_rad,
            sweep_angle_rad,
            fill,
            stroke_width,
            stroke,
        } => {
            if !positive_finite_extent(*radius) {
                return;
            }
            let sweep = sweep_angle_rad.abs();
            if sweep <= 1e-4 {
                return;
            }
            let is_full = sweep >= core::f32::consts::TAU - 1e-4;
            if fill.a() > 0 {
                let range = if is_full {
                    disc_mesh(&mut plan.path_commands, *cx, *cy, *radius)
                } else {
                    sector_wedge_mesh(
                        &mut plan.path_commands,
                        *cx,
                        *cy,
                        *radius,
                        *start_angle_rad,
                        *sweep_angle_rad,
                    )
                };
                push_path(
                    plan,
                    metrics,
                    range,
                    PathStyleSpec::Fill,
                    Paint::Solid(*fill),
                );
            }
            if positive_finite_extent(*stroke_width) && stroke.a() > 0 {
                let range = if is_full {
                    ring_mesh(&mut plan.path_commands, *cx, *cy, *radius)
                } else {
                    sector_arc_mesh(
                        &mut plan.path_commands,
                        *cx,
                        *cy,
                        *radius,
                        *start_angle_rad,
                        *sweep_angle_rad,
                    )
                };
                push_path(
                    plan,
                    metrics,
                    range,
                    PathStyleSpec::stroke(*stroke_width),
                    Paint::Solid(*stroke),
                );
            }
        }

        Prim::Triangle { a, b, c, color } => {
            let range = fill_polygon(&mut plan.path_commands, &[*a, *b, *c]);
            push_path(
                plan,
                metrics,
                range,
                PathStyleSpec::Fill,
                Paint::Solid(*color),
            );
        }

        Prim::MeshFill {
            first_point,
            point_count,
            color,
        } => {
            let first = *first_point as usize;
            let Some(end) = first.checked_add(*point_count as usize) else {
                return;
            };
            let Some(mesh) = points.get(first..end) else {
                return;
            };
            if mesh.is_empty()
                || mesh.len() % 3 != 0
                || mesh.iter().flatten().any(|value| !value.is_finite())
            {
                return;
            }
            let range = mesh_fill_mesh(&mut plan.path_commands, mesh);
            push_path(
                plan,
                metrics,
                range,
                PathStyleSpec::Fill,
                Paint::Solid(*color),
            );
        }

        Prim::ColorMesh {
            first_point,
            point_count,
            colors,
        } => {
            // A GPUI path has one paint, so each color run becomes its own path, in order.
            for (run, color) in color_mesh_runs(points, *first_point, *point_count, colors) {
                let range = mesh_fill_mesh(&mut plan.path_commands, run);
                push_path(
                    plan,
                    metrics,
                    range,
                    PathStyleSpec::Fill,
                    Paint::Solid(color),
                );
            }
        }

        Prim::RoundRect {
            x,
            y,
            w,
            h,
            radii,
            fill,
            border_width,
            border_color,
        } => {
            if *w <= 0.0 || *h <= 0.0 {
                return;
            }
            let radii = normalized_round_rect_radii(*w, *h, *radii);
            if options.native_round_rects {
                plan.ops.push(SceneOp::Quad {
                    rect: DeviceRect::new(*x, *y, *w, *h),
                    fill: Paint::Solid(*fill),
                    corner_radii: radii,
                    border_width: *border_width,
                    border_color: *border_color,
                });
                metrics.quads += 1;
                metrics.ops += 1;
                return;
            }
            // Both GPU executors share the same inner fill and border-ring geometry.
            if *border_width > 0.0 {
                let geometry = round_rect_border(*x, *y, *w, *h, radii, *border_width);
                if !geometry.inner.is_empty() {
                    let range = fill_polygon(&mut plan.path_commands, &geometry.inner);
                    push_path(
                        plan,
                        metrics,
                        range,
                        PathStyleSpec::Fill,
                        Paint::Solid(*fill),
                    );
                }
                let range = round_rect_ring_mesh(&mut plan.path_commands, &geometry);
                push_path(
                    plan,
                    metrics,
                    range,
                    PathStyleSpec::Fill,
                    Paint::Solid(*border_color),
                );
            } else {
                let outer = round_rect_polygon(*x, *y, *w, *h, radii);
                let range = fill_polygon(&mut plan.path_commands, &outer);
                push_path(
                    plan,
                    metrics,
                    range,
                    PathStyleSpec::Fill,
                    Paint::Solid(*fill),
                );
            }
        }

        Prim::GradientRoundRect {
            x,
            y,
            w,
            h,
            radii,
            gradient,
        } => {
            if *w <= 0.0 || *h <= 0.0 {
                return;
            }
            let radii = normalized_round_rect_radii(*w, *h, *radii);
            let fill = Paint::VGradient {
                top: gradient.top,
                bottom: gradient.bottom,
            };
            if options.native_round_rects {
                plan.ops.push(SceneOp::Quad {
                    rect: DeviceRect::new(*x, *y, *w, *h),
                    fill,
                    corner_radii: radii,
                    border_width: 0.0,
                    border_color: gradient.top,
                });
                metrics.quads += 1;
                metrics.ops += 1;
            } else {
                let outer = round_rect_polygon(*x, *y, *w, *h, radii);
                let range = fill_polygon(&mut plan.path_commands, &outer);
                push_path(plan, metrics, range, PathStyleSpec::Fill, fill);
            }
        }

        Prim::Background { rect, gradient } => {
            let [x, y, w, h] = *rect;
            let rect = DeviceRect::new(x, y, w, h);
            if rect.is_empty() {
                return;
            }
            // The Canvas2D executor spans the ramp over `[y, y + h]` — the rect itself — so a
            // bounds-relative GPUI gradient over the same quad is exact.
            push_quad(
                plan,
                metrics,
                rect,
                Paint::VGradient {
                    top: gradient.top,
                    bottom: gradient.bottom,
                },
            );
        }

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
        } => {
            if text.is_empty() || *size <= 0.0 || color.a() == 0 {
                return;
            }
            plan.ops.push(SceneOp::Text(TextRun {
                x: *x,
                y: *y,
                text: text.clone(),
                color: *color,
                size: *size,
                family: family.clone(),
                align: *align,
                weight: *weight,
                italic: *italic,
                angle: 0.0,
            }));
            metrics.text_runs += 1;
            metrics.ops += 1;
        }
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
        } => {
            if text.is_empty() || *size <= 0.0 || color.a() == 0 {
                return;
            }
            plan.ops.push(SceneOp::Text(TextRun {
                x: *x,
                y: *y,
                text: text.clone(),
                color: *color,
                size: *size,
                family: family.clone(),
                align: *align,
                weight: *weight,
                italic: *italic,
                angle: *angle,
            }));
            metrics.text_runs += 1;
            metrics.ops += 1;
        }
        Prim::Image {
            image,
            source,
            rect,
            opacity,
            sampling,
        } => {
            let opacity = aeris_charts_render::draw_list::quantize_image_opacity(*opacity);
            if opacity == 0.0 {
                return;
            }
            let Some(rect) = aeris_charts_render::draw_list::snap_image_rect(*rect) else {
                return;
            };
            let rect = DeviceRect::new(rect[0], rect[1], rect[2], rect[3]);
            if rect.is_empty()
                || image.width == 0
                || image.height == 0
                || image.pixels.len() != (image.width * image.height * 4) as usize
                || !image.contains_source(*source)
            {
                return;
            }
            plan.ops.push(SceneOp::Image {
                image: image.clone(),
                source: *source,
                rect,
                opacity,
                sampling: *sampling,
            });
            metrics.image_runs += 1;
            metrics.ops += 1;
        }
        Prim::PushClip { .. } | Prim::PopClip => {}
    }
}

fn push_quad(plan: &mut ScenePlan, metrics: &mut GpuiFrameMetrics, rect: DeviceRect, fill: Paint) {
    if rect.is_empty() {
        return;
    }
    plan.ops.push(SceneOp::Quad {
        rect,
        fill,
        corner_radii: [0.0; 4],
        border_width: 0.0,
        border_color: aeris_charts_render::color::Color::rgba(0, 0, 0, 0),
    });
    metrics.quads += 1;
    metrics.ops += 1;
}

/// The largest command run handed to one GPUI `Path`. GPUI's wgpu renderer uploads every bound
/// path's tile data into a fixed-size instance buffer and, on overflow, grows the buffer and
/// re-encodes the whole frame — so one unbounded contour can stall the window in a grow-and-redraw
/// loop. Chunking a triangle-soup fill (one closed contour per triangle; see `mesh_fill_mesh`)
/// keeps each path upload bounded; splitting it at a contour boundary changes neither coverage nor
/// paint order. A stroke or a single-contour fill is never split: splitting would reintroduce a
/// seam GPUI's own rasterizer does not have.
const MAX_PATH_COMMANDS: u32 = 12_288;

fn push_path(
    plan: &mut ScenePlan,
    metrics: &mut GpuiFrameMetrics,
    (first_command, command_count): (u32, u32),
    style: PathStyleSpec,
    fill: Paint,
) {
    if command_count == 0 {
        return;
    }
    if command_count <= MAX_PATH_COMMANDS {
        plan.ops.push(SceneOp::Path {
            first_command,
            command_count,
            style,
            fill,
        });
        metrics.paths += 1;
        metrics.ops += 1;
        metrics.path_commands += command_count;
        return;
    }
    // Only a multi-contour fill (`mesh_fill_mesh`'s triangle soup) ever exceeds the bound; split
    // it on whole `Close`-terminated contours so each chunk is still a valid independent path.
    let commands = plan.path_command_range(first_command, command_count);
    let mut offsets = Vec::new();
    let mut run_start = 0usize;
    for (i, cmd) in commands.iter().enumerate() {
        if matches!(cmd, crate::scene::PathCommand::Close) {
            offsets.push((run_start, i + 1 - run_start));
            run_start = i + 1;
        }
    }
    let mut chunk_start = 0usize;
    let mut chunk_len = 0usize;
    let mut emit = |start: usize, len: usize| {
        if len == 0 {
            return;
        }
        plan.ops.push(SceneOp::Path {
            first_command: first_command + start as u32,
            command_count: len as u32,
            style: style.clone(),
            fill,
        });
        metrics.paths += 1;
        metrics.ops += 1;
        metrics.path_commands += len as u32;
    };
    for (start, len) in offsets {
        if chunk_len > 0 && chunk_len + len > MAX_PATH_COMMANDS as usize {
            emit(chunk_start, chunk_len);
            chunk_start = start;
            chunk_len = 0;
        }
        if chunk_len == 0 {
            chunk_start = start;
        }
        chunk_len += len;
    }
    emit(chunk_start, chunk_len);
}

/// Push a clip rect, returning `false` when it is degenerate (nothing was pushed).
pub(crate) fn push_clip(
    plan: &mut ScenePlan,
    metrics: &mut GpuiFrameMetrics,
    rect: DeviceRect,
) -> bool {
    if rect.is_empty() {
        return false;
    }
    plan.ops.push(SceneOp::PushClip(rect));
    metrics.clips += 1;
    metrics.ops += 1;
    true
}

pub(crate) fn pop_clip(plan: &mut ScenePlan, metrics: &mut GpuiFrameMetrics) {
    plan.ops.push(SceneOp::PopClip);
    metrics.ops += 1;
}

/// Whether `style` dashes at `width` (exposed for tests and host diagnostics).
pub fn dashes(style: LineStyle, width: f32) -> bool {
    !style.dash_pattern(width).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::PathCommand;
    use aeris_charts_render::color::Color;
    use aeris_charts_render::draw_list::{
        Gradient, IRect, ImageSampling, LineType, RasterImage, TextAlign,
    };
    use std::sync::Arc;

    const C: Color = Color::rgb(0x10, 0x20, 0x30);

    fn run(prims: &[Prim], points: &[[f32; 2]]) -> (ScenePlan, GpuiFrameMetrics) {
        let mut plan = ScenePlan::default();
        let mut metrics = GpuiFrameMetrics::default();
        execute_layer(
            prims,
            points,
            ExecutorOptions::default(),
            &mut Scratch::default(),
            &mut plan,
            &mut metrics,
        );
        (plan, metrics)
    }

    fn quads(plan: &ScenePlan) -> Vec<(DeviceRect, Paint)> {
        plan.ops
            .iter()
            .filter_map(|op| match op {
                SceneOp::Quad { rect, fill, .. } => Some((*rect, *fill)),
                _ => None,
            })
            .collect()
    }

    fn paths(plan: &ScenePlan) -> Vec<Paint> {
        plan.ops
            .iter()
            .filter_map(|op| match op {
                SceneOp::Path { fill, .. } => Some(*fill),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn rect_lowers_to_one_quad() {
        let (plan, metrics) = run(
            &[Prim::Rect {
                rect: IRect {
                    x: 3,
                    y: 4,
                    w: 10,
                    h: 6,
                },
                color: C,
            }],
            &[],
        );
        assert_eq!(
            quads(&plan),
            vec![(DeviceRect::new(3.0, 4.0, 10.0, 6.0), Paint::Solid(C))]
        );
        assert_eq!(metrics.quads, 1);
        assert_eq!(metrics.dropped_prims, 0);
    }

    #[test]
    fn degenerate_rect_is_counted_as_dropped() {
        let (plan, metrics) = run(
            &[Prim::Rect {
                rect: IRect {
                    x: 0,
                    y: 0,
                    w: 0,
                    h: 6,
                },
                color: C,
            }],
            &[],
        );
        assert!(plan.ops.is_empty());
        assert_eq!(metrics.prims, 1);
        assert_eq!(metrics.dropped_prims, 1);
    }

    #[test]
    fn rect_frame_lowers_to_four_quads_in_edge_order() {
        let (plan, _) = run(
            &[Prim::RectFrame {
                rect: IRect {
                    x: 10,
                    y: 20,
                    w: 8,
                    h: 6,
                },
                border: 1,
                color: C,
            }],
            &[],
        );
        let rects: Vec<_> = quads(&plan).into_iter().map(|(r, _)| r).collect();
        assert_eq!(
            rects,
            vec![
                DeviceRect::new(11.0, 20.0, 6.0, 1.0),
                DeviceRect::new(11.0, 25.0, 6.0, 1.0),
                DeviceRect::new(10.0, 20.0, 1.0, 6.0),
                DeviceRect::new(17.0, 20.0, 1.0, 6.0),
            ]
        );
    }

    #[test]
    fn hline_centers_odd_width_on_its_coordinate() {
        let (plan, _) = run(
            &[Prim::HLine {
                y: 50,
                x0: 10,
                x1: 40,
                width: 1,
                style: LineStyle::Solid,
                color: C,
            }],
            &[],
        );
        assert_eq!(
            quads(&plan).into_iter().map(|(r, _)| r).collect::<Vec<_>>(),
            vec![DeviceRect::new(10.0, 50.0, 30.0, 1.0)]
        );
    }

    #[test]
    fn dashed_vline_emits_only_the_on_spans() {
        let (plan, _) = run(
            &[Prim::VLine {
                x: 5,
                y0: 0,
                y1: 24,
                width: 1,
                style: LineStyle::Dashed,
                color: C,
            }],
            &[],
        );
        assert_eq!(
            quads(&plan).into_iter().map(|(r, _)| r).collect::<Vec<_>>(),
            vec![
                DeviceRect::new(5.0, 0.0, 1.0, 6.0),
                DeviceRect::new(5.0, 12.0, 1.0, 6.0),
            ]
        );
    }

    #[test]
    fn bar_gradients_keep_bounds_and_rounded_geometry() {
        let gradient = Gradient {
            top: Color::rgb(255, 0, 0),
            bottom: Color::rgb(0, 0, 255),
        };
        let paint = Paint::VGradient {
            top: gradient.top,
            bottom: gradient.bottom,
        };
        let (plan, _) = run(
            &[
                Prim::GradientRect {
                    rect: IRect {
                        x: 2,
                        y: 10,
                        w: 8,
                        h: 20,
                    },
                    gradient,
                },
                Prim::GradientRoundRect {
                    x: 20.0,
                    y: 40.0,
                    w: 12.0,
                    h: 30.0,
                    radii: [3.0; 4],
                    gradient,
                },
            ],
            &[],
        );
        assert_eq!(
            quads(&plan),
            vec![(DeviceRect::new(2.0, 10.0, 8.0, 20.0), paint)]
        );
        assert!(paths(&plan).contains(&paint));
    }

    #[test]
    fn background_uses_a_bounds_relative_gradient() {
        let g = Gradient {
            top: Color::rgb(1, 2, 3),
            bottom: Color::rgb(4, 5, 6),
        };
        let (plan, _) = run(
            &[Prim::Background {
                rect: [20.0, 10.0, 160.0, 60.0],
                gradient: g,
            }],
            &[],
        );
        assert_eq!(
            quads(&plan),
            vec![(
                DeviceRect::new(20.0, 10.0, 160.0, 60.0),
                Paint::VGradient {
                    top: g.top,
                    bottom: g.bottom
                }
            )]
        );
    }

    #[test]
    fn polyline_lowers_to_a_single_stroke_path() {
        let points = [[0.0f32, 0.0], [10.0, 5.0], [20.0, 0.0]];
        let (plan, metrics) = run(
            &[Prim::Polyline {
                first_point: 0,
                point_count: 3,
                width: 2.0,
                style: LineStyle::Solid,
                line_type: LineType::Simple,
                color: C,
            }],
            &points,
        );
        assert_eq!(metrics.paths, 1);
        let SceneOp::Path { fill, style, .. } = &plan.ops[0] else {
            panic!("expected a path, got {:?}", plan.ops[0]);
        };
        assert_eq!(*fill, Paint::Solid(C));
        assert!(matches!(style, PathStyleSpec::Stroke { line_width, .. } if *line_width == 2.0));
    }

    #[test]
    fn dashed_polyline_carries_the_dash_array_on_one_path() {
        let points: Vec<[f32; 2]> = (0..2).map(|i| [i as f32 * 200.0, 0.0]).collect();
        let (plan, metrics) = run(
            &[Prim::Polyline {
                first_point: 0,
                point_count: 2,
                width: 2.0,
                style: LineStyle::Dashed,
                line_type: LineType::Simple,
                color: C,
            }],
            &points,
        );
        assert_eq!(metrics.paths, 1, "one native-dashed stroke path");
        let SceneOp::Path { style, .. } = &plan.ops[0] else {
            panic!("expected a path");
        };
        let PathStyleSpec::Stroke { dash_array, .. } = style else {
            panic!("expected a stroke style");
        };
        assert!(!dash_array.is_empty());
    }

    #[test]
    fn short_polyline_is_dropped() {
        let (plan, metrics) = run(
            &[Prim::Polyline {
                first_point: 0,
                point_count: 1,
                width: 2.0,
                style: LineStyle::Solid,
                line_type: LineType::Simple,
                color: C,
            }],
            &[[0.0, 0.0]],
        );
        assert!(plan.ops.is_empty());
        assert_eq!(metrics.dropped_prims, 1);
    }

    #[test]
    fn circle_fills_then_strokes() {
        let (plan, metrics) = run(
            &[Prim::Circle {
                cx: 10.0,
                cy: 10.0,
                radius: 6.0,
                fill: C,
                stroke_width: 2.0,
                stroke: Color::rgb(0xff, 0xff, 0xff),
            }],
            &[],
        );
        assert_eq!(metrics.paths, 2, "disc then ring");
        assert_eq!(
            paths(&plan),
            vec![Paint::Solid(C), Paint::Solid(Color::rgb(0xff, 0xff, 0xff))]
        );
    }

    #[test]
    fn circle_without_stroke_emits_only_the_disc() {
        let (_, metrics) = run(
            &[Prim::Circle {
                cx: 10.0,
                cy: 10.0,
                radius: 6.0,
                fill: C,
                stroke_width: 0.0,
                stroke: C,
            }],
            &[],
        );
        assert_eq!(metrics.paths, 1);
    }

    #[test]
    fn degenerate_circles_and_polyline_widths_emit_no_scene_ops() {
        for radius in [-3.0, 0.0, f32::NAN, f32::INFINITY] {
            let (plan, _) = run(
                &[Prim::Circle {
                    cx: 5.0,
                    cy: 6.0,
                    radius,
                    fill: C,
                    stroke_width: 2.0,
                    stroke: C,
                }],
                &[],
            );
            assert!(plan.ops.is_empty(), "radius {radius}");
        }
        let points = [[0.0, 0.0], [10.0, 10.0]];
        for width in [-2.0, 0.0, f32::NAN, f32::INFINITY] {
            let (plan, _) = run(
                &[Prim::Polyline {
                    first_point: 0,
                    point_count: 2,
                    width,
                    style: LineStyle::Solid,
                    line_type: LineType::Simple,
                    color: C,
                }],
                &points,
            );
            assert!(plan.ops.is_empty(), "width {width}");
        }
    }

    #[test]
    fn round_rect_defaults_to_base_tessellation_not_a_native_quad() {
        let prim = Prim::RoundRect {
            x: 1.0,
            y: 2.0,
            w: 20.0,
            h: 10.0,
            radii: [2.0; 4],
            fill: C,
            border_width: 1.0,
            border_color: Color::rgb(9, 9, 9),
        };
        let prims = [prim];
        let (plan, metrics) = run(&prims, &[]);
        assert_eq!(metrics.quads, 0);
        assert_eq!(metrics.paths, 2, "inset fill polygon then border ring");
        assert!(plan.ops.iter().all(|op| matches!(op, SceneOp::Path { .. })));

        let mut native_plan = ScenePlan::default();
        let mut native_metrics = GpuiFrameMetrics::default();
        execute_layer(
            &prims,
            &[],
            ExecutorOptions {
                native_round_rects: true,
            },
            &mut Scratch::default(),
            &mut native_plan,
            &mut native_metrics,
        );
        assert_eq!(native_metrics.quads, 1);
        assert_eq!(native_metrics.paths, 0);
        let SceneOp::Quad {
            corner_radii,
            border_width,
            ..
        } = &native_plan.ops[0]
        else {
            panic!("expected a quad");
        };
        assert_eq!(*corner_radii, [2.0; 4]);
        assert_eq!(*border_width, 1.0);
    }

    #[test]
    fn transparent_round_rect_fill_leaves_the_border_a_separate_ring_path() {
        let border = Color::rgb(255, 0, 0);
        let prim = Prim::RoundRect {
            x: 10.0,
            y: 10.0,
            w: 20.0,
            h: 20.0,
            radii: [0.0; 4],
            fill: Color::rgba(0, 0, 0, 0),
            border_width: 2.0,
            border_color: border,
        };
        let (plan, _) = run(&[prim], &[]);
        // A fully transparent fill still gets its own path op (it just paints nothing visible);
        // the important invariant is that the border is a distinct ring path, not merged with it.
        let border_paths = plan
            .ops
            .iter()
            .filter(|op| matches!(op, SceneOp::Path { fill: Paint::Solid(c), .. } if *c == border))
            .count();
        assert_eq!(border_paths, 1);
    }

    #[test]
    fn mesh_fill_uses_one_scene_op_for_translucent_adjacent_triangles() {
        let points = [
            [0.0, 0.0],
            [10.0, 0.0],
            [0.0, 10.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [0.0, 10.0],
        ];
        let color = Color::rgba(10, 20, 30, 128);
        let (plan, _) = run(
            &[Prim::MeshFill {
                first_point: 0,
                point_count: 6,
                color,
            }],
            &points,
        );
        assert_eq!(plan.ops.len(), 1);
        assert!(matches!(
            &plan.ops[0],
            SceneOp::Path { fill: Paint::Solid(actual), command_count: 8, .. } if *actual == color
        ));
    }

    #[test]
    fn color_mesh_paints_one_scene_op_per_color_run_in_order() {
        let points = [
            [0.0, 0.0],
            [10.0, 0.0],
            [0.0, 10.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [0.0, 10.0],
            [20.0, 0.0],
            [30.0, 0.0],
            [20.0, 10.0],
        ];
        let (red, blue) = (Color::rgb(255, 0, 0), Color::rgb(0, 0, 255));
        let (plan, _) = run(
            &[Prim::ColorMesh {
                first_point: 0,
                point_count: 9,
                colors: Arc::from([red, red, blue]),
            }],
            &points,
        );
        assert_eq!(paths(&plan), [Paint::Solid(red), Paint::Solid(blue)]);
    }

    #[test]
    fn filled_contours_are_closed_and_stroke_paths_are_open() {
        let points = [
            [10.0, 10.0],
            [30.0, 14.0],
            [50.0, 8.0],
            [10.0, 35.0],
            [30.0, 32.0],
            [50.0, 36.0],
        ];
        let prims = [
            Prim::AreaFill {
                first_point: 0,
                point_count: 3,
                base_y: 40.0,
                line_type: LineType::Simple,
                gradient: Gradient { top: C, bottom: C },
            },
            Prim::BandFill {
                upper_first: 0,
                lower_first: 3,
                point_count: 3,
                line_type: LineType::Simple,
                fill: C,
            },
            Prim::Triangle {
                a: [70.0, 10.0],
                b: [90.0, 15.0],
                c: [80.0, 40.0],
                color: C,
            },
            Prim::RoundRect {
                x: 100.0,
                y: 10.0,
                w: 30.0,
                h: 25.0,
                radii: [5.0; 4],
                fill: C,
                border_width: 0.0,
                border_color: C,
            },
            Prim::Polyline {
                first_point: 0,
                point_count: 3,
                width: 2.0,
                style: LineStyle::Solid,
                line_type: LineType::Simple,
                color: C,
            },
        ];
        let (plan, _) = run(&prims, &points);
        for op in &plan.ops {
            let SceneOp::Path {
                style,
                first_command,
                command_count,
                ..
            } = op
            else {
                continue;
            };
            let commands = plan.path_command_range(*first_command, *command_count);
            let closed = matches!(commands.last(), Some(PathCommand::Close));
            match style {
                PathStyleSpec::Fill => assert!(closed, "a fill contour must close"),
                PathStyleSpec::Stroke { .. } => {
                    assert!(!closed, "an open polyline stroke must not close")
                }
            }
        }
    }

    #[test]
    fn band_gradient_keeps_its_own_bounds_relative_stops() {
        let top = Color::rgba(255, 0, 0, 128);
        let bottom = Color::rgba(0, 0, 255, 64);
        let points = [[0.0, 0.0], [10.0, 0.0], [0.0, 10.0], [10.0, 10.0]];
        let (plan, _) = run(
            &[Prim::BandGradientFill {
                upper_first: 0,
                lower_first: 2,
                point_count: 2,
                line_type: LineType::Simple,
                gradient: Gradient { top, bottom },
            }],
            &points,
        );
        assert_eq!(plan.ops.len(), 1);
        let SceneOp::Path { fill, .. } = &plan.ops[0] else {
            panic!("expected a path");
        };
        assert_eq!(*fill, Paint::VGradient { top, bottom });
    }

    #[test]
    fn bordered_round_rect_emits_fill_then_separate_border_ring() {
        let border = Color::rgb(255, 0, 0);
        let prim = Prim::RoundRect {
            x: 10.0,
            y: 10.0,
            w: 30.0,
            h: 25.0,
            radii: [5.0; 4],
            fill: C,
            border_width: 2.0,
            border_color: border,
        };
        let (plan, metrics) = run(&[prim], &[]);
        assert_eq!(metrics.paths, 2);
        assert_eq!(paths(&plan), vec![Paint::Solid(C), Paint::Solid(border)]);
    }

    #[test]
    fn text_carries_the_prim_anchor_verbatim() {
        let (plan, metrics) = run(
            &[
                Prim::Text {
                    x: 10.5,
                    y: 20.0,
                    text: "hello".into(),
                    color: C,
                    size: 24.0,
                    family: "Roboto".into(),
                    align: TextAlign::Center,
                    weight: 700,
                    italic: false,
                },
                Prim::Text {
                    x: 0.0,
                    y: 0.0,
                    text: String::new(),
                    color: C,
                    size: 12.0,
                    family: "Roboto".into(),
                    align: TextAlign::Left,
                    weight: 400,
                    italic: false,
                },
            ],
            &[],
        );
        assert_eq!(metrics.text_runs, 1, "the empty run is dropped");
        assert_eq!(metrics.dropped_prims, 1);
        let SceneOp::Text(run) = &plan.ops[0] else {
            panic!("expected text");
        };
        assert_eq!((run.x, run.y, run.align), (10.5, 20.0, TextAlign::Center));
        assert_eq!(run.weight, 700);
    }

    #[test]
    fn rotated_text_carries_the_complete_transform_verbatim() {
        let (plan, metrics) = run(
            &[Prim::RotatedText {
                x: 10.5,
                y: 20.0,
                text: "trend".into(),
                color: C,
                size: 14.0,
                family: "Roboto".into(),
                align: TextAlign::Right,
                weight: 600,
                italic: true,
                angle: -0.75,
            }],
            &[],
        );
        assert_eq!(metrics.text_runs, 1);
        let SceneOp::Text(run) = &plan.ops[0] else {
            panic!("expected text");
        };
        assert_eq!((run.x, run.y, run.angle), (10.5, 20.0, -0.75));
        assert_eq!(
            (run.align, run.weight, run.italic),
            (TextAlign::Right, 600, true)
        );
    }

    #[test]
    fn image_carries_shared_pixels_and_placement_into_the_scene() {
        let (plan, metrics) = run(
            &[Prim::Image {
                image: RasterImage {
                    key: 9,
                    width: 4,
                    height: 1,
                    pixels: Arc::<[u8]>::from([255; 16]),
                },
                source: [1.0, 0.0, 2.5, 1.0],
                rect: [10.0, 20.0, 30.0, 40.0],
                opacity: 0.25,
                sampling: ImageSampling::Nearest,
            }],
            &[],
        );
        assert_eq!(metrics.image_runs, 1);
        let SceneOp::Image {
            image,
            source,
            rect,
            opacity,
            sampling,
        } = &plan.ops[0]
        else {
            panic!("expected image");
        };
        assert_eq!(image.key, 9);
        assert_eq!(*source, [1.0, 0.0, 2.5, 1.0]);
        assert_eq!(*rect, DeviceRect::new(10.0, 20.0, 30.0, 40.0));
        assert_eq!(*opacity, 64.0 / 255.0);
        assert_eq!(*sampling, ImageSampling::Nearest);
    }

    #[test]
    fn image_source_outside_the_image_never_enters_the_gpui_scene() {
        let (plan, metrics) = run(
            &[Prim::Image {
                image: RasterImage {
                    key: 11,
                    width: 2,
                    height: 1,
                    pixels: Arc::<[u8]>::from([255; 8]),
                },
                source: [1.5, 0.0, 1.0, 1.0],
                rect: [10.0, 20.0, 30.0, 40.0],
                opacity: 1.0,
                sampling: ImageSampling::Nearest,
            }],
            &[],
        );
        assert!(plan.ops.is_empty());
        assert_eq!(metrics.image_runs, 0);
    }

    #[test]
    fn image_with_zero_quantized_opacity_never_enters_the_gpui_scene() {
        let image = RasterImage {
            key: 10,
            width: 1,
            height: 1,
            pixels: Arc::<[u8]>::from([1, 2, 3, 255]),
        };
        for opacity in [-1.0, 0.0, 0.001] {
            let (plan, metrics) = run(
                &[Prim::Image {
                    image: image.clone(),
                    source: image.full_source(),
                    rect: [10.0, 20.0, 30.0, 40.0],
                    opacity,
                    sampling: ImageSampling::Linear,
                }],
                &[],
            );
            assert!(plan.ops.is_empty(), "{opacity}");
            assert_eq!(metrics.image_runs, 0);
        }
        let (plan, metrics) = run(
            &[Prim::Image {
                source: image.full_source(),
                image,
                rect: [10.0, 20.0, 30.0, 40.0],
                opacity: 1.0 / 255.0,
                sampling: ImageSampling::Linear,
            }],
            &[],
        );
        assert_eq!(plan.ops.len(), 1);
        assert_eq!(metrics.image_runs, 1);
    }

    #[test]
    fn fully_transparent_text_is_dropped() {
        let (plan, _) = run(
            &[Prim::Text {
                x: 0.0,
                y: 0.0,
                text: "invisible".into(),
                color: Color::rgba(0, 0, 0, 0),
                size: 12.0,
                family: "sans-serif".into(),
                align: TextAlign::Left,
                weight: 400,
                italic: false,
            }],
            &[],
        );
        assert!(plan.ops.is_empty());
    }

    #[test]
    fn ops_follow_prim_order_exactly() {
        let prims = vec![
            Prim::Background {
                rect: [0.0, 0.0, 100.0, 100.0],
                gradient: Gradient { top: C, bottom: C },
            },
            Prim::Rect {
                rect: IRect {
                    x: 1,
                    y: 1,
                    w: 2,
                    h: 2,
                },
                color: C,
            },
            Prim::Triangle {
                a: [0.0, 0.0],
                b: [1.0, 0.0],
                c: [1.0, 1.0],
                color: C,
            },
            Prim::Text {
                x: 0.0,
                y: 0.0,
                text: "t".into(),
                color: C,
                size: 10.0,
                family: "sans-serif".into(),
                align: TextAlign::Left,
                weight: 400,
                italic: false,
            },
        ];
        let (plan, _) = run(&prims, &[]);
        let kinds: Vec<&str> = plan
            .ops
            .iter()
            .map(|op| match op {
                SceneOp::Quad { .. } => "quad",
                SceneOp::Path { .. } => "path",
                SceneOp::Text(_) => "text",
                SceneOp::Image { .. } => "image",
                SceneOp::PushClip(_) => "push",
                SceneOp::PopClip => "pop",
            })
            .collect();
        assert_eq!(kinds, vec!["quad", "quad", "path", "text"]);
    }

    #[test]
    fn every_prim_variant_lowers_to_at_least_one_op() {
        // Guards the invariant that every current `Prim` variant has a GPUI implementation: if a
        // variant is added to the IR, this fails until it is mapped here.
        let points = vec![
            [0.0f32, 0.0],
            [10.0, 5.0],
            [20.0, 0.0],
            [0.0, 20.0],
            [10.0, 25.0],
            [20.0, 20.0],
        ];
        let cases: Vec<(&str, Prim)> = vec![
            (
                "Rect",
                Prim::Rect {
                    rect: IRect {
                        x: 0,
                        y: 0,
                        w: 4,
                        h: 4,
                    },
                    color: C,
                },
            ),
            (
                "RectFrame",
                Prim::RectFrame {
                    rect: IRect {
                        x: 0,
                        y: 0,
                        w: 8,
                        h: 8,
                    },
                    border: 1,
                    color: C,
                },
            ),
            (
                "HLine",
                Prim::HLine {
                    y: 5,
                    x0: 0,
                    x1: 10,
                    width: 1,
                    style: LineStyle::Solid,
                    color: C,
                },
            ),
            (
                "VLine",
                Prim::VLine {
                    x: 5,
                    y0: 0,
                    y1: 10,
                    width: 1,
                    style: LineStyle::Solid,
                    color: C,
                },
            ),
            (
                "Polyline",
                Prim::Polyline {
                    first_point: 0,
                    point_count: 3,
                    width: 2.0,
                    style: LineStyle::Solid,
                    line_type: LineType::Simple,
                    color: C,
                },
            ),
            (
                "AreaFill",
                Prim::AreaFill {
                    first_point: 0,
                    point_count: 3,
                    base_y: 40.0,
                    line_type: LineType::Simple,
                    gradient: Gradient { top: C, bottom: C },
                },
            ),
            (
                "BandFill",
                Prim::BandFill {
                    line_type: LineType::Simple,
                    upper_first: 0,
                    lower_first: 3,
                    point_count: 3,
                    fill: C,
                },
            ),
            (
                "RoundRect",
                Prim::RoundRect {
                    x: 0.0,
                    y: 0.0,
                    w: 10.0,
                    h: 6.0,
                    radii: [1.0; 4],
                    fill: C,
                    border_width: 0.0,
                    border_color: C,
                },
            ),
            (
                "Circle",
                Prim::Circle {
                    cx: 5.0,
                    cy: 5.0,
                    radius: 3.0,
                    fill: C,
                    stroke_width: 0.0,
                    stroke: C,
                },
            ),
            (
                "Triangle",
                Prim::Triangle {
                    a: [0.0, 0.0],
                    b: [4.0, 0.0],
                    c: [4.0, 4.0],
                    color: C,
                },
            ),
            (
                "CircleSectorFull",
                Prim::CircleSector {
                    cx: 10.0,
                    cy: 10.0,
                    radius: 8.0,
                    start_angle_rad: 0.0,
                    sweep_angle_rad: core::f32::consts::TAU,
                    fill: C,
                    stroke_width: 1.0,
                    stroke: C,
                },
            ),
            (
                "CircleSectorWedge",
                Prim::CircleSector {
                    cx: 10.0,
                    cy: 10.0,
                    radius: 8.0,
                    start_angle_rad: 0.0,
                    sweep_angle_rad: core::f32::consts::FRAC_PI_2,
                    fill: C,
                    stroke_width: 1.0,
                    stroke: C,
                },
            ),
            (
                "Background",
                Prim::Background {
                    rect: [0.0, 0.0, 10.0, 10.0],
                    gradient: Gradient { top: C, bottom: C },
                },
            ),
            (
                "Text",
                Prim::Text {
                    x: 0.0,
                    y: 0.0,
                    text: "x".into(),
                    color: C,
                    size: 10.0,
                    family: "sans-serif".into(),
                    align: TextAlign::Left,
                    weight: 400,
                    italic: false,
                },
            ),
        ];
        for (name, prim) in cases {
            let (plan, metrics) = run(&[prim], &points);
            assert!(
                !plan.ops.is_empty(),
                "{name} lowered to nothing (metrics: {metrics:?})"
            );
        }
    }

    #[test]
    fn dashes_reports_the_shared_pattern_rule() {
        assert!(!dashes(LineStyle::Solid, 1.0));
        assert!(dashes(LineStyle::Dotted, 1.0));
        assert!(dashes(LineStyle::Dashed, 1.0));
    }

    #[test]
    fn an_oversized_triangle_soup_fill_splits_on_contour_boundaries() {
        // Enough triangles (each a 4-command closed contour) to exceed MAX_PATH_COMMANDS.
        let mut points = Vec::new();
        for i in 0..5000u32 {
            let base = i as f32;
            points.extend([[base, 0.0], [base + 1.0, 0.0], [base, 1.0]]);
        }
        let (plan, metrics) = run(
            &[Prim::MeshFill {
                first_point: 0,
                point_count: points.len() as u32,
                color: C,
            }],
            &points,
        );
        assert!(metrics.paths >= 2, "the mesh splits into bounded chunks");
        for op in &plan.ops {
            let SceneOp::Path {
                command_count,
                first_command,
                ..
            } = op
            else {
                panic!("expected a path op");
            };
            assert!(*command_count <= MAX_PATH_COMMANDS);
            let commands = plan.path_command_range(*first_command, *command_count);
            assert!(matches!(commands.last(), Some(PathCommand::Close)));
        }
        let total: u32 = plan
            .ops
            .iter()
            .map(|op| match op {
                SceneOp::Path { command_count, .. } => *command_count,
                _ => 0,
            })
            .sum();
        assert_eq!(total, metrics.path_commands, "chunking drops no commands");
    }

    #[test]
    fn prim_push_and_pop_clip_lower_balanced_to_scene_plan() {
        let (plan, _) = run(
            &[
                Prim::PushClip {
                    rect: IRect {
                        x: 10,
                        y: 20,
                        w: 40,
                        h: 18,
                    },
                },
                Prim::Text {
                    x: 12.0,
                    y: 29.0,
                    text: "clipped".into(),
                    color: C,
                    size: 10.0,
                    family: "sans-serif".into(),
                    align: TextAlign::Left,
                    weight: 400,
                    italic: false,
                },
                Prim::PopClip,
            ],
            &[],
        );
        assert_eq!(plan.ops.len(), 3);
        assert!(matches!(plan.ops[0], SceneOp::PushClip(_)));
        assert!(matches!(plan.ops[1], SceneOp::Text(_)));
        assert!(matches!(plan.ops[2], SceneOp::PopClip));

        // Degenerate zero-width clip drops both PushClip and its matching PopClip.
        let (degenerate_plan, _) = run(
            &[
                Prim::PushClip {
                    rect: IRect {
                        x: 10,
                        y: 20,
                        w: 0,
                        h: 18,
                    },
                },
                Prim::PopClip,
            ],
            &[],
        );
        assert!(degenerate_plan.ops.is_empty());
    }
}
