//! Per-kind series geometry builders (grid, candles, bars, histogram, line, baseline,
//! price lines, markers, last-value line and pulse) emitting backend-neutral prims.

use super::*;
use aeris_charts_core::TimePointIndex;
use aeris_charts_indicators::study_annotations::{StudyAnnotations, StudyMarkerKind};

/// The two-triangle/shaft arrow shared by ordinary series markers and structural swings.
fn push_marker_arrow(
    out: &mut Vec<Prim>,
    x: f32,
    y: f32,
    size: f64,
    hpr: f64,
    up: bool,
    color: Color,
) {
    let arrow_size = marker_shape_size(size, 1.0);
    let half_arrow = (((arrow_size - 1.0) * 0.5) * hpr) as f32;
    let base_size = ceiled_odd(size / 2.0);
    let half_base = (((base_size - 1.0) * 0.5) * hpr) as f32;
    out.push(Prim::Triangle {
        a: [x, y + if up { -half_arrow } else { half_arrow }],
        b: [x - half_arrow, y],
        c: [x + half_arrow, y],
        color,
    });
    out.push(Prim::RoundRect {
        x: x - half_base,
        y: if up { y } else { y - half_arrow },
        w: half_base * 2.0,
        h: half_arrow,
        radii: [0.0; 4],
        fill: color,
        border_width: 0.0,
        border_color: color,
    });
}

/// Shared visible price-glyph placement for structural annotations and custom study plots.
/// `direction` offsets a swing arrow away from its price; `None` stays at the exact price.
fn study_price_marker_center(
    x: i32,
    price_y: i32,
    size: f64,
    ratios: (f64, f64),
    direction: Option<bool>,
    bounds: (i32, i32, i32),
) -> Option<[f32; 2]> {
    let (hpr, vpr) = ratios;
    let (width, top, bottom) = bounds;
    let half = marker_shape_size(size, 1.0) * hpr * 0.5;
    let y = price_y as f64
        + match direction {
            Some(true) => size * vpr * 0.6,
            Some(false) => -size * vpr * 0.6,
            None => 0.0,
        };
    (x as f64 - half >= 0.0
        && x as f64 + half <= width as f64
        && y - half >= top as f64
        && y + half < bottom as f64)
        .then_some([x as f32, y as f32])
}

/// Emit a polyline stroke. A solid style emits a single `Polyline` prim (the backends expand
/// `line_type` themselves, as before). Any dashed style is expanded with `line_type` and split
/// into solid dash sub-segments here in the frame builder — reference `setLineDash` semantics on the
/// device-px path (draw-line.ts `getDashPattern`). The GPU executors split dashed `Polyline`
/// prims with the same `dash_split`; pre-splitting engine-owned strokes here also keeps
/// Canvas2D on identical solid runs instead of the platform `setLineDash`.
#[allow(clippy::too_many_arguments)]
pub(super) fn push_line_stroke(
    out: &mut Vec<Prim>,
    points: &mut Vec<[f32; 2]>,
    window: &[[f32; 2]],
    width: f32,
    style: LineStyle,
    line_type: LineType,
    color: Color,
) {
    let pattern = style.dash_pattern(width);
    if pattern.is_empty() {
        let first = points.len() as u32;
        points.extend_from_slice(window);
        out.push(Prim::Polyline {
            first_point: first,
            point_count: window.len() as u32,
            width,
            style: LineStyle::Solid,
            line_type,
            color,
        });
        return;
    }
    let device: Vec<LinePoint> = window
        .iter()
        .map(|p| LinePoint {
            x: p[0] as f64,
            y: p[1] as f64,
        })
        .collect();
    let expanded = expand_line(&device, line_type);
    let pattern: Vec<f64> = pattern.iter().map(|&len| len as f64).collect();
    for run in dash_split(&expanded, &pattern) {
        let first = points.len() as u32;
        points.extend(run.iter().map(|p| [p.x as f32, p.y as f32]));
        out.push(Prim::Polyline {
            first_point: first,
            point_count: run.len() as u32,
            width,
            style: LineStyle::Solid,
            line_type: LineType::Simple,
            color,
        });
    }
}

/// Per-point-color stroke runs over a resolved per-point color list, porting reference walkLine's
/// style splitting (renderers/walk-line.ts): the segment from point `i` to `i+1` takes
/// `colors[i]` — `changeStyle` strokes the accumulated old-style path up to and including the
/// point where the new style first appears, so a point's color governs the segment leaving it,
/// and the last point's color shows only in its point marker. Yields `(start, end)` as an
/// exclusive point range plus the run color; adjacent runs share their boundary point, keeping
/// the path continuous.
/// One sample of the last-price pulse: ring radius (CSS px) with its fill and outline alphas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PulseStage {
    pub radius: f64,
    pub fill_alpha: f64,
    pub stroke_alpha: f64,
}

/// Reference last-price animation (series-last-price-animation-pane-view.ts): a 2.6 s cycle in
/// three stages. The ring grows 4→10 px while its fill fades out and its outline brightens, then
/// grows 10→14 px while the outline fades, then rests with nothing but the center point. Stage
/// boundaries are continuous and each cycle ends at rest, so the ring never visibly snaps back.
pub(crate) fn last_price_pulse_stage(animation_ms: f64) -> PulseStage {
    /// One stage over `[start, end]` of the cycle; each field interpolates from `.0` to `.1`.
    struct Span {
        start: f64,
        end: f64,
        radius: (f64, f64),
        fill_alpha: (f64, f64),
        stroke_alpha: (f64, f64),
    }
    const PERIOD_MS: f64 = 2600.0;
    const STAGES: [Span; 3] = [
        Span {
            start: 0.0,
            end: 0.25,
            radius: (4.0, 10.0),
            fill_alpha: (0.25, 0.0),
            stroke_alpha: (0.4, 0.8),
        },
        Span {
            start: 0.25,
            end: 0.525,
            radius: (10.0, 14.0),
            fill_alpha: (0.0, 0.0),
            stroke_alpha: (0.8, 0.0),
        },
        Span {
            start: 0.525,
            end: 1.0,
            radius: (14.0, 14.0),
            fill_alpha: (0.0, 0.0),
            stroke_alpha: (0.0, 0.0),
        },
    ];
    let phase = animation_ms.rem_euclid(PERIOD_MS) / PERIOD_MS;
    let span = STAGES
        .iter()
        .find(|span| phase <= span.end)
        .unwrap_or(&STAGES[2]);
    let t = ((phase - span.start) / (span.end - span.start)).clamp(0.0, 1.0);
    let lerp = |(from, to): (f64, f64)| from + (to - from) * t;
    PulseStage {
        radius: lerp(span.radius),
        fill_alpha: lerp(span.fill_alpha),
        stroke_alpha: lerp(span.stroke_alpha),
    }
}

fn color_runs(colors: &[Color], break_on_change: bool) -> Vec<(usize, usize, Color)> {
    let n = colors.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return vec![(0, 1, colors[0])];
    }
    let mut out = Vec::new();
    let mut run_start = 0usize;
    if break_on_change {
        for i in 1..n {
            if colors[i] != colors[run_start] {
                out.push((run_start, i, colors[run_start]));
                run_start = i;
            }
        }
        out.push((run_start, n, colors[run_start]));
        return out;
    }
    for i in 1..n {
        if i == n - 1 || colors[i] != colors[run_start] {
            out.push((run_start, i + 1, colors[run_start]));
            run_start = i;
        }
    }
    out
}

/// Partition an ordered list of visible output rows into contiguous index ranges whenever any
/// timestamp in `break_times` (sorted UTC seconds) falls in `(prev_time, curr_time]`.
fn split_segment_ranges(
    rows: &[usize],
    times: Option<&[i64]>,
    break_times: &[i64],
) -> Vec<(usize, usize)> {
    if rows.is_empty() {
        return Vec::new();
    }
    let Some(times) = times else {
        return vec![(0, rows.len())];
    };
    if break_times.is_empty() || rows.len() < 2 {
        return vec![(0, rows.len())];
    }
    let mut ranges = Vec::new();
    let mut start = 0usize;
    let mut prev_t = times[rows[0]];
    let mut break_ptr = break_times.partition_point(|&t| t <= prev_t);
    for (i, &row) in rows.iter().enumerate().skip(1) {
        let curr_t = times[row];
        while break_ptr < break_times.len() && break_times[break_ptr] <= prev_t {
            break_ptr += 1;
        }
        if break_times.get(break_ptr).is_some_and(|&t| t <= curr_t) {
            ranges.push((start, i));
            start = i;
            while break_ptr < break_times.len() && break_times[break_ptr] <= curr_t {
                break_ptr += 1;
            }
        }
        prev_t = curr_t;
    }
    ranges.push((start, rows.len()));
    ranges
}

#[derive(Clone, Copy)]
struct BandPair {
    upper_pt: [f32; 2],
    lower_pt: [f32; 2],
    upper_price: f64,
    lower_price: f64,
    time: Option<i64>,
}

fn push_band_fill_run(
    out: &mut Vec<Prim>,
    points: &mut Vec<[f32; 2]>,
    upper: &[[f32; 2]],
    lower: &[[f32; 2]],
    fill: Color,
) {
    if upper.len() < 2 || upper.len() != lower.len() {
        return;
    }
    let upper_first = points.len() as u32;
    points.extend_from_slice(upper);
    let lower_first = points.len() as u32;
    points.extend_from_slice(lower);
    out.push(Prim::BandFill {
        line_type: LineType::Simple,
        upper_first,
        lower_first,
        point_count: upper.len() as u32,
        fill,
    });
}

fn emit_directional_band_fill(
    out: &mut Vec<Prim>,
    points: &mut Vec<[f32; 2]>,
    pairs: &[BandPair],
    bullish: Color,
    bearish: Color,
) {
    if pairs.len() < 2 {
        return;
    }
    let mut cur_upper: Vec<[f32; 2]> = Vec::new();
    let mut cur_lower: Vec<[f32; 2]> = Vec::new();
    let mut cur_side: Option<bool> = None;

    let flush = |out: &mut Vec<Prim>,
                 points: &mut Vec<[f32; 2]>,
                 u: &mut Vec<[f32; 2]>,
                 l: &mut Vec<[f32; 2]>,
                 side: &mut Option<bool>| {
        if let Some(is_bull) = side.take() {
            push_band_fill_run(out, points, u, l, if is_bull { bullish } else { bearish });
        }
        u.clear();
        l.clear();
    };

    for seg in pairs.windows(2) {
        let m0 = seg[0];
        let m1 = seg[1];
        let d0 = m0.upper_price - m0.lower_price;
        let d1 = m1.upper_price - m1.lower_price;
        let bull0 = d0 >= 0.0;
        let bull1 = d1 >= 0.0;
        if bull0 == bull1 || (d0 - d1).abs() <= 1e-12 {
            if cur_side.is_some_and(|s| s != bull0) {
                flush(out, points, &mut cur_upper, &mut cur_lower, &mut cur_side);
            }
            if cur_upper.is_empty() {
                cur_upper.push(m0.upper_pt);
                cur_lower.push(m0.lower_pt);
                cur_side = Some(bull0);
            }
            cur_upper.push(m1.upper_pt);
            cur_lower.push(m1.lower_pt);
        } else {
            let t = (d0 / (d0 - d1)).clamp(0.0, 1.0) as f32;
            let cross = [
                m0.upper_pt[0] + (m1.upper_pt[0] - m0.upper_pt[0]) * t,
                m0.upper_pt[1] + (m1.upper_pt[1] - m0.upper_pt[1]) * t,
            ];
            if cur_side.is_some_and(|s| s != bull0) {
                flush(out, points, &mut cur_upper, &mut cur_lower, &mut cur_side);
            }
            if cur_upper.is_empty() {
                cur_upper.push(m0.upper_pt);
                cur_lower.push(m0.lower_pt);
                cur_side = Some(bull0);
            }
            cur_upper.push(cross);
            cur_lower.push(cross);
            flush(out, points, &mut cur_upper, &mut cur_lower, &mut cur_side);

            cur_upper.push(cross);
            cur_lower.push(cross);
            cur_upper.push(m1.upper_pt);
            cur_lower.push(m1.lower_pt);
            cur_side = Some(bull1);
        }
    }
    flush(out, points, &mut cur_upper, &mut cur_lower, &mut cur_side);
}

/// Up (`close >= open`) or down for the bar at `index`; `None` for a missing or whitespace row.
fn bar_direction(plot: PlotListView<'_>, index: TimePointIndex) -> Option<bool> {
    let row = plot.search(index, MismatchDirection::None)?;
    if plot.is_whitespace_row(row) {
        return None;
    }
    let close = plot.value_at(row, PlotValueIndex::Close);
    let open = plot.value_at(row, PlotValueIndex::Open);
    (close.is_finite() && open.is_finite()).then_some(close >= open)
}

/// reference data-item color (series-bar-colorer.ts Histogram arm): a per-point `color` wins
/// over both the series `color` and the up/down volume tint. A slot no presented bar covers
/// carries no direction, so an up/down column there falls back to its solid color.
fn histogram_column_color(
    point_color: Option<u32>,
    updown: Option<(Color, Color)>,
    direction: impl FnOnce() -> Option<bool>,
    solid: Color,
) -> Color {
    if let Some(color) = point_color {
        return Color(color);
    }
    let Some((up, down)) = updown else {
        return solid;
    };
    match direction() {
        Some(true) => up,
        Some(false) => down,
        None => solid,
    }
}

/// The up and down column colors of an up/down histogram: the series' own up/down colors when
/// set, else the theme's volume tint. `None` for a single-color histogram.
fn histogram_updown_colors(
    series: &crate::SeriesEntry,
    market: MarketColors,
) -> Option<(Color, Color)> {
    series.histogram_updown.then(|| {
        let parse = |css: &Option<String>, fallback| {
            css.as_deref()
                .and_then(Color::parse_css)
                .unwrap_or(fallback)
        };
        (
            parse(&series.up_color, market.volume_up()),
            parse(&series.down_color, market.volume_down()),
        )
    })
}

/// Delta columns fill half the bar spacing, leaving an equal gap between neighbors.
const DELTA_COLUMN_WIDTH_RATIO: f64 = 0.5;

/// A delta column's direction is the sign of its own value; NaN carries none.
fn delta_direction(value: f64) -> Option<bool> {
    (!value.is_nan()).then_some(value >= 0.0)
}

fn histogram_solid_color(stroke: Color, market: MarketColors) -> Color {
    if stroke != LINE {
        stroke
    } else {
        market.volume_up()
    }
}

fn mix_area_brush_color(low: Color, high: Color, amount: f64) -> Color {
    let t = amount.clamp(0.0, 1.0);
    let channel = |a: u8, b: u8| (a as f64 + (b as f64 - a as f64) * t).round() as u8;
    Color::rgba(
        channel(low.r(), high.r()),
        channel(low.g(), high.g()),
        channel(low.b(), high.b()),
        channel(low.a(), high.a()),
    )
}

fn area_brush_style_for(brush: &crate::AreaBrushState, logical: i64) -> crate::BrushStyle {
    brush
        .ranges
        .iter()
        .find(|range| {
            let start = range.from.min(range.to);
            let end = range.from.max(range.to);
            logical as f64 >= start && (logical as f64) < end
        })
        .map_or(brush.outside, |range| range.style)
}

#[allow(clippy::too_many_arguments)]
fn push_area_brush_fill(
    out: &mut Vec<Prim>,
    points: &mut Vec<[f32; 2]>,
    run: &[[f32; 2]],
    style: crate::BrushStyle,
    base_y: f64,
    global_top: f64,
    global_span: f64,
    vpr: f64,
    line_type: LineType,
) {
    if run.len() < 2 {
        return;
    }
    let run_top = run
        .iter()
        .map(|point| point[1] as f64 / vpr)
        .fold(base_y, f64::min);
    let run_bottom = run
        .iter()
        .map(|point| point[1] as f64 / vpr)
        .fold(base_y, f64::max);
    let first_point = points.len() as u32;
    points.extend_from_slice(run);
    out.push(Prim::AreaFill {
        first_point,
        point_count: run.len() as u32,
        base_y: (base_y * vpr) as f32,
        line_type,
        gradient: Gradient {
            top: mix_area_brush_color(
                style.top_color,
                style.bottom_color,
                (run_top - global_top) / global_span,
            ),
            bottom: mix_area_brush_color(
                style.top_color,
                style.bottom_color,
                (run_bottom - global_top) / global_span,
            ),
        },
    });
}

impl ChartEngine {
    /// Paint confirmed study annotations into the anchor series' ordered geometry layer.
    /// Rows are source-series rows, not LOD rows: sparse time mappings remain exact. The caller
    /// owns confirmation-time gating and invalidation; this painter only projects visible geometry.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build_study_annotations_frame(
        &self,
        anchor: SeriesId,
        source: SeriesId,
        annotations: &StudyAnnotations,
        from: i64,
        to: i64,
        width: i32,
        hpr: f64,
        vpr: f64,
        out: &mut Vec<Prim>,
    ) {
        let Some(series) = self
            .series
            .iter()
            .find(|s| s.id == anchor && s.visible && !s.removed)
        else {
            return;
        };
        let Some(pane) = self.panes.get(series.pane_index) else {
            return;
        };
        let scale = pane_scale(pane, series_scale_target(series));
        let Some(base) = self.series_base_value(source, from) else {
            return;
        };
        if scale.is_empty() || from > to || width <= 0 {
            return;
        }
        let plot = self.data.plot(source);
        let visible_rows = plot.visible_rows(from, to);
        let top = (pane.top * vpr).round() as i32;
        let bottom = ((pane.top + pane.height) * vpr).round() as i32;
        if bottom <= top {
            return;
        }
        let market = self.market_colors();
        let up_color = verbatim_color(&series.up_color, market.up);
        let down_color = verbatim_color(&series.down_color, market.down);
        let x_for_row = |row: usize| -> Option<i32> {
            let logical = plot.index_at(row)?;
            Some((self.time_scale.index_to_coordinate(logical) * hpr).round() as i32)
        };
        let y_for_price = |price: f64| -> Option<i32> {
            let y = scale.price_to_coordinate(price, base) * vpr;
            y.is_finite().then(|| y.round() as i32)
        };
        annotations.visit_visible_markers(visible_rows.start, visible_rows.end, |marker| {
            let up = match marker.kind {
                StudyMarkerKind::SwingHigh => false,
                StudyMarkerKind::SwingLow => true,
            };
            if plot
                .index_at(marker.row)
                .is_none_or(|index| index < from || index > to)
            {
                return;
            }
            let (Some(x), Some(y)) = (x_for_row(marker.row), y_for_price(marker.price)) else {
                return;
            };
            let size = marker_envelope_size(self.time_scale.bar_spacing());
            let Some([x, glyph_y]) =
                study_price_marker_center(x, y, size, (hpr, vpr), Some(up), (width, top, bottom))
            else {
                return;
            };
            push_marker_arrow(
                out,
                x,
                glyph_y,
                size,
                hpr,
                up,
                if up { up_color } else { down_color },
            );
        });
    }

    /// A custom Marker output is still a canonical scalar series; only its paint differs.
    /// Walk exact visible rows rather than LOD line points so gaps and marker prices survive.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_custom_marker_plot_frame(
        &self,
        rs: ResolvedSeries,
        from: i64,
        to: i64,
        width: i32,
        hpr: f64,
        vpr: f64,
        out: &mut Vec<Prim>,
        scale: &aeris_charts_core::scale::price_scale_core::PriceScaleCore,
    ) {
        if scale.is_empty() || from > to {
            return;
        }
        let plot = self.data.plot(rs.id);
        let pane = &self.panes[rs.pane.expect("visible series pane")];
        let top = (pane.top * vpr).round() as i32;
        let bottom = ((pane.top + pane.height) * vpr).round() as i32;
        let size = marker_envelope_size(self.time_scale.bar_spacing());
        let radius = (marker_shape_size(size, 1.0) * hpr * 0.5) as f32;
        let offset = i64::from(rs.bar_offset);
        for row in plot.visible_rows(from.saturating_sub(offset), to.saturating_sub(offset)) {
            if plot.is_whitespace_row(row) {
                continue;
            }
            let price = plot.value_at(row, PlotValueIndex::Close);
            let y = scale.price_to_coordinate(price, rs.base_value) * vpr;
            if !y.is_finite() {
                continue;
            }
            let x = (self.time_scale.index_to_coordinate(
                plot.index_at(row).expect("visible marker row index") + offset,
            ) * hpr)
                .round() as i32;
            let Some([cx, cy]) = study_price_marker_center(
                x,
                y.round() as i32,
                size,
                (hpr, vpr),
                None,
                (width, top, bottom),
            ) else {
                continue;
            };
            out.push(Prim::Circle {
                cx,
                cy,
                radius,
                fill: rs.color,
                stroke_width: 0.0,
                stroke: rs.color,
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_grid_frame(
        &self,
        out: &mut Vec<Prim>,
        marks: &[(i64, u8)],
        from: i64,
        to: i64,
        width: i32,
        top: i32,
        height: i32,
        hpr: f64,
        vpr: f64,
        scale: &aeris_charts_core::scale::price_scale_core::PriceScaleCore,
        tick_base: i64,
    ) {
        let grid = &self.options.get().grid;
        let vert = css_color(&grid.vert_lines.color, GRID);
        let horz = css_color(&grid.horz_lines.color, GRID);
        // reference lineStyle (0 solid … 4 sparse-dotted); the backends expand dash patterns into
        // segment rects identically.
        let vert_style = crate::line_style_from_u8(grid.vert_lines.style);
        let horz_style = crate::line_style_from_u8(grid.horz_lines.style);
        let lw = 1f64.max(hpr.floor()) as i32;
        if grid.vert_lines.visible {
            for &(idx, _) in marks {
                if idx >= from && idx <= to {
                    out.push(Prim::VLine {
                        x: (self.time_scale.index_to_coordinate(idx) * hpr).round() as i32,
                        y0: top - lw,
                        y1: top + height + lw,
                        width: lw,
                        style: vert_style,
                        color: vert,
                    });
                }
            }
        }
        if grid.horz_lines.visible {
            for mark in scale.build_tick_marks(tick_base, 0.0) {
                out.push(Prim::HLine {
                    y: (mark.coord * vpr).round() as i32,
                    x0: -lw,
                    x1: width + lw,
                    width: lw,
                    style: horz_style,
                    color: horz,
                });
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn build_price_action_frame(
        &self,
        rs: ResolvedSeries,
        from: i64,
        to: i64,
        hpr: f64,
        vpr: f64,
        out: &mut Vec<Prim>,
        scale: &aeris_charts_core::scale::price_scale_core::PriceScaleCore,
    ) -> bool {
        let Some(options) = self.synthetic_bar_options(rs.id) else {
            return false;
        };
        if !matches!(
            options,
            crate::SyntheticBarOptions::Kagi { .. }
                | crate::SyntheticBarOptions::PointAndFigure { .. }
        ) {
            return false;
        }
        let mut work = conflation::DensityWork::default();
        let visible = visible_ohlc_with_work(
            self.data.plot(rs.id),
            from,
            to,
            self.time_scale.bar_spacing(),
            hpr,
            |index| self.time_scale.index_to_coordinate(index) * hpr,
            &mut work,
        );
        self.record_lod_work(
            work.selected_level,
            work.summary_nodes,
            work.raw_rows,
            work.candidates,
        );
        match options {
            crate::SyntheticBarOptions::Kagi { .. } => {
                // Yang (thick, up color) and yin (thin, down color) follow the engine-owned
                // shoulder/waist state; a vertical that crosses its reference switches there. A
                // conflated bucket uses the state of its last row, which owns the close.
                let base_width = (rs.line_width * hpr).round().max(1.0) as i32;
                let style_for = |yang: bool| {
                    if yang {
                        (base_width.saturating_mul(2), rs.up)
                    } else {
                        (base_width, rs.down)
                    }
                };
                let y_at = |price: f64| {
                    (scale.price_to_coordinate(price, rs.base_value) * vpr).round() as i32
                };
                let mut previous_x: Option<i32> = None;
                for bar in visible {
                    let line = self.synthetic_kagi_line(rs.id, bar.source_row).unwrap_or(
                        crate::KagiLine {
                            yang_at_open: bar.close >= bar.open,
                            reference: None,
                        },
                    );
                    let x = bar.x_px.round() as i32;
                    let open_y = y_at(bar.open);
                    let close_y = y_at(bar.close);
                    let (open_width, open_color) = style_for(line.yang_at_open);
                    if let Some(previous_x) = previous_x {
                        out.push(Prim::HLine {
                            y: open_y,
                            x0: previous_x.min(x),
                            x1: previous_x.max(x),
                            width: open_width,
                            style: LineStyle::Solid,
                            color: open_color,
                        });
                    }
                    let switch_y = line.switch_price(bar.open, bar.close).map(y_at);
                    let first_end = switch_y.unwrap_or(close_y);
                    out.push(Prim::VLine {
                        x,
                        y0: open_y.min(first_end),
                        y1: open_y.max(first_end),
                        width: open_width,
                        style: LineStyle::Solid,
                        color: open_color,
                    });
                    if let Some(switch_y) = switch_y {
                        let (width, color) = style_for(!line.yang_at_open);
                        out.push(Prim::VLine {
                            x,
                            y0: switch_y.min(close_y),
                            y1: switch_y.max(close_y),
                            width,
                            style: LineStyle::Solid,
                            color,
                        });
                    }
                    previous_x = Some(x);
                }
            }
            crate::SyntheticBarOptions::PointAndFigure { box_size, .. } => {
                const MAX_VISIBLE_GLYPHS: usize = 4_096;
                let font_size = self
                    .options
                    .get()
                    .layout
                    .font_size
                    .min(self.time_scale.bar_spacing() * 0.75)
                    .max(1.0);
                let mut glyphs = 0usize;
                for bar in visible {
                    let rising = bar.close >= bar.open;
                    let color = if rising { rs.up } else { rs.down };
                    let boxes = ((bar.close - bar.open).abs() / box_size).round() as usize + 1;
                    if font_size < 6.0 || glyphs.saturating_add(boxes) > MAX_VISIBLE_GLYPHS {
                        let y0 = (scale.price_to_coordinate(bar.open, rs.base_value) * vpr).round()
                            as i32;
                        let y1 = (scale.price_to_coordinate(bar.close, rs.base_value) * vpr).round()
                            as i32;
                        out.push(Prim::VLine {
                            x: bar.x_px.round() as i32,
                            y0: y0.min(y1),
                            y1: y0.max(y1),
                            width: (hpr * rs.line_width).round().max(1.0) as i32,
                            style: LineStyle::Solid,
                            color,
                        });
                        continue;
                    }
                    let step = if rising { box_size } else { -box_size };
                    for box_index in 0..boxes {
                        let price = bar.open + step * box_index as f64;
                        out.push(Prim::Text {
                            x: bar.x_px as f32,
                            y: (scale.price_to_coordinate(price, rs.base_value) * vpr) as f32,
                            text: if rising { "X" } else { "O" }.to_string(),
                            color,
                            size: (font_size * vpr) as f32,
                            family: self.options.get().layout.font_family.clone(),
                            align: TextAlign::Center,
                            weight: 600,
                            italic: false,
                        });
                    }
                    glyphs += boxes;
                }
            }
            _ => unreachable!("price-action branch filters synthetic options"),
        }
        true
    }

    #[allow(clippy::too_many_arguments)] // mirrors the reference renderer-data signature
    pub(super) fn build_candles_frame(
        &self,
        rs: ResolvedSeries,
        from: i64,
        to: i64,
        hpr: f64,
        vpr: f64,
        out: &mut Vec<Prim>,
        scale: &aeris_charts_core::scale::price_scale_core::PriceScaleCore,
    ) {
        if self.build_price_action_frame(rs, from, to, hpr, vpr, out, scale) {
            return;
        }
        let plot = self.data.plot(rs.id);
        let mut work = conflation::DensityWork::default();
        let visible = if rs.heikin_ashi {
            visible_ohlc_with_values(
                plot,
                from,
                to,
                self.time_scale.bar_spacing(),
                hpr,
                |index| self.time_scale.index_to_coordinate(index) * hpr,
                &mut work,
                true,
                |row| self.heikin_ashi_row(rs.id, row),
            )
        } else {
            visible_ohlc_with_work(
                plot,
                from,
                to,
                self.time_scale.bar_spacing(),
                hpr,
                |index| self.time_scale.index_to_coordinate(index) * hpr,
                &mut work,
            )
        };
        self.record_lod_work(
            work.selected_level,
            work.summary_nodes,
            work.raw_rows,
            work.candidates,
        );
        let point_colors = self.data.point_colors(rs.id);
        let (hollow_up, hollow_down) = rs.candle_body.hollow_sides();
        let items = visible
            .into_iter()
            .map(|bar| {
                let rising = bar.close >= bar.open;
                // reference data-item colors (series-bar-colorer.ts Candlestick arm): a per-point
                // override wins over the series' up/down resolution for its own channel.
                let point = |channel: PointColorChannel| {
                    point_colors
                        .and_then(|colors| colors.color(channel, bar.source_row))
                        .map(Color)
                };
                // A hollow direction leaves its body unfilled; its color still carries the
                // candle's frame and wick through the unset-color fallbacks above.
                let hollow = (rising && hollow_up) || (!rising && hollow_down);
                CandleItem {
                    x: bar.x_px / hpr,
                    open_y: scale.price_to_coordinate(bar.open, rs.base_value),
                    high_y: scale.price_to_coordinate(bar.high, rs.base_value),
                    low_y: scale.price_to_coordinate(bar.low, rs.base_value),
                    close_y: scale.price_to_coordinate(bar.close, rs.base_value),
                    body_color: point(PointColorChannel::Body).unwrap_or(if hollow {
                        Color::rgba(0, 0, 0, 0)
                    } else if rising {
                        rs.up
                    } else {
                        rs.down
                    }),
                    border_color: point(PointColorChannel::Border).unwrap_or(if rising {
                        rs.border_up
                    } else {
                        rs.border_down
                    }),
                    wick_color: point(PointColorChannel::Wick).unwrap_or(if rising {
                        rs.wick_up
                    } else {
                        rs.wick_down
                    }),
                }
            })
            .collect::<Vec<_>>();
        build_candles(
            &items,
            &CandlesParams {
                bar_spacing: self.time_scale.bar_spacing(),
                horizontal_pixel_ratio: hpr,
                vertical_pixel_ratio: vpr,
                wick_visible: rs.wick_visible,
                // A hollow body is only visible through its frame, so the border stays on.
                border_visible: rs.border_visible || rs.candle_body.has_hollow_side(),
            },
            out,
        );
    }

    #[allow(clippy::too_many_arguments)] // mirrors the reference renderer-data signature
    pub(super) fn build_bars_frame(
        &self,
        rs: ResolvedSeries,
        from: i64,
        to: i64,
        hpr: f64,
        vpr: f64,
        out: &mut Vec<Prim>,
        scale: &aeris_charts_core::scale::price_scale_core::PriceScaleCore,
    ) {
        if self.build_price_action_frame(rs, from, to, hpr, vpr, out, scale) {
            return;
        }
        let plot = self.data.plot(rs.id);
        let mut work = conflation::DensityWork::default();
        let visible = visible_ohlc_with_work(
            plot,
            from,
            to,
            self.time_scale.bar_spacing(),
            hpr,
            |index| self.time_scale.index_to_coordinate(index) * hpr,
            &mut work,
        );
        self.record_lod_work(
            work.selected_level,
            work.summary_nodes,
            work.raw_rows,
            work.candidates,
        );
        let point_colors = self.data.point_colors(rs.id);
        let items = visible
            .into_iter()
            .map(|bar| BarItem {
                x: bar.x_px / hpr,
                open_y: scale.price_to_coordinate(bar.open, rs.base_value),
                high_y: scale.price_to_coordinate(bar.high, rs.base_value),
                low_y: scale.price_to_coordinate(bar.low, rs.base_value),
                close_y: scale.price_to_coordinate(bar.close, rs.base_value),
                // reference data-item color (series-bar-colorer.ts Bar arm): a per-point `color`
                // overrides the bar's up/down body color.
                color: point_colors
                    .and_then(|colors| colors.color(PointColorChannel::Body, bar.source_row))
                    .map(Color)
                    .unwrap_or(if bar.close >= bar.open {
                        rs.up
                    } else {
                        rs.down
                    }),
            })
            .collect::<Vec<_>>();
        build_bars(
            &items,
            &BarsParams {
                bar_spacing: self.time_scale.bar_spacing(),
                default_bar_spacing: self.time_scale.options().bar_spacing,
                horizontal_pixel_ratio: hpr,
                vertical_pixel_ratio: vpr,
                open_visible: rs.open_visible,
                close_visible: rs.close_visible,
                thin_bars: rs.thin_bars,
            },
            out,
        );
    }

    /// Series whose bars supply the up/down histogram `histogram`'s per-bar direction, in the
    /// order they are asked: the candle or bar source a Volume indicator's columns were computed
    /// from, so the columns follow those bars even while the primary is presented as whitespace;
    /// the primary series (the first visible, non-removed entry, mirroring the reference volume
    /// tint); and a footprint on its pane, which presents the bars wherever the primary row is
    /// whitespace.
    pub(super) fn volume_direction_sources(&self, histogram: SeriesId) -> [Option<SeriesId>; 3] {
        let source_bars = self
            .indicators
            .iter()
            .find(|binding| {
                matches!(binding.kind, crate::IndicatorKind::Volume { .. })
                    && binding.outputs.first() == Some(&histogram)
            })
            .map(|binding| binding.source)
            .filter(|&source| {
                self.series_entry(source).is_some_and(|series| {
                    matches!(
                        series.kind,
                        SeriesKind::Candlestick | SeriesKind::Bar | SeriesKind::Tpo
                    )
                })
            });
        let Some(primary) = self.primary_series() else {
            return [source_bars, None, None];
        };
        let footprint = self.series.iter().find(|s| {
            !s.removed
                && s.visible
                && s.kind == SeriesKind::Footprint
                && s.pane_index == primary.pane_index
        });
        [source_bars, Some(primary.id), footprint.map(|s| s.id)]
    }

    /// The color a histogram series draws its column at `index` with; `None` for another series
    /// kind or a missing or whitespace row.
    pub(crate) fn histogram_column_color_at(
        &self,
        id: SeriesId,
        index: TimePointIndex,
    ) -> Option<Color> {
        let series = self
            .series_entry(id)
            .filter(|series| series.kind == SeriesKind::Histogram)?;
        let plot = self.data.plot(id);
        let row = plot
            .search(index, MismatchDirection::None)
            .filter(|&row| !plot.is_whitespace_row(row))?;
        let sources = self.volume_direction_sources(id);
        let delta = self.delta_histogram_colors(series);
        let market = self.market_colors();
        Some(histogram_column_color(
            self.data
                .point_colors(id)
                .and_then(|colors| colors.color(PointColorChannel::Body, row)),
            delta.or_else(|| histogram_updown_colors(series, market)),
            || {
                if delta.is_some() {
                    return delta_direction(plot.value_at(row, PlotValueIndex::Close));
                }
                sources
                    .into_iter()
                    .flatten()
                    .find_map(|source| bar_direction(self.data.plot(source), index))
            },
            histogram_solid_color(
                series_stroke_color(series, market, self.surface_theme()),
                market,
            ),
        ))
    }

    /// A delta histogram's positive and negative column colors: the pinned up/down colors, else
    /// the painted theme's bullish/bearish tokens. `None` for every other histogram.
    pub(crate) fn delta_histogram_colors(
        &self,
        series: &crate::SeriesEntry,
    ) -> Option<(Color, Color)> {
        series.delta_histogram.then(|| {
            let MarketColors { up, down } = self.market_colors();
            (
                verbatim_color(&series.up_color, up),
                verbatim_color(&series.down_color, down),
            )
        })
    }

    /// The delta zero line: the theme's muted foreground at half strength, so it reads above the
    /// border-colored grid line that usually also sits at zero.
    pub(crate) fn delta_zero_line_color(&self) -> Color {
        let muted = Color::parse_css(&self.options.get().layout.muted_text_color)
            .unwrap_or(Color::rgb(0x94, 0x94, 0x94));
        Color::rgba(muted.r(), muted.g(), muted.b(), muted.a() / 2)
    }

    #[allow(clippy::too_many_arguments)] // mirrors the reference renderer-data signature
    pub(super) fn build_histogram_frame(
        &self,
        rs: ResolvedSeries,
        from: i64,
        to: i64,
        hpr: f64,
        vpr: f64,
        pane_w_px: i32,
        out: &mut Vec<Prim>,
        scale: &aeris_charts_core::scale::price_scale_core::PriceScaleCore,
    ) {
        let plot = self.data.plot(rs.id);
        let c = plot.column(PlotValueIndex::Close);
        // reference HistogramStyleOptions.base (histogram-renderer.ts): columns grow from this price
        // level (default 0).
        let base = scale.price_to_coordinate(rs.base, rs.base_value);
        let market = self.market_colors();
        let solid = histogram_solid_color(rs.color, market);
        let direction_plots = self
            .volume_direction_sources(rs.id)
            .map(|source| source.map(|id| self.data.plot(id)));
        let point_colors = self.data.point_colors(rs.id);
        let delta = self
            .series_entry(rs.id)
            .and_then(|series| self.delta_histogram_colors(series));
        let updown = delta.or_else(|| {
            self.series_entry(rs.id)
                .and_then(|series| histogram_updown_colors(series, market))
        });
        let mut work = conflation::DensityWork::default();
        let visible = visible_histogram_rows_with_work(
            plot,
            from,
            to,
            self.time_scale.bar_spacing(),
            hpr,
            |index| self.time_scale.index_to_coordinate(index) * hpr,
            &mut work,
        );
        self.record_lod_work(
            work.selected_level,
            work.summary_nodes,
            work.raw_rows,
            work.candidates,
        );
        let items = visible
            .into_iter()
            .map(|item| {
                let r = item.source_row;
                let color = histogram_column_color(
                    point_colors.and_then(|colors| colors.color(PointColorChannel::Body, r)),
                    updown,
                    || {
                        if delta.is_some() {
                            return delta_direction(c[r]);
                        }
                        let index = plot.index_at(r).expect("histogram row index");
                        direction_plots
                            .iter()
                            .flatten()
                            .find_map(|&source| bar_direction(source, index))
                    },
                    solid,
                );
                HistogramItem {
                    x: item.x_px / hpr,
                    y: scale.price_to_coordinate(c[r], rs.base_value),
                    time: item.geometry_time,
                    color,
                }
            })
            .collect::<Vec<_>>();
        if delta.is_some() && !items.is_empty() {
            let (y, h) = histogram_base_band(base, vpr);
            out.push(Prim::Rect {
                rect: IRect {
                    x: 0,
                    y,
                    w: pane_w_px,
                    h,
                },
                color: self.delta_zero_line_color(),
            });
        }
        build_histogram(
            &items,
            &HistogramParams {
                bar_spacing: self.time_scale.bar_spacing(),
                horizontal_pixel_ratio: hpr,
                vertical_pixel_ratio: vpr,
                histogram_base: base,
                column_width_ratio: delta.map(|_| DELTA_COLUMN_WIDTH_RATIO),
            },
            out,
        );
    }

    #[allow(clippy::too_many_arguments)] // mirrors the reference renderer-data signature
    pub(super) fn build_line_frame(
        &self,
        rs: ResolvedSeries,
        from: i64,
        to: i64,
        hpr: f64,
        vpr: f64,
        band_top: f64,
        band_bottom: f64,
        out: &mut Vec<Prim>,
        points: &mut Vec<[f32; 2]>,
        scale: &aeris_charts_core::scale::price_scale_core::PriceScaleCore,
    ) {
        let plot = self.data.plot(rs.id);
        let c = plot.column(PlotValueIndex::Close);
        let offset = i64::from(rs.bar_offset);
        let query_from = from.saturating_sub(offset);
        let query_to = to.saturating_sub(offset);
        let mut work = conflation::DensityWork::default();
        let rows = visible_line_rows_with_work(
            plot,
            query_from,
            query_to,
            self.time_scale.bar_spacing(),
            hpr,
            |index| self.time_scale.index_to_coordinate(index + offset) * hpr,
            &mut work,
        );
        self.record_lod_work(
            work.selected_level,
            work.summary_nodes,
            work.raw_rows,
            work.candidates,
        );
        let mut row_points: Vec<[f32; 2]> = Vec::with_capacity(rows.len());
        let mut row_logicals: Vec<i64> = Vec::with_capacity(rows.len());
        for &r in &rows {
            let displaced = plot.index_at(r).expect("line row index") + offset;
            row_logicals.push(displaced);
            row_points.push([
                (self.time_scale.index_to_coordinate(displaced) * hpr) as f32,
                (scale.price_to_coordinate(c[r], rs.base_value) * vpr) as f32,
            ]);
        }
        if row_points.is_empty() {
            return;
        }
        let first = points.len() as u32;
        points.extend_from_slice(&row_points);
        let count = row_points.len() as u32;
        // Already the rendered stroke (see `series_stroke_color`).
        let color = rs.color;
        let point_colors = self.data.point_colors(rs.id);
        let break_times = self.series_segment_break_times(rs.id);
        let series_times = self.data.series_data(rs.id).map(|(times, _)| times);
        // Generalized band & cloud fills (Bollinger, Keltner, Donchian, Opening Range, VWAP Bands,
        // and directional crossover-split Ichimoku Kumo). Pairs rows by displaced logical index so
        // bands with unequal warm-ups or bar displacement align point-for-point, and splits cleanly
        // across session/period boundaries.
        if let Some(spec) = self.band_fill_spec(rs.id)
            && let Some(lower_series) = self
                .series_entry(spec.companion)
                .filter(|series| series.visible && !series.removed)
        {
            let lower_plot = self.data.plot(spec.companion);
            let lower_close = lower_plot.column(PlotValueIndex::Close);
            let lower_offset = i64::from(lower_series.bar_offset);
            let mut work = conflation::DensityWork::default();
            let lower_rows = visible_line_rows_with_work(
                lower_plot,
                from.saturating_sub(lower_offset),
                to.saturating_sub(lower_offset),
                self.time_scale.bar_spacing(),
                hpr,
                |index| self.time_scale.index_to_coordinate(index + lower_offset) * hpr,
                &mut work,
            );
            self.record_lod_work(
                work.selected_level,
                work.summary_nodes,
                work.raw_rows,
                work.candidates,
            );
            let mut matched: Vec<BandPair> = Vec::with_capacity(rows.len().min(lower_rows.len()));
            let mut ui = 0usize;
            let mut li = 0usize;
            while ui < rows.len() && li < lower_rows.len() {
                let u_logical = row_logicals[ui];
                let l_row = lower_rows[li];
                let l_logical =
                    lower_plot.index_at(l_row).expect("lower-band row index") + lower_offset;
                if u_logical == l_logical {
                    let u_row = rows[ui];
                    matched.push(BandPair {
                        upper_pt: row_points[ui],
                        lower_pt: [
                            (self.time_scale.index_to_coordinate(l_logical) * hpr) as f32,
                            (scale.price_to_coordinate(lower_close[l_row], rs.base_value) * vpr)
                                as f32,
                        ],
                        upper_price: c[u_row],
                        lower_price: lower_close[l_row],
                        time: series_times.and_then(|times| times.get(u_row).copied()),
                    });
                    ui += 1;
                    li += 1;
                } else if u_logical < l_logical {
                    ui += 1;
                } else {
                    li += 1;
                }
            }
            if matched.len() >= 2 {
                // Split matched pairs on any session/period segment breaks.
                let mut sub_ranges: Vec<(usize, usize)> = Vec::new();
                if break_times.is_empty() {
                    sub_ranges.push((0, matched.len()));
                } else {
                    let mut start = 0usize;
                    let mut prev_t = matched[0].time;
                    let mut break_ptr = prev_t
                        .map(|t| break_times.partition_point(|&bt| bt <= t))
                        .unwrap_or(break_times.len());
                    for (idx, pair) in matched.iter().enumerate().skip(1) {
                        if let (Some(pt), Some(ct)) = (prev_t, pair.time) {
                            while break_ptr < break_times.len() && break_times[break_ptr] <= pt {
                                break_ptr += 1;
                            }
                            if break_times.get(break_ptr).is_some_and(|&bt| bt <= ct) {
                                sub_ranges.push((start, idx));
                                start = idx;
                                while break_ptr < break_times.len() && break_times[break_ptr] <= ct
                                {
                                    break_ptr += 1;
                                }
                            }
                        }
                        prev_t = pair.time;
                    }
                    sub_ranges.push((start, matched.len()));
                }
                for (sub_start, sub_end) in sub_ranges {
                    let slice = &matched[sub_start..sub_end];
                    if slice.len() < 2 {
                        continue;
                    }
                    match spec.mode {
                        crate::indicators::BandFillMode::Uniform { alpha } => {
                            let upper_pts: Vec<[f32; 2]> =
                                slice.iter().map(|p| p.upper_pt).collect();
                            let lower_pts: Vec<[f32; 2]> =
                                slice.iter().map(|p| p.lower_pt).collect();
                            push_band_fill_run(
                                out,
                                points,
                                &upper_pts,
                                &lower_pts,
                                Color::rgba(
                                    color.r(),
                                    color.g(),
                                    color.b(),
                                    (color.a() as f64 * alpha).round() as u8,
                                ),
                            );
                        }
                        crate::indicators::BandFillMode::Directional { bullish, bearish } => {
                            emit_directional_band_fill(out, points, slice, bullish, bearish);
                        }
                    }
                }
            }
        }
        // reference data-item colors (series-bar-colorer.ts Line/Area arms — area reads `lineColor`,
        // mapped onto the body channel): a per-point color governs the stroke segment leaving
        // its point and the point marker. Resolved per visible point, falling back to the
        // series stroke color. `None` when no visible point overrides — the single-prim path
        // below then stays byte-identical to a series without data-item colors.
        let resolved: Option<Vec<Color>> = rows
            .iter()
            .any(|&r| {
                point_colors
                    .and_then(|colors| colors.color(PointColorChannel::Body, r))
                    .is_some()
            })
            .then(|| {
                rows.iter()
                    .map(|&r| {
                        point_colors
                            .and_then(|colors| colors.color(PointColorChannel::Body, r))
                            .map(Color)
                            .unwrap_or(color)
                    })
                    .collect::<Vec<_>>()
            });
        let area_brush = (rs.kind == SeriesKind::Area)
            .then(|| {
                self.series_entry(rs.id)
                    .and_then(|series| series.area_brush.as_ref())
            })
            .flatten();
        if rs.kind == SeriesKind::Area {
            // reference `invertFilledArea` (area-renderer-base.ts): fill from the pane's top edge
            // down to the line instead of from the line down to the pane's bottom edge.
            let base_y = if rs.invert_filled_area {
                band_top
            } else {
                band_bottom
            };
            if let Some(brush) = area_brush {
                // Brush styling is transient presentation state on the ordinary Area series. Split
                // the fill only at actual style boundaries. Emitting every adjacent pair as a
                // separate translucent mesh makes their antialiased shared edges blend twice and
                // produces dark vertical seams at every bar. Canonical rows, LOD selection, scale
                // math, and the normal Area hit-test remain untouched.
                let global_top = row_points
                    .iter()
                    .map(|point| point[1] as f64 / vpr)
                    .fold(base_y, f64::min);
                let global_bottom = row_points
                    .iter()
                    .map(|point| point[1] as f64 / vpr)
                    .fold(base_y, f64::max);
                let global_span = (global_bottom - global_top).max(1.0);
                let mut run_style: Option<crate::BrushStyle> = None;
                let mut run = Vec::<[f32; 2]>::new();
                for (segment_index, pair) in row_points.windows(2).enumerate() {
                    let Some(logical) = plot.index_at(rows[segment_index + 1]) else {
                        continue;
                    };
                    let style = area_brush_style_for(brush, logical);
                    if run_style.is_some_and(|current| current != style) {
                        push_area_brush_fill(
                            out,
                            points,
                            &run,
                            run_style.expect("brush fill run style"),
                            base_y,
                            global_top,
                            global_span,
                            vpr,
                            rs.line_type,
                        );
                        run.clear();
                    }
                    if run.is_empty() {
                        run.push(pair[0]);
                    }
                    run.push(pair[1]);
                    run_style = Some(style);
                }
                if let Some(style) = run_style {
                    push_area_brush_fill(
                        out,
                        points,
                        &run,
                        style,
                        base_y,
                        global_top,
                        global_span,
                        vpr,
                        rs.line_type,
                    );
                }
            } else {
                // Deviation: the area fill keeps the series-level gradient even with per-point
                // colors — the reference's `color`/`lineColor` data-item field affects only the stroke
                // (per-point `topColor`/`bottomColor` fill overrides are not modeled).
                out.push(Prim::AreaFill {
                    first_point: first,
                    point_count: count,
                    base_y: (base_y * vpr) as f32,
                    line_type: self
                        .series_entry(rs.id)
                        .map_or(LineType::Simple, |series| series.line_type),
                    gradient: Gradient {
                        top: rs.area_top,
                        bottom: rs.area_bottom,
                    },
                });
            }
        }
        // reference `lineVisible` (line-renderer-base.ts): the stroke is skipped; an area keeps its
        // fill and a line series keeps only its point markers.
        if rs.line_visible {
            if let Some(brush) = area_brush {
                let mut run_style: Option<crate::BrushStyle> = None;
                let mut run = Vec::<[f32; 2]>::new();
                for (segment_index, pair) in row_points.windows(2).enumerate() {
                    let Some(logical) = plot.index_at(rows[segment_index + 1]) else {
                        continue;
                    };
                    let style = area_brush_style_for(brush, logical);
                    if run_style.is_some_and(|current| current != style) {
                        let current = run_style.expect("brush run style");
                        push_line_stroke(
                            out,
                            points,
                            &run,
                            (current.line_width * vpr) as f32,
                            rs.line_style,
                            rs.line_type,
                            current.line_color,
                        );
                        run.clear();
                    }
                    if run.is_empty() {
                        run.push(pair[0]);
                    }
                    run.push(pair[1]);
                    run_style = Some(style);
                }
                if let Some(style) = run_style {
                    push_line_stroke(
                        out,
                        points,
                        &run,
                        (style.line_width * vpr) as f32,
                        rs.line_style,
                        rs.line_type,
                        style.line_color,
                    );
                }
            } else {
                let width = (rs.line_width * vpr) as f32;
                let segments = if rs.line_break_mode == LineBreakMode::OnSegmentBreak
                    && !break_times.is_empty()
                {
                    split_segment_ranges(&rows, series_times, break_times)
                } else {
                    vec![(0, row_points.len())]
                };
                let break_on_flip = rs.line_break_mode == LineBreakMode::OnColorChange;
                let single_segment_all =
                    segments.len() == 1 && segments[0] == (0, row_points.len()) && !break_on_flip;
                for (seg_start, seg_end) in segments {
                    let seg_points = &row_points[seg_start..seg_end];
                    if seg_points.is_empty() {
                        continue;
                    }
                    if seg_points.len() == 1 && rs.line_break_mode == LineBreakMode::OnSegmentBreak
                    {
                        let half = (self.time_scale.bar_spacing() * 0.4 * hpr).max(1.0) as f32;
                        let p = seg_points[0];
                        let seg_color = resolved.as_ref().map_or(color, |colors| colors[seg_start]);
                        push_line_stroke(
                            out,
                            points,
                            &[[p[0] - half, p[1]], [p[0] + half, p[1]]],
                            width,
                            rs.line_style,
                            LineType::Simple,
                            seg_color,
                        );
                        continue;
                    }
                    match &resolved {
                        Some(colors) => {
                            for (start, end, run_color) in
                                color_runs(&colors[seg_start..seg_end], break_on_flip)
                            {
                                let run_pts = &seg_points[start..end];
                                if run_pts.len() == 1 && break_on_flip {
                                    out.push(Prim::Circle {
                                        cx: run_pts[0][0],
                                        cy: run_pts[0][1],
                                        radius: (width * 0.5).max(1.5),
                                        fill: run_color,
                                        stroke_width: 0.0,
                                        stroke: run_color,
                                    });
                                } else if rs.line_style == LineStyle::Solid {
                                    let run_first = points.len() as u32;
                                    points.extend_from_slice(run_pts);
                                    out.push(Prim::Polyline {
                                        first_point: run_first,
                                        point_count: run_pts.len() as u32,
                                        width,
                                        style: LineStyle::Solid,
                                        line_type: rs.line_type,
                                        color: run_color,
                                    });
                                } else {
                                    push_line_stroke(
                                        out,
                                        points,
                                        run_pts,
                                        width,
                                        rs.line_style,
                                        rs.line_type,
                                        run_color,
                                    );
                                }
                            }
                        }
                        None => {
                            if single_segment_all && rs.line_style == LineStyle::Solid {
                                out.push(Prim::Polyline {
                                    first_point: first,
                                    point_count: count,
                                    width,
                                    style: LineStyle::Solid,
                                    line_type: rs.line_type,
                                    color,
                                });
                            } else if rs.line_style == LineStyle::Solid {
                                let run_first = points.len() as u32;
                                points.extend_from_slice(seg_points);
                                out.push(Prim::Polyline {
                                    first_point: run_first,
                                    point_count: seg_points.len() as u32,
                                    width,
                                    style: LineStyle::Solid,
                                    line_type: rs.line_type,
                                    color,
                                });
                            } else {
                                push_line_stroke(
                                    out,
                                    points,
                                    seg_points,
                                    width,
                                    rs.line_style,
                                    rs.line_type,
                                    color,
                                );
                            }
                        }
                    }
                }
            }
        }
        if rs.point_markers {
            // reference `pointMarkersRadius` default (line-pane-view.ts): `lineWidth / 2 + 2`.
            // Dots-only studies (`!line_visible`) clamp their radius against bar spacing so dense
            // views stay crisp instead of merging into a solid bar.
            let base_radius = rs.point_markers_radius.unwrap_or(rs.line_width / 2.0 + 2.0);
            let radius = if rs.line_visible {
                base_radius
            } else {
                base_radius.min((self.time_scale.bar_spacing() * 0.35).max(1.2))
            };
            let arm = (radius * vpr).round().max(1.0) as i32;
            let cross_w = vpr.round().max(1.0) as i32;
            for (i, p) in row_points.iter().enumerate() {
                let marker_color = area_brush
                    .and_then(|brush| {
                        plot.index_at(rows[i])
                            .map(|logical| area_brush_style_for(brush, logical).line_color)
                    })
                    .unwrap_or_else(|| resolved.as_ref().map_or(color, |colors| colors[i]));
                match rs.point_marker_shape {
                    PointMarkerShape::Circle => {
                        out.push(Prim::Circle {
                            cx: p[0],
                            cy: p[1],
                            radius: (radius * vpr) as f32,
                            fill: marker_color,
                            stroke_width: 0.0,
                            stroke: marker_color,
                        });
                    }
                    PointMarkerShape::Cross => {
                        let cx = p[0].round() as i32;
                        let cy = p[1].round() as i32;
                        out.push(Prim::HLine {
                            y: cy,
                            x0: cx - arm,
                            x1: cx + arm,
                            width: cross_w,
                            style: LineStyle::Solid,
                            color: marker_color,
                        });
                        out.push(Prim::VLine {
                            x: cx,
                            y0: cy - arm,
                            y1: cy + arm,
                            width: cross_w,
                            style: LineStyle::Solid,
                            color: marker_color,
                        });
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)] // mirrors the reference renderer-data signature
    pub(super) fn build_baseline_frame(
        &self,
        rs: ResolvedSeries,
        from: i64,
        to: i64,
        hpr: f64,
        vpr: f64,
        out: &mut Vec<Prim>,
        points: &mut Vec<[f32; 2]>,
        scale: &aeris_charts_core::scale::price_scale_core::PriceScaleCore,
    ) {
        let plot = self.data.plot(rs.id);
        let close = plot.column(PlotValueIndex::Close);
        let rows = visible_line_rows(
            plot,
            from,
            to,
            self.time_scale.bar_spacing(),
            hpr,
            |index| self.time_scale.index_to_coordinate(index) * hpr,
        );
        if rows.len() < 2 {
            return;
        }
        let Some(baseline_price) = self.resolved_baseline_price(rs.id, from, to) else {
            return;
        };
        let baseline_y = scale.price_to_coordinate(baseline_price, rs.base_value);
        let mut top_runs: Vec<Vec<[f32; 2]>> = Vec::new();
        let mut bottom_runs: Vec<Vec<[f32; 2]>> = Vec::new();
        for pair in rows.windows(2) {
            let a_row = pair[0];
            let b_row = pair[1];
            let a = (
                self.time_scale
                    .index_to_coordinate(plot.index_at(a_row).expect("baseline row index")),
                scale.price_to_coordinate(close[a_row], rs.base_value),
            );
            let b = (
                self.time_scale
                    .index_to_coordinate(plot.index_at(b_row).expect("baseline row index")),
                scale.price_to_coordinate(close[b_row], rs.base_value),
            );
            let mut segments = vec![(a, b)];
            if (a.1 < baseline_y) != (b.1 < baseline_y) && (b.1 - a.1).abs() > 1e-9 {
                let t = (baseline_y - a.1) / (b.1 - a.1);
                let crossing = (a.0 + (b.0 - a.0) * t, baseline_y);
                segments = vec![(a, crossing), (crossing, b)];
            }
            for (s0, s1) in segments {
                let above = (s0.1 + s1.1) * 0.5 < baseline_y;
                let p0 = [(s0.0 * hpr) as f32, (s0.1 * vpr) as f32];
                let p1 = [(s1.0 * hpr) as f32, (s1.1 * vpr) as f32];
                let runs = if above {
                    &mut top_runs
                } else {
                    &mut bottom_runs
                };
                if let Some(run) = runs.last_mut().filter(|run| run.last() == Some(&p0)) {
                    run.push(p1);
                } else {
                    runs.push(vec![p0, p1]);
                }
            }
        }

        // One area primitive per uninterrupted quadrant keeps the gradient continuous instead of
        // restarting it at every source segment and producing visible rectangular pockets.
        for (runs, gradient) in [
            (
                &top_runs,
                Gradient {
                    top: rs.top_fill1,
                    bottom: rs.top_fill2,
                },
            ),
            (
                &bottom_runs,
                Gradient {
                    top: rs.bottom_fill1,
                    bottom: rs.bottom_fill2,
                },
            ),
        ] {
            for run in runs {
                let first = points.len() as u32;
                points.extend_from_slice(run);
                out.push(Prim::AreaFill {
                    first_point: first,
                    point_count: run.len() as u32,
                    base_y: (baseline_y * vpr) as f32,
                    line_type: LineType::Simple,
                    gradient,
                });
            }
        }
        if rs.line_visible {
            for run in &top_runs {
                push_line_stroke(
                    out,
                    points,
                    run,
                    (rs.top_line_width * vpr) as f32,
                    rs.top_line_style,
                    LineType::Simple,
                    rs.top_line,
                );
            }
            for run in &bottom_runs {
                push_line_stroke(
                    out,
                    points,
                    run,
                    (rs.bottom_line_width * vpr) as f32,
                    rs.bottom_line_style,
                    LineType::Simple,
                    rs.bottom_line,
                );
            }
        }
    }

    pub(super) fn build_price_lines_frame(
        &self,
        pane_index: usize,
        out: &mut Vec<Prim>,
        width: i32,
        vpr: f64,
    ) {
        let pane = &self.panes[pane_index];
        let min_width = 1f64.max(vpr.floor()) as i32;
        for series in &self.series {
            if series.pane_index != pane_index {
                continue;
            }
            let scale = pane_scale(pane, series_scale_target(series));
            if scale.is_empty() {
                continue;
            }
            let Some(base_value) = self.visible_series_base_value(series.id) else {
                continue;
            };
            for line in &series.price_lines {
                // reference `lineVisible`: the axis label survives a hidden line.
                if !line.line_visible {
                    continue;
                }
                out.push(Prim::HLine {
                    y: (scale.price_to_coordinate(line.price, base_value) * vpr).round() as i32,
                    x0: 0,
                    x1: width,
                    width: line.width.max(min_width),
                    style: line.style,
                    color: line.color,
                });
            }
        }
    }

    pub(super) fn build_series_markers_frame(
        &self,
        series_id: SeriesId,
        from: i64,
        to: i64,
        hpr: f64,
        vpr: f64,
        out: &mut Vec<Prim>,
    ) {
        let Some(series) = self
            .series
            .iter()
            .find(|series| series.id == series_id && series.visible && !series.removed)
        else {
            return;
        };
        let Some(pane) = self.panes.get(series.pane_index) else {
            return;
        };
        let scale = pane_scale(pane, series_scale_target(series));
        if scale.is_empty() {
            return;
        }
        let Some(base_value) = self.series_base_value(series.id, from) else {
            return;
        };
        let plot = self.data.plot(series.id);
        let Some(first_data_index) = plot.first_index() else {
            return;
        };
        let spacing = self.time_scale.bar_spacing();
        let envelope = marker_envelope_size(spacing);
        let shape_margin = marker_margin(spacing);
        let font_size = self.options.get().layout.font_size;
        let font_family = self.options.get().layout.font_family.clone();
        let correction = (hpr.floor() as i64).rem_euclid(2) as f64 * 0.5;
        let mut previous_index = None;
        let mut above_offset = shape_margin;
        let mut below_offset = shape_margin;

        for marker in &series.markers {
            let Some(candidate) = self.time_to_index(marker.time as f64, true) else {
                continue;
            };
            let direction = if candidate < first_data_index {
                MismatchDirection::NearestRight
            } else {
                MismatchDirection::NearestLeft
            };
            let Some(row) = plot.search(candidate, direction) else {
                continue;
            };
            let Some(index) = plot.index_at(row) else {
                continue;
            };
            if index < from || index > to || plot.is_whitespace_row(row) {
                continue;
            }
            if previous_index != Some(index) {
                above_offset = shape_margin;
                below_offset = shape_margin;
                previous_index = Some(index);
            }

            let high = plot.value_at(row, PlotValueIndex::High);
            let low = plot.value_at(row, PlotValueIndex::Low);
            let close = self
                .heikin_ashi_row(series.id, row)
                .map(|values| values[3])
                .unwrap_or_else(|| plot.value_at(row, PlotValueIndex::Close));
            let exact_price = matches!(
                marker.position,
                crate::marker_pos::AT_PRICE_TOP
                    | crate::marker_pos::AT_PRICE_BOTTOM
                    | crate::marker_pos::AT_PRICE_MIDDLE
            );
            let price = if exact_price {
                let Some(price) = marker.price else {
                    continue;
                };
                price
            } else {
                match marker.position {
                    crate::marker_pos::ABOVE => {
                        if scale.is_inverted() {
                            low
                        } else {
                            high
                        }
                    }
                    crate::marker_pos::BELOW => {
                        if scale.is_inverted() {
                            high
                        } else {
                            low
                        }
                    }
                    _ => close,
                }
            };
            let size = envelope * marker.size.max(0.0);
            let half_size = size * 0.5;
            let price_y = scale.price_to_coordinate(price, base_value);
            let (y, text_y) = match marker.position {
                crate::marker_pos::ABOVE | crate::marker_pos::AT_PRICE_TOP => {
                    let offset = if exact_price { 0.0 } else { above_offset };
                    let y = price_y - half_size - offset;
                    let text_y = y - half_size - font_size * 0.6;
                    if !marker.text.is_empty() {
                        above_offset += font_size * 1.2;
                    }
                    if !exact_price {
                        above_offset += size + shape_margin;
                    }
                    (y, text_y)
                }
                crate::marker_pos::BELOW | crate::marker_pos::AT_PRICE_BOTTOM => {
                    let offset = if exact_price { 0.0 } else { below_offset };
                    let y = price_y + half_size + offset;
                    let text_y = y + half_size + shape_margin + font_size * 0.6;
                    if !marker.text.is_empty() {
                        below_offset += font_size * 1.2;
                    }
                    if !exact_price {
                        below_offset += size + shape_margin;
                    }
                    (y, text_y)
                }
                _ => {
                    let y = price_y;
                    (y, y + half_size + shape_margin + font_size * 0.6)
                }
            };
            let x = (self.time_scale.index_to_coordinate(index) * hpr).round() + correction;
            let x = x as f32;
            let y = (y * vpr) as f32;
            match marker.shape {
                crate::marker_shape::SQUARE => {
                    let shape_size = marker_shape_size(size, 0.7);
                    let half = ((shape_size - 1.0) * hpr * 0.5) as f32;
                    out.push(Prim::RoundRect {
                        x: x - half,
                        y: y - half,
                        w: (shape_size * hpr) as f32,
                        h: (shape_size * hpr) as f32,
                        radii: [0.0; 4],
                        fill: marker.color,
                        border_width: 0.0,
                        border_color: marker.color,
                    });
                }
                crate::marker_shape::ARROW_UP | crate::marker_shape::ARROW_DOWN => {
                    let up = marker.shape == crate::marker_shape::ARROW_UP;
                    push_marker_arrow(out, x, y, size, hpr, up, marker.color);
                }
                _ => {
                    let radius = (((marker_shape_size(size, 0.8) - 1.0) * 0.5) * hpr) as f32;
                    out.push(Prim::Circle {
                        cx: x,
                        cy: y,
                        radius,
                        fill: marker.color,
                        stroke_width: 0.0,
                        stroke: marker.color,
                    });
                }
            }
            if !marker.text.is_empty() {
                out.push(Prim::Text {
                    x,
                    y: (text_y * vpr) as f32,
                    text: marker.text.clone(),
                    color: marker.color,
                    size: (font_size * vpr) as f32,
                    family: font_family.clone(),
                    align: TextAlign::Center,
                    weight: 400,
                    italic: false,
                });
            }
        }
    }

    /// The live price line's horizontal span in bitmap px. A full line crosses the pane; a
    /// partial one runs from the latest bar (`bar_x`) to the edge where the series' price scale
    /// and its last-value label sit, so it keeps meeting the label wherever that scale is placed.
    /// `None` when a partial line has no bar or no length.
    fn live_price_line_span(
        series: &crate::SeriesEntry,
        pane: &crate::Pane,
        bar_x: Option<i32>,
        width: i32,
    ) -> Option<(i32, i32)> {
        match series.price_line_extent {
            crate::PriceLineExtent::Full => Some((0, width)),
            crate::PriceLineExtent::Partial => {
                let bar_x = bar_x?;
                let left = pane.scale_side(series_scale_target(series))
                    == Some(crate::PriceScaleSide::Left);
                let (x0, x1) = if left {
                    (0, bar_x.min(width))
                } else {
                    (bar_x.max(0), width)
                };
                (x0 < x1).then_some((x0, x1))
            }
        }
    }

    #[allow(clippy::too_many_arguments)] // per-pane signature shared with the other builders
    pub(super) fn build_last_value_line_frame(
        &self,
        pane_index: usize,
        from: i64,
        to: i64,
        out: &mut Vec<Prim>,
        width: i32,
        hpr: f64,
        vpr: f64,
    ) {
        let pane = &self.panes[pane_index];
        for series in &self.series {
            // reference SeriesPriceLinePaneView: one built-in last-price line per visible series
            // with `priceLineVisible` (default true), drawn on the series' own price scale.
            let chrome = self.price_chrome_source(series);
            if !series.visible || !chrome.price_line_visible {
                continue;
            }
            if series.pane_index != pane_index {
                continue;
            }
            let scale = pane_scale(pane, series_scale_target(series));
            // A custom series' last value comes from the host-recorded frame values (Phase
            // C-c): the plugin's current value (the LAST `priceValueBuilder` element, the
            // Close slot of the reference's custom plot-row mapping) of the last non-whitespace item —
            // global, or visible per `priceLineSource`.
            if series.kind == SeriesKind::Custom {
                if scale.is_empty() {
                    continue;
                }
                let last = if series.price_line_source == 1 {
                    series.custom_frame.last_visible
                } else {
                    series.custom_frame.last
                };
                let Some(last) = last else {
                    continue;
                };
                let Some(base_value) = self.series_base_value(series.id, from) else {
                    continue;
                };
                let color = self.effective_series_live_color(series, last.color);
                let Some((x0, x1)) = Self::live_price_line_span(
                    series,
                    pane,
                    self.time_to_index(last.time as f64, false).map(|logical| {
                        (self.time_scale.index_to_coordinate(logical) * hpr).round() as i32
                    }),
                    width,
                ) else {
                    continue;
                };
                out.push(Prim::HLine {
                    y: (scale.price_to_coordinate(last.value, base_value) * vpr).round() as i32,
                    x0,
                    x1,
                    width: 1f64.max((series.price_line_width * hpr).floor()) as i32,
                    style: crate::line_style_from_u8(series.price_line_style),
                    color,
                });
                continue;
            }
            let plot = self.data.plot(series.id);
            if plot.is_empty() || scale.is_empty() {
                continue;
            }
            // reference PriceLineSource (series.ts lastValueData): LastBar follows the series'
            // final bar, LastVisible the last bar at or left of the visible right edge.
            // Whitespace rows are skipped (the reference's plot list never contains them).
            let row = if series.price_line_source == 1 {
                plot.last_non_whitespace_row(to)
            } else {
                plot.last_non_whitespace_row(TimePointIndex::MAX)
            };
            let Some(row) = row else {
                continue;
            };
            let close = self
                .heikin_ashi_row(series.id, row)
                .map(|values| values[3])
                .unwrap_or_else(|| plot.value_at(row, PlotValueIndex::Close));
            if !close.is_finite() {
                continue;
            }
            let Some(base_value) = self.series_base_value(series.id, from) else {
                continue;
            };
            let baseline = if series.kind == SeriesKind::Baseline {
                self.resolved_baseline_price(series.id, from, to)
            } else {
                None
            };
            // reference `priceLineColor` default '' (series.ts priceLineColor): follow the bar color.
            // The pinned CSS string parses here; an unparseable string falls back to ''.
            let color = self
                .effective_series_live_color(series, self.series_bar_color(series, row, baseline));
            let Some((x0, x1)) = Self::live_price_line_span(
                series,
                pane,
                plot.index_at(row).map(|logical| {
                    (self.time_scale.index_to_coordinate(logical) * hpr).round() as i32
                }),
                width,
            ) else {
                continue;
            };
            out.push(Prim::HLine {
                y: (scale.price_to_coordinate(close, base_value) * vpr).round() as i32,
                x0,
                x1,
                // reference horizontal-line-renderer.ts:65 scales lineWidth by the HORIZONTAL ratio
                // (kept verbatim, including the ratio choice).
                width: 1f64.max((series.price_line_width * hpr).floor()) as i32,
                style: crate::line_style_from_u8(series.price_line_style),
                color,
            });
        }
    }

    /// industry-standard bid/ask lines (default OFF, `bid_ask_visible`): one horizontal line
    /// per side with a live value, on the series' own price scale, colored by the side's
    /// pinned CSS color (semantic primary / market-loss defaults).
    pub(super) fn build_bid_ask_lines_frame(
        &self,
        pane_index: usize,
        from: i64,
        out: &mut Vec<Prim>,
        width: i32,
        hpr: f64,
        vpr: f64,
    ) {
        let pane = &self.panes[pane_index];
        for series in &self.series {
            let chrome = self.price_chrome_source(series);
            if !series.visible || !chrome.bid_ask_visible || series.pane_index != pane_index {
                continue;
            }
            let scale = pane_scale(pane, series_scale_target(series));
            if scale.is_empty() {
                continue;
            }
            let Some(base_value) = self.series_base_value(series.id, from) else {
                continue;
            };
            let market = self.market_colors();
            let sides = [
                (chrome.bid, chrome.bid_color.as_str(), ACCENT),
                (chrome.ask, chrome.ask_color.as_str(), market.down),
            ];
            for (value, css, fallback) in sides {
                let Some(price) = value else {
                    continue;
                };
                let color = Color::parse_css(css).map_or(fallback, |color| market.follow(color));
                out.push(Prim::HLine {
                    y: (scale.price_to_coordinate(price, base_value) * vpr).round() as i32,
                    x0: 0,
                    x1: width,
                    width: 1f64.max((chrome.bid_ask_line_width * hpr).floor()) as i32,
                    style: crate::line_style_from_u8(chrome.bid_ask_line_style),
                    color,
                });
            }
        }
    }

    pub(super) fn build_last_pulse_frame(&self, out: &mut Vec<Prim>, hpr: f64, vpr: f64) {
        // The pulse anchors on the primary series (the reference's single last-price animation source);
        // with id 0 tombstoned it falls back to the first visible, non-removed series.
        let Some(series) = self.primary_series() else {
            return;
        };
        if !series.last_price_animation {
            return;
        }
        let series_id = series.id;
        let series_kind = series.kind;
        let scale = pane_scale(&self.panes[0], series_scale_target(series));
        let plot = self.data.plot(series_id);
        if plot.is_empty() || scale.is_empty() {
            return;
        }
        // Last non-whitespace bar (the reference's whitespace-filtered last row).
        let Some(last) = plot.last_non_whitespace_row(TimePointIndex::MAX) else {
            return;
        };
        let index = plot.index_at(last).expect("last series row index");
        let close = self
            .heikin_ashi_row(series_id, last)
            .map(|values| values[3])
            .unwrap_or_else(|| plot.value_at(last, PlotValueIndex::Close));
        let Some(base_value) = self.visible_series_base_value(series_id) else {
            return;
        };
        // Reference centering: x snaps to the device grid with the odd-tick half-pixel correction.
        let tick_width = hpr.floor().max(1.0);
        let correction = (tick_width % 2.0) / 2.0;
        let cx = ((self.time_scale.index_to_coordinate(index) * hpr).round() + correction) as f32;
        let cy = (scale.price_to_coordinate(close, base_value) * vpr) as f32;
        // The pulse takes the series' own resolved stroke color, like the reference's
        // `lastValueData.color`, so a recolored line or area pulses in its own color.
        let market = self.market_colors();
        let theme = self.surface_theme();
        let stroke_color = || series_stroke_color(series, market, theme);
        let base = match series_kind {
            SeriesKind::Line | SeriesKind::Area => stroke_color(),
            SeriesKind::Histogram => market.volume_up(),
            _ => {
                let open = self
                    .heikin_ashi_row(series_id, last)
                    .map(|values| values[0])
                    .unwrap_or_else(|| plot.value_at(last, PlotValueIndex::Open));
                if close >= open {
                    market.up
                } else {
                    market.down
                }
            }
        }
        .solid();
        let line_width = series.line_width.unwrap_or(LINE_WIDTH);
        let pulse = last_price_pulse_stage(self.animation_time);
        let with_alpha = |alpha: f64| {
            Color::rgba(
                base.r(),
                base.g(),
                base.b(),
                (alpha * 255.0).round().clamp(0.0, 255.0) as u8,
            )
        };
        // Center point: `max(2, lineWidth * 1.5)` CSS px.
        out.push(Prim::Circle {
            cx,
            cy,
            radius: ((2.0_f64).max(line_width * 1.5) * hpr) as f32,
            fill: base,
            stroke_width: 0.0,
            stroke: base,
        });
        if pulse.fill_alpha > 0.0 {
            out.push(Prim::Circle {
                cx,
                cy,
                radius: (pulse.radius * hpr) as f32,
                fill: with_alpha(pulse.fill_alpha),
                stroke_width: 0.0,
                stroke: base,
            });
        }
        if pulse.stroke_alpha > 0.0 {
            let ring = with_alpha(pulse.stroke_alpha);
            out.push(Prim::Circle {
                cx,
                cy,
                radius: (pulse.radius * hpr + tick_width / 2.0) as f32,
                fill: Color::rgba(0, 0, 0, 0),
                stroke_width: tick_width as f32,
                stroke: ring,
            });
        }
    }

    /// industry-standard SELECTION ANCHORS: canonical timestamps sampled when the series was
    /// selected are resolved against current values and coordinates, then clipped to the pane.
    /// Each carries a theme-derived fill with the product's accent-blue border.
    pub(super) fn build_selection_anchors_frame(
        &self,
        pane_index: usize,
        from: i64,
        hpr: f64,
        vpr: f64,
        out: &mut Vec<Prim>,
    ) {
        const ANCHOR_RADIUS: f64 = 3.0;
        const ANCHOR_BORDER_WIDTH: f64 = 2.0;
        const ANCHOR_BORDER: Color = ACCENT;
        // The same solid 2 px ring as drawing handles, rounded to whole device pixels.
        let border = (ANCHOR_BORDER_WIDTH * vpr).round().max(1.0);
        let pane = &self.panes[pane_index];
        let anchor_fill = || {
            let fallback = aeris_charts_core::style::DEFAULT_SURFACE_PRIMARY_RGB;
            let background = css_color(
                &self.options.get().layout.background.color,
                Color::rgb(fallback.0, fallback.1, fallback.2),
            );
            if background.luminance() > 160.0 {
                Color::rgb(0xff, 0xff, 0xff)
            } else {
                Color::rgb(0, 0, 0)
            }
        };
        let push_anchor = |out: &mut Vec<Prim>, cx: f32, cy: f32, fill: Color| {
            // The crosshair-marks disc idiom: the border is a larger filled disc underneath.
            out.push(Prim::Circle {
                cx,
                cy,
                radius: (ANCHOR_RADIUS * vpr + border) as f32,
                fill: ANCHOR_BORDER,
                stroke_width: 0.0,
                stroke: ANCHOR_BORDER,
            });
            out.push(Prim::Circle {
                cx,
                cy,
                radius: (ANCHOR_RADIUS * vpr) as f32,
                fill,
                stroke_width: 0.0,
                stroke: fill,
            });
        };
        let mut profile_points = self.volume_profile_selection_anchor_points(pane_index);
        profile_points.extend(self.depth_selection_anchor_points(pane_index));
        profile_points.extend(self.study_selection_anchor_points(pane_index));
        if !profile_points.is_empty() {
            let fill = anchor_fill();
            for (x, y) in profile_points {
                if x.is_finite()
                    && y.is_finite()
                    && (0.0..=self.pane_w).contains(&x)
                    && (pane.top..=pane.top + pane.height).contains(&y)
                {
                    push_anchor(out, (x * hpr) as f32, (y * vpr) as f32, fill);
                }
            }
        }
        let Some(selection) = self.selection.as_ref() else {
            return;
        };
        for series in &self.series {
            let Some(member) = selection
                .members
                .iter()
                .find(|member| member.series == series.id)
            else {
                continue;
            };
            if !series.visible || series.pane_index != pane_index {
                continue;
            }
            let scale = pane_scale(pane, series_scale_target(series));
            if scale.is_empty() {
                continue;
            }
            let Some(base_value) = self.series_base_value(series.id, from) else {
                continue;
            };
            let plot = self.data.plot(series.id);
            let fill = anchor_fill();
            let Some((times, _)) = self.data.series_data(series.id) else {
                continue;
            };
            for time in &member.times {
                let Ok(row) = times.binary_search(time) else {
                    continue;
                };
                if plot.is_whitespace_row(row) {
                    continue;
                }
                let Some(index) = plot.index_at(row) else {
                    continue;
                };
                let cx = (self
                    .time_scale
                    .index_to_coordinate(index + i64::from(series.bar_offset))
                    * hpr) as f32;
                let value = if series.kind == SeriesKind::Candlestick {
                    (plot.value_at(row, PlotValueIndex::Open)
                        + plot.value_at(row, PlotValueIndex::Close))
                        / 2.0
                } else {
                    plot.value_at(row, PlotValueIndex::Close)
                };
                let cy = (scale.price_to_coordinate(value, base_value) * vpr) as f32;
                if !cx.is_finite()
                    || !cy.is_finite()
                    || cx < 0.0
                    || cx > (self.pane_w * hpr) as f32
                    || cy < (pane.top * vpr) as f32
                    || cy > ((pane.top + pane.height) * vpr) as f32
                {
                    continue;
                }
                push_anchor(out, cx, cy, fill);
            }
        }
    }

    /// Paint compact inline right-edge level tags (e.g. `P`, `R1`, `S1`, `PDH`, `PDL`, `ORH`)
    /// for visible level-study outputs in `pane_index`, with vertical collision avoidance.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_series_level_tags_frame(
        &self,
        pane_index: usize,
        from: i64,
        to: i64,
        hpr: f64,
        vpr: f64,
        out: &mut Vec<Prim>,
    ) {
        if !self.indicator_chrome.name_labels_visible || self.pane_w <= 24.0 {
            return;
        }
        let Some(pane) = self.panes.get(pane_index) else {
            return;
        };
        let min_y = pane.top + 8.0;
        let max_y = pane.top + pane.height - 8.0;
        if max_y <= min_y {
            return;
        }
        let market = self.market_colors();
        let theme = self.surface_theme();
        struct TagItem {
            y_css: f64,
            x_css: f64,
            align: TextAlign,
            text: String,
            color: Color,
        }
        let mut items: Vec<TagItem> = Vec::new();
        for series in &self.series {
            if series.removed || !series.visible || series.pane_index != pane_index {
                continue;
            }
            let Some(tag) = series.level_tag.as_deref().filter(|t| !t.is_empty()) else {
                continue;
            };
            let scale = pane_scale(pane, series_scale_target(series));
            if scale.is_empty() {
                continue;
            }
            let Some(base_value) = self.series_base_value(series.id, from) else {
                continue;
            };
            let plot = self.data.plot(series.id);
            let offset = i64::from(series.bar_offset);
            let Some(row) = plot.last_non_whitespace_row(to.saturating_sub(offset)) else {
                continue;
            };
            let Some(logical) = plot.index_at(row) else {
                continue;
            };
            let displaced = logical + offset;
            if displaced < from {
                continue;
            }
            let price = plot.value_at(row, PlotValueIndex::Close);
            let y_css = scale.price_to_coordinate(price, base_value);
            if !y_css.is_finite() || y_css < pane.top || y_css > pane.top + pane.height {
                continue;
            }
            let last_x = self.time_scale.index_to_coordinate(displaced);
            let (x_css, align, y_adjusted) = if last_x + 36.0 > self.pane_w {
                ((self.pane_w - 6.0).max(4.0), TextAlign::Right, y_css - 7.0)
            } else {
                ((last_x + 6.0).max(4.0), TextAlign::Left, y_css)
            };
            items.push(TagItem {
                y_css: y_adjusted.clamp(min_y, max_y),
                x_css,
                align,
                text: tag.to_string(),
                color: series_stroke_color(series, market, theme),
            });
        }
        if items.is_empty() {
            return;
        }
        items.sort_by(|a, b| a.y_css.total_cmp(&b.y_css));
        const MIN_GAP: f64 = 12.0;
        for i in 1..items.len() {
            if items[i].y_css < items[i - 1].y_css + MIN_GAP {
                items[i].y_css = (items[i - 1].y_css + MIN_GAP).min(max_y);
            }
        }
        for i in (0..items.len().saturating_sub(1)).rev() {
            if items[i].y_css > items[i + 1].y_css - MIN_GAP {
                items[i].y_css = (items[i + 1].y_css - MIN_GAP).max(min_y);
            }
        }
        let family = self.options.get().layout.font_family.clone();
        let size = (10.5 * vpr) as f32;
        for item in items {
            out.push(Prim::Text {
                x: (item.x_css * hpr) as f32,
                y: (item.y_css * vpr) as f32,
                text: item.text,
                color: item.color,
                size,
                family: family.clone(),
                align: item.align,
                weight: 600,
                italic: false,
            });
        }
    }
}
