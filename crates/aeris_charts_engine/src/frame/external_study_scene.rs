//! Frame emission for study-owned semantic scene objects (lines, line fills, boxes,
//! polylines, vector markers/labels, and viewport-anchored dashboard tables) and study overlays
//! (background tints, band/gradient fills, and horizontal levels).
//!
//! Study-owned scene objects and overlays are routed to each study's owning chart pane and
//! price scale (main price pane `0` for overlay studies, or the study's dedicated sub-pane for
//! `overlay = false` studies), kept strictly separate from user drawings, and emitted into that
//! pane's `DrawList` in deterministic study/object order.

use crate::external_studies::{
    EXTERNAL_STUDY_EDGE_PX_SCALE, ExternalStudyFill, ExternalStudyHorizontalAnchor,
    ExternalStudyLabelPlacement, ExternalStudyLabelShape, ExternalStudyLevel,
    ExternalStudyLineStyle, ExternalStudySceneBox, ExternalStudySceneCircle,
    ExternalStudySceneLabel, ExternalStudySceneLine, ExternalStudySceneLineFill,
    ExternalStudySceneObject, ExternalStudyScenePolyline, ExternalStudySceneTable,
    ExternalStudyTablePosition, ExternalStudyTextAlign, ExternalStudyTextOverflow,
    ExternalStudyTextVAlign,
};
use crate::{ChartEngine, PriceScaleTarget, SeriesId};
use aeris_charts_render::color::Color;
use aeris_charts_render::draw_list::{Gradient, IRect, LineStyle, LineType, Prim, TextAlign};
use std::collections::BTreeMap;

const NANOS_PER_SECOND: i64 = 1_000_000_000;

fn unpack_rgba(packed: u32) -> Color {
    Color::rgba(
        ((packed >> 24) & 0xFF) as u8,
        ((packed >> 16) & 0xFF) as u8,
        ((packed >> 8) & 0xFF) as u8,
        (packed & 0xFF) as u8,
    )
}

const fn to_render_line_style(style: ExternalStudyLineStyle) -> LineStyle {
    match style {
        ExternalStudyLineStyle::Solid => LineStyle::Solid,
        ExternalStudyLineStyle::Dashed => LineStyle::Dashed,
        ExternalStudyLineStyle::Dotted => LineStyle::Dotted,
    }
}

#[derive(Clone, Copy)]
struct StudyPaneBinding {
    pane_index: usize,
    scale_target: PriceScaleTarget,
    reference_series_id: Option<SeriesId>,
}

impl ChartEngine {
    fn resolve_external_study_binding(&self, study_id: u64) -> StudyPaneBinding {
        for (&(candidate_id, _), state) in &self.external_study_outputs {
            if candidate_id == study_id
                && let Some(series) = self.series_entry(state.series_id)
            {
                return StudyPaneBinding {
                    pane_index: series.pane_index,
                    scale_target: series.price_scale_target,
                    reference_series_id: Some(state.series_id),
                };
            }
        }
        for (&(candidate_id, _), &pane_id) in &self.external_study_panes {
            if candidate_id == study_id
                && let Some(pane_index) = self.pane_index_for_id(pane_id)
            {
                return StudyPaneBinding {
                    pane_index,
                    scale_target: PriceScaleTarget::Right,
                    reference_series_id: None,
                };
            }
        }
        StudyPaneBinding {
            pane_index: 0,
            scale_target: PriceScaleTarget::Right,
            reference_series_id: Some(0),
        }
    }

    pub(super) fn emit_external_study_scenes(
        &self,
        pane_index: usize,
        hpr: f64,
        vpr: f64,
        prims: &mut Vec<Prim>,
        points: &mut Vec<[f32; 2]>,
    ) {
        if self.external_study_scenes.is_empty() && self.external_study_overlays.is_empty() {
            return;
        }
        let Some(pane) = self.panes.get(pane_index) else {
            return;
        };
        let pane_width = if self.pane_w > 0.0 {
            self.pane_w
        } else {
            self.time_scale.width()
        }
        .max(1.0);
        let pane_height = pane.height.max(1.0);
        let font_family = self.options.get().layout.font_family.clone();
        let font_size = self.options.get().layout.font_size.max(10.0);

        for (&study_id, overlay) in &self.external_study_overlays {
            if self.external_study_visible(study_id) == Some(false) {
                continue;
            }
            let binding = self.resolve_external_study_binding(study_id);
            if binding.pane_index != pane_index {
                continue;
            }
            self.emit_study_background_colors(
                &overlay.background_colors,
                pane_width,
                pane_height,
                hpr,
                vpr,
                prims,
            );
            for fill in &overlay.fills {
                self.emit_study_fill(study_id, fill, pane_width, hpr, vpr, prims, points);
            }
            for level in &overlay.levels {
                self.emit_study_level(
                    binding,
                    level,
                    pane_width,
                    &font_family,
                    font_size,
                    hpr,
                    vpr,
                    prims,
                );
            }
        }

        for (&study_id, scene) in &self.external_study_scenes {
            if self.external_study_visible(study_id) == Some(false) {
                continue;
            }
            let binding = self.resolve_external_study_binding(study_id);
            if binding.pane_index != pane_index {
                continue;
            }
            // Emit line fills first so lines, boxes, labels, and tables paint crisply above them.
            for object in scene.values() {
                if let ExternalStudySceneObject::LineFill(fill) = object {
                    self.emit_study_scene_line_fill(
                        binding, scene, *fill, pane_width, hpr, vpr, prims, points,
                    );
                }
            }
            for object in scene.values() {
                match object {
                    ExternalStudySceneObject::Line(line) => {
                        self.emit_study_scene_line(
                            binding, line, pane_width, hpr, vpr, prims, points,
                        );
                    }
                    ExternalStudySceneObject::LineFill(_) => {}
                    ExternalStudySceneObject::Box(rect) => {
                        self.emit_study_scene_box(
                            binding,
                            rect,
                            pane_width,
                            &font_family,
                            font_size,
                            hpr,
                            vpr,
                            prims,
                        );
                    }
                    ExternalStudySceneObject::Polyline(poly) => {
                        self.emit_study_scene_polyline(
                            binding, poly, pane_width, hpr, vpr, prims, points,
                        );
                    }
                    ExternalStudySceneObject::Circle(circle) => {
                        self.emit_study_scene_circle(
                            binding,
                            circle,
                            pane_width,
                            &font_family,
                            font_size,
                            hpr,
                            vpr,
                            prims,
                        );
                    }
                    ExternalStudySceneObject::Label(label) => {
                        self.emit_study_scene_label(
                            binding,
                            label,
                            pane_width,
                            &font_family,
                            font_size,
                            hpr,
                            vpr,
                            prims,
                            points,
                        );
                    }
                    ExternalStudySceneObject::Table(table) => {
                        emit_study_scene_table(
                            table,
                            pane_width,
                            pane_height,
                            &font_family,
                            font_size,
                            hpr,
                            vpr,
                            prims,
                        );
                    }
                }
            }
        }
    }

    fn study_price_to_y(&self, binding: StudyPaneBinding, price: f64) -> Option<f64> {
        if !price.is_finite() {
            return None;
        }
        if let Some(series_id) = binding.reference_series_id
            && let Some(y) = self.series_price_to_coordinate(series_id, price)
        {
            return Some(y);
        }
        if binding.pane_index == 0
            && binding.scale_target == PriceScaleTarget::Right
            && let Some(y) = self.series_price_to_coordinate(0, price)
        {
            return Some(y);
        }
        let scale = self.price_scale_for(binding.pane_index, binding.scale_target)?;
        if scale.is_empty() {
            return None;
        }
        Some(scale.price_to_coordinate(price, 0.0))
    }

    fn study_time_to_x(&self, unix_nanos: i64) -> Option<f64> {
        let time_sec = (unix_nanos as f64) / (NANOS_PER_SECOND as f64);
        if !time_sec.is_finite() {
            return None;
        }
        if unix_nanos.rem_euclid(NANOS_PER_SECOND) == 0
            && let Some(x) = self.time_to_coordinate(time_sec)
            && x.is_finite()
        {
            return Some(x);
        }
        let times = self.data.merged_times();
        if times.is_empty() {
            return None;
        }
        let first_time = times[0] as f64;
        let last_idx = times.len() - 1;
        let last_time = times[last_idx] as f64;
        let spacing = self.time_scale.bar_spacing();
        if !spacing.is_finite() || spacing <= 0.0 {
            return None;
        }

        let mut step_sec = 60.0_f64;
        if times.len() >= 2 {
            let mut deltas = [0.0_f64; 9];
            let mut count = 0usize;
            let start = times.len().saturating_sub(10);
            for i in (start + 1)..times.len() {
                let d = (times[i] - times[i - 1]) as f64;
                if d > 0.0 && d.is_finite() {
                    deltas[count] = d;
                    count += 1;
                }
            }
            if count > 0 {
                let slice = &mut deltas[..count];
                slice.sort_by(f64::total_cmp);
                step_sec = slice[count / 2].max(1.0);
            }
        }

        if time_sec >= last_time {
            let last_x = self.time_scale.index_to_coordinate(last_idx as i64);
            let offset_bars = (time_sec - last_time) / step_sec;
            let x = last_x + offset_bars * spacing;
            return x.is_finite().then_some(x);
        }
        if time_sec <= first_time {
            let first_x = self.time_scale.index_to_coordinate(0);
            let offset_bars = (first_time - time_sec) / step_sec;
            let x = first_x - offset_bars * spacing;
            return x.is_finite().then_some(x);
        }

        let target_floor = time_sec.floor() as i64;
        let pos = times.partition_point(|&t| t < target_floor);
        if pos == 0 {
            let x = self.time_scale.index_to_coordinate(0);
            return x.is_finite().then_some(x);
        }
        let right_idx = pos.min(last_idx);
        let left_idx = right_idx.saturating_sub(1);
        let t0 = times[left_idx] as f64;
        let t1 = times[right_idx] as f64;
        let x0 = self.time_scale.index_to_coordinate(left_idx as i64);
        let x1 = self.time_scale.index_to_coordinate(right_idx as i64);
        let frac = if t1 > t0 {
            ((time_sec - t0) / (t1 - t0)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let x = x0 + (x1 - x0) * frac;
        x.is_finite().then_some(x)
    }

    fn study_x_to_logical(
        &self,
        raw_x: i64,
        x_anchor: ExternalStudyHorizontalAnchor,
        pane_width: f64,
    ) -> Option<f64> {
        match x_anchor {
            ExternalStudyHorizontalAnchor::Time => self.study_time_to_x(raw_x),
            ExternalStudyHorizontalAnchor::LeftEdgePx => {
                let x = (raw_x as f64) / EXTERNAL_STUDY_EDGE_PX_SCALE;
                x.is_finite().then_some(x)
            }
            ExternalStudyHorizontalAnchor::RightEdgePx => {
                let x = pane_width - (raw_x as f64) / EXTERNAL_STUDY_EDGE_PX_SCALE;
                x.is_finite().then_some(x)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn study_anchor_to_px(
        &self,
        binding: StudyPaneBinding,
        raw_x: i64,
        x_anchor: ExternalStudyHorizontalAnchor,
        price: f64,
        pane_width: f64,
        hpr: f64,
        vpr: f64,
    ) -> Option<[f32; 2]> {
        let x = self.study_x_to_logical(raw_x, x_anchor, pane_width)?;
        let y = self.study_price_to_y(binding, price)?;
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        Some([(x * hpr) as f32, (y * vpr) as f32])
    }

    fn emit_study_background_colors(
        &self,
        background_colors: &[(i64, u32)],
        pane_width: f64,
        pane_height: f64,
        hpr: f64,
        vpr: f64,
        prims: &mut Vec<Prim>,
    ) {
        let half_bar = (self.time_scale.bar_spacing() * 0.5 * hpr).max(1.0);
        let max_x = pane_width * hpr + half_bar * 2.0;
        let min_x = -half_bar * 2.0;
        let h = (pane_height * vpr).round().max(1.0) as i32;
        for &(ts_ns, color_rgba) in background_colors {
            if color_rgba == 0 {
                continue;
            }
            let Some(x) = self.study_time_to_x(ts_ns) else {
                continue;
            };
            let cx = x * hpr;
            if cx < min_x || cx > max_x {
                continue;
            }
            prims.push(Prim::Rect {
                rect: IRect {
                    x: (cx - half_bar).round() as i32,
                    y: 0,
                    w: (half_bar * 2.0).round().max(1.0) as i32,
                    h,
                },
                color: unpack_rgba(color_rgba),
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_study_level(
        &self,
        binding: StudyPaneBinding,
        level: &ExternalStudyLevel,
        pane_width: f64,
        font_family: &str,
        font_size: f64,
        hpr: f64,
        vpr: f64,
        prims: &mut Vec<Prim>,
    ) {
        let Some(y) = self.study_price_to_y(binding, level.value) else {
            return;
        };
        if !y.is_finite() {
            return;
        }
        let y_px = (y * vpr).round() as i32;
        let x1 = (pane_width * hpr).round().max(1.0) as i32;
        let style = to_render_line_style(level.style);
        let color = unpack_rgba(level.color_rgba);
        prims.push(Prim::HLine {
            y: y_px,
            x0: 0,
            x1,
            width: (1.0 * vpr).round().max(1.0) as i32,
            style,
            color,
        });
        if let Some(title) = level.title.as_deref()
            && !title.is_empty()
        {
            prims.push(Prim::Text {
                x: (x1 as f32 - (8.0 * hpr) as f32).max(0.0),
                y: y_px as f32 - (8.0 * vpr) as f32,
                text: title.to_owned(),
                color,
                size: ((font_size * 0.88).max(9.0) * vpr) as f32,
                family: font_family.to_owned(),
                align: TextAlign::Right,
                weight: 500,
                italic: false,
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_study_fill(
        &self,
        study_id: u64,
        fill: &ExternalStudyFill,
        pane_width: f64,
        hpr: f64,
        vpr: f64,
        prims: &mut Vec<Prim>,
        points: &mut Vec<[f32; 2]>,
    ) {
        let (Some(first), Some(second)) = (
            self.external_study_output_info(study_id, fill.first_output_index),
            self.external_study_output_info(study_id, fill.second_output_index),
        ) else {
            return;
        };
        let d1 = self.series_data(first.series_id);
        let d2 = self.series_data(second.series_id);
        if d1.len() < 2 || d2.len() < 2 {
            return;
        }

        let offset_1 = self
            .series_entry(first.series_id)
            .map_or(0, |s| s.bar_offset);
        let offset_2 = self
            .series_entry(second.series_id)
            .map_or(0, |s| s.bar_offset);
        let bar_offset_px = if offset_1 == offset_2 && offset_1 != 0 {
            (f64::from(offset_1) * self.time_scale.bar_spacing() * hpr) as f32
        } else {
            0.0
        };

        let margin_px = (self.time_scale.bar_spacing() * 3.0 * hpr).max(32.0);
        let min_x_px = (-margin_px) as f32;
        let max_x_px = (pane_width * hpr + margin_px) as f32;
        let default_top = unpack_rgba(fill.color_rgba);
        let gradient = fill.bottom_color_rgba.map(|bot| Gradient {
            top: default_top,
            bottom: unpack_rgba(bot),
        });

        let dynamic_lookup: BTreeMap<i64, u32> = fill
            .per_bar_colors
            .iter()
            .copied()
            .filter(|&(_, rgba)| (rgba & 0xFF) != 0)
            .map(|(ts_ns, rgba)| (ts_ns.div_euclid(NANOS_PER_SECOND), rgba))
            .collect();

        let flush_segment = |upper_pts: &mut Vec<[f32; 2]>,
                             lower_pts: &mut Vec<[f32; 2]>,
                             seg_color: Color,
                             prims: &mut Vec<Prim>,
                             points: &mut Vec<[f32; 2]>| {
            if upper_pts.len() >= 2 {
                let upper_first = points.len() as u32;
                points.extend_from_slice(upper_pts);
                let lower_first = points.len() as u32;
                points.extend_from_slice(lower_pts);
                if let Some(grad) = gradient
                    && dynamic_lookup.is_empty()
                {
                    prims.push(Prim::BandGradientFill {
                        upper_first,
                        lower_first,
                        point_count: upper_pts.len() as u32,
                        line_type: LineType::Simple,
                        gradient: grad,
                    });
                } else {
                    prims.push(Prim::BandFill {
                        upper_first,
                        lower_first,
                        point_count: upper_pts.len() as u32,
                        line_type: LineType::Simple,
                        fill: seg_color,
                    });
                }
            }
            upper_pts.clear();
            lower_pts.clear();
        };

        let mut upper_pts: Vec<[f32; 2]> = Vec::new();
        let mut lower_pts: Vec<[f32; 2]> = Vec::new();
        let mut current_color = default_top;
        let mut i1 = 0usize;
        let mut i2 = 0usize;

        while i1 < d1.len() && i2 < d2.len() {
            let p1 = &d1[i1];
            let p2 = &d2[i2];
            match p1.time.cmp(&p2.time) {
                std::cmp::Ordering::Less => {
                    flush_segment(&mut upper_pts, &mut lower_pts, current_color, prims, points);
                    i1 += 1;
                }
                std::cmp::Ordering::Greater => {
                    flush_segment(&mut upper_pts, &mut lower_pts, current_color, prims, points);
                    i2 += 1;
                }
                std::cmp::Ordering::Equal => {
                    i1 += 1;
                    i2 += 1;
                    if !p1.close.is_finite() || !p2.close.is_finite() {
                        flush_segment(&mut upper_pts, &mut lower_pts, current_color, prims, points);
                        continue;
                    }
                    let Some(x) = self.time_to_coordinate(p1.time as f64) else {
                        flush_segment(&mut upper_pts, &mut lower_pts, current_color, prims, points);
                        continue;
                    };
                    if !x.is_finite() {
                        flush_segment(&mut upper_pts, &mut lower_pts, current_color, prims, points);
                        continue;
                    }
                    let x_px = (x * hpr) as f32 + bar_offset_px;
                    if x_px < min_x_px {
                        continue;
                    }
                    let bar_color = dynamic_lookup
                        .get(&p1.time)
                        .map_or(default_top, |&c| unpack_rgba(c));
                    if x_px > max_x_px {
                        if let (Some(y1), Some(y2)) = (
                            self.series_price_to_coordinate(first.series_id, p1.close),
                            self.series_price_to_coordinate(second.series_id, p2.close),
                        ) && y1.is_finite()
                            && y2.is_finite()
                            && !upper_pts.is_empty()
                        {
                            upper_pts.push([x_px, (y1 * vpr) as f32]);
                            lower_pts.push([x_px, (y2 * vpr) as f32]);
                        }
                        break;
                    }
                    let (Some(y1), Some(y2)) = (
                        self.series_price_to_coordinate(first.series_id, p1.close),
                        self.series_price_to_coordinate(second.series_id, p2.close),
                    ) else {
                        flush_segment(&mut upper_pts, &mut lower_pts, current_color, prims, points);
                        continue;
                    };
                    if y1.is_finite() && y2.is_finite() {
                        let pt_u = [x_px, (y1 * vpr) as f32];
                        let pt_l = [x_px, (y2 * vpr) as f32];
                        if !upper_pts.is_empty() && bar_color != current_color {
                            upper_pts.push(pt_u);
                            lower_pts.push(pt_l);
                            flush_segment(
                                &mut upper_pts,
                                &mut lower_pts,
                                current_color,
                                prims,
                                points,
                            );
                        }
                        current_color = bar_color;
                        upper_pts.push(pt_u);
                        lower_pts.push(pt_l);
                    } else {
                        flush_segment(&mut upper_pts, &mut lower_pts, current_color, prims, points);
                    }
                }
            }
        }
        flush_segment(&mut upper_pts, &mut lower_pts, current_color, prims, points);
    }

    fn resolve_extended_line_px(
        &self,
        binding: StudyPaneBinding,
        line: &ExternalStudySceneLine,
        pane_width: f64,
        hpr: f64,
        vpr: f64,
    ) -> Option<([f32; 2], [f32; 2])> {
        let (mut p1, mut p2) = (
            self.study_anchor_to_px(
                binding,
                line.x1_unix_nanos,
                line.x_anchor,
                line.y1,
                pane_width,
                hpr,
                vpr,
            )?,
            self.study_anchor_to_px(
                binding,
                line.x2_unix_nanos,
                line.x_anchor,
                line.y2,
                pane_width,
                hpr,
                vpr,
            )?,
        );
        let dx = p2[0] - p1[0];
        let dy = p2[1] - p1[1];
        let max_x = (pane_width * hpr) as f32;
        if !line.extend_left && !line.extend_right {
            let min_lx = p1[0].min(p2[0]);
            let max_lx = p1[0].max(p2[0]);
            if max_lx < -4.0 || min_lx > max_x + 4.0 {
                return None;
            }
        }
        if dx.abs() > 1e-4 {
            let slope = dy / dx;
            if line.extend_left {
                let target_x = 0.0_f32;
                let target_y = p1[1] + (target_x - p1[0]) * slope;
                if dx > 0.0 {
                    p1 = [target_x, target_y];
                } else {
                    p2 = [target_x, target_y];
                }
            }
            if line.extend_right {
                let target_x = max_x;
                let target_y = p1[1] + (target_x - p1[0]) * slope;
                if dx > 0.0 {
                    p2 = [target_x, target_y];
                } else {
                    p1 = [target_x, target_y];
                }
            }
        } else if dy.abs() <= 1e-4 && (line.extend_left || line.extend_right) {
            if line.extend_left {
                p1[0] = 0.0;
            }
            if line.extend_right {
                p2[0] = max_x;
            }
        }
        Some((p1, p2))
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_study_scene_line_fill(
        &self,
        binding: StudyPaneBinding,
        scene: &BTreeMap<u64, ExternalStudySceneObject>,
        fill: ExternalStudySceneLineFill,
        pane_width: f64,
        hpr: f64,
        vpr: f64,
        prims: &mut Vec<Prim>,
        points: &mut Vec<[f32; 2]>,
    ) {
        if (fill.color_rgba & 0xFF) == 0 || fill.first_object_id == fill.second_object_id {
            return;
        }
        let (Some(ExternalStudySceneObject::Line(l1)), Some(ExternalStudySceneObject::Line(l2))) = (
            scene.get(&fill.first_object_id),
            scene.get(&fill.second_object_id),
        ) else {
            return;
        };
        let (Some((a1, a2)), Some((b1, b2))) = (
            self.resolve_extended_line_px(binding, l1, pane_width, hpr, vpr),
            self.resolve_extended_line_px(binding, l2, pane_width, hpr, vpr),
        ) else {
            return;
        };
        let (l1_left, l1_right) = if a1[0] <= a2[0] { (a1, a2) } else { (a2, a1) };
        let (l2_left, l2_right) = if b1[0] <= b2[0] { (b1, b2) } else { (b2, b1) };
        let x_start = l1_left[0].max(l2_left[0]);
        let x_end = l1_right[0].min(l2_right[0]);
        if x_end - x_start < 0.5 {
            return;
        }
        let interp_y = |left: [f32; 2], right: [f32; 2], x: f32| -> f32 {
            let span = right[0] - left[0];
            if span.abs() < 1e-4 {
                left[1]
            } else {
                left[1] + ((x - left[0]) / span) * (right[1] - left[1])
            }
        };
        let u0 = [x_start, interp_y(l1_left, l1_right, x_start)];
        let u1 = [x_end, interp_y(l1_left, l1_right, x_end)];
        let v0 = [x_start, interp_y(l2_left, l2_right, x_start)];
        let v1 = [x_end, interp_y(l2_left, l2_right, x_end)];
        let first_point = points.len() as u32;
        points.extend_from_slice(&[u0, u1, v1, u0, v1, v0]);
        prims.push(Prim::MeshFill {
            first_point,
            point_count: 6,
            color: unpack_rgba(fill.color_rgba),
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_study_scene_line(
        &self,
        binding: StudyPaneBinding,
        line: &ExternalStudySceneLine,
        pane_width: f64,
        hpr: f64,
        vpr: f64,
        prims: &mut Vec<Prim>,
        points: &mut Vec<[f32; 2]>,
    ) {
        let Some((p1, p2)) = self.resolve_extended_line_px(binding, line, pane_width, hpr, vpr)
        else {
            return;
        };
        let color = unpack_rgba(line.color_rgba);
        let style = to_render_line_style(line.style);
        if (p2[0] - p1[0]).abs() < 0.5 {
            let y0 = p1[1].min(p2[1]).round() as i32;
            let y1 = p1[1].max(p2[1]).round() as i32;
            if y1 > y0 {
                prims.push(Prim::VLine {
                    x: p1[0].round() as i32,
                    y0,
                    y1,
                    width: (f64::from(line.width.max(1)) * hpr).round().max(1.0) as i32,
                    style,
                    color,
                });
            }
            return;
        }
        if (p2[1] - p1[1]).abs() < 0.5 {
            let x0 = p1[0].min(p2[0]).round() as i32;
            let x1 = p1[0].max(p2[0]).round() as i32;
            if x1 > x0 {
                prims.push(Prim::HLine {
                    y: p1[1].round() as i32,
                    x0,
                    x1,
                    width: (f64::from(line.width.max(1)) * vpr).round().max(1.0) as i32,
                    style,
                    color,
                });
            }
            return;
        }
        let first_point = points.len() as u32;
        points.push(p1);
        points.push(p2);
        prims.push(Prim::Polyline {
            first_point,
            point_count: 2,
            width: (f64::from(line.width.max(1)) * hpr) as f32,
            style,
            line_type: LineType::Simple,
            color,
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_study_scene_box(
        &self,
        binding: StudyPaneBinding,
        rect: &ExternalStudySceneBox,
        pane_width: f64,
        font_family: &str,
        font_size: f64,
        hpr: f64,
        vpr: f64,
        prims: &mut Vec<Prim>,
    ) {
        let (Some(p1), Some(p2)) = (
            self.study_anchor_to_px(
                binding,
                rect.left_unix_nanos,
                rect.x_anchor,
                rect.top,
                pane_width,
                hpr,
                vpr,
            ),
            self.study_anchor_to_px(
                binding,
                rect.right_unix_nanos,
                rect.x_anchor,
                rect.bottom,
                pane_width,
                hpr,
                vpr,
            ),
        ) else {
            return;
        };
        let pane_max_x = (pane_width * hpr) as f32;
        let min_x = if rect.extend_left {
            0.0
        } else {
            p1[0].min(p2[0])
        };
        let max_x = if rect.extend_right {
            pane_max_x
        } else {
            p1[0].max(p2[0])
        };
        if max_x < -4.0 || min_x > pane_max_x + 4.0 {
            return;
        }
        let x0 = min_x.max(0.0).round() as i32;
        let y0 = p1[1].min(p2[1]).round() as i32;
        let x1 = max_x.min(pane_max_x).round() as i32;
        let y1 = p1[1].max(p2[1]).round() as i32;
        let w = (x1 - x0).max(1);
        let h = (y1 - y0).max(1);
        let irect = IRect { x: x0, y: y0, w, h };

        if let Some(fill) = rect.fill_color_rgba
            && (fill & 0xFF) != 0
        {
            prims.push(Prim::Rect {
                rect: irect,
                color: unpack_rgba(fill),
            });
        }
        if let Some(border) = rect.border_color_rgba
            && (border & 0xFF) != 0
            && rect.border_width > 0
        {
            let bw = (f64::from(rect.border_width) * hpr.min(vpr))
                .round()
                .max(1.0) as i32;
            let bcol = unpack_rgba(border);
            match rect.border_style {
                ExternalStudyLineStyle::Solid => {
                    prims.push(Prim::RectFrame {
                        rect: irect,
                        border: bw,
                        color: bcol,
                    });
                }
                ExternalStudyLineStyle::Dashed | ExternalStudyLineStyle::Dotted => {
                    let style = to_render_line_style(rect.border_style);
                    prims.push(Prim::HLine {
                        y: y0,
                        x0,
                        x1: x0 + w,
                        width: bw,
                        style,
                        color: bcol,
                    });
                    prims.push(Prim::HLine {
                        y: y0 + h,
                        x0,
                        x1: x0 + w,
                        width: bw,
                        style,
                        color: bcol,
                    });
                    prims.push(Prim::VLine {
                        x: x0,
                        y0,
                        y1: y0 + h,
                        width: bw,
                        style,
                        color: bcol,
                    });
                    prims.push(Prim::VLine {
                        x: x0 + w,
                        y0,
                        y1: y0 + h,
                        width: bw,
                        style,
                        color: bcol,
                    });
                }
            }
        }
        if let Some(text) = rect.text.as_deref()
            && !text.is_empty()
        {
            let logical_tsize = (font_size * rect.text_size.scale_factor()).max(8.5);
            let tsize = (logical_tsize * vpr) as f32;
            let default_pad = match rect.text_overflow {
                ExternalStudyTextOverflow::Visible => 6.0,
                ExternalStudyTextOverflow::Clip | ExternalStudyTextOverflow::Hide => 4.0,
            };
            let pad_logical = rect
                .text_padding
                .filter(|p| p.is_finite() && *p >= 0.0)
                .unwrap_or(default_pad);
            let pad_x = (pad_logical * hpr) as f32;
            let pad_y = (4.0 * vpr) as f32;

            let should_emit = match rect.text_overflow {
                ExternalStudyTextOverflow::Visible => w >= (16.0 * hpr) as i32,
                ExternalStudyTextOverflow::Clip => w > 0 && h > 0,
                ExternalStudyTextOverflow::Hide => {
                    let measured_w =
                        self.measure_text_run(text, logical_tsize, font_family, 600, false) * hpr;
                    let avail_w = f64::from(w) - 2.0 * f64::from(pad_x);
                    avail_w >= measured_w && f64::from(h) >= f64::from(tsize)
                }
            };
            if !should_emit {
                return;
            }

            let (tx, align) = match rect.text_halign {
                ExternalStudyTextAlign::Left => (x0 as f32 + pad_x, TextAlign::Left),
                ExternalStudyTextAlign::Center => (x0 as f32 + (w as f32) * 0.5, TextAlign::Center),
                ExternalStudyTextAlign::Right => ((x0 + w) as f32 - pad_x, TextAlign::Right),
            };
            let ty = match rect.text_valign {
                ExternalStudyTextVAlign::Top => y0 as f32 + pad_y + tsize * 0.5,
                ExternalStudyTextVAlign::Middle => y0 as f32 + (h as f32) * 0.5,
                ExternalStudyTextVAlign::Bottom => (y0 + h) as f32 - pad_y - tsize * 0.5,
            };
            let tcol = if rect.text_auto_contrast {
                let surface = Color::parse_css(&self.options.get().layout.background.color)
                    .unwrap_or(Color::rgb(0, 0, 0));
                let fill = rect
                    .fill_color_rgba
                    .filter(|&c| (c & 0xFF) != 0)
                    .map(unpack_rgba)
                    .unwrap_or(Color::rgba(0, 0, 0, 0));
                fill.contrast_srgb_over(surface)
            } else {
                unpack_rgba(
                    rect.text_color_rgba
                        .or(rect.border_color_rgba)
                        .unwrap_or(0xE2E8_F0FF),
                )
            };
            let clip_text = rect.text_overflow == ExternalStudyTextOverflow::Clip;
            if clip_text {
                prims.push(Prim::PushClip { rect: irect });
            }
            prims.push(Prim::Text {
                x: tx.round(),
                y: ty.round(),
                text: text.to_owned(),
                color: tcol,
                size: tsize,
                family: font_family.to_owned(),
                align,
                weight: 600,
                italic: false,
            });
            if clip_text {
                prims.push(Prim::PopClip);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_study_scene_polyline(
        &self,
        binding: StudyPaneBinding,
        poly: &ExternalStudyScenePolyline,
        pane_width: f64,
        hpr: f64,
        vpr: f64,
        prims: &mut Vec<Prim>,
        points: &mut Vec<[f32; 2]>,
    ) {
        if poly.points.len() < 2 {
            return;
        }
        let mut pts = Vec::with_capacity(poly.points.len() + 1);
        for &(raw_x, price) in &poly.points {
            if let Some(pt) =
                self.study_anchor_to_px(binding, raw_x, poly.x_anchor, price, pane_width, hpr, vpr)
            {
                pts.push(pt);
            }
        }
        if pts.len() < 2 {
            return;
        }
        if poly.closed
            && let Some(fill_rgba) = poly.fill_color_rgba
            && (fill_rgba & 0xFF) != 0
            && pts.len() >= 3
        {
            let fill_first = points.len() as u32;
            triangulate_polygon_ear_clip(&pts, points);
            let fill_count = points.len() as u32 - fill_first;
            if fill_count > 0 {
                prims.push(Prim::MeshFill {
                    first_point: fill_first,
                    point_count: fill_count,
                    color: unpack_rgba(fill_rgba),
                });
            }
        }
        let first_point = points.len() as u32;
        points.extend_from_slice(&pts);
        if poly.closed {
            points.push(pts[0]);
        }
        let point_count = points.len() as u32 - first_point;
        prims.push(Prim::Polyline {
            first_point,
            point_count,
            width: (f64::from(poly.width.max(1)) * hpr) as f32,
            style: to_render_line_style(poly.style),
            line_type: LineType::Simple,
            color: unpack_rgba(poly.line_color_rgba),
        });
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    fn emit_study_scene_circle(
        &self,
        binding: StudyPaneBinding,
        circle: &ExternalStudySceneCircle,
        pane_width: f64,
        font_family: &str,
        font_size: f64,
        hpr: f64,
        vpr: f64,
        prims: &mut Vec<Prim>,
    ) {
        let Some(anchor) = self.study_anchor_to_px(
            binding,
            circle.x_unix_nanos,
            circle.x_anchor,
            circle.y,
            pane_width,
            hpr,
            vpr,
        ) else {
            return;
        };
        let scale = hpr.min(vpr);
        let radius = (circle.radius_px * scale) as f32;
        if !radius.is_finite() || radius <= 0.0 {
            return;
        }
        let cx = anchor[0] + (circle.dx_px * hpr) as f32;
        let cy = anchor[1] + (circle.dy_px * vpr) as f32;
        if !cx.is_finite() || !cy.is_finite() {
            return;
        }
        let fill = circle
            .fill_color_rgba
            .filter(|&c| (c & 0xFF) != 0)
            .map(unpack_rgba)
            .unwrap_or(Color::rgba(0, 0, 0, 0));
        let (stroke_width, stroke) = match circle.border_color_rgba.filter(|&c| (c & 0xFF) != 0) {
            Some(c) if circle.border_width > 0 => (
                (f64::from(circle.border_width) * scale) as f32,
                unpack_rgba(c),
            ),
            _ => (0.0, Color::rgba(0, 0, 0, 0)),
        };
        prims.push(Prim::CircleSector {
            cx,
            cy,
            radius,
            start_angle_rad: circle.start_angle_rad as f32,
            sweep_angle_rad: circle.sweep_angle_rad as f32,
            fill,
            stroke_width,
            stroke,
        });

        if let Some(text) = circle.text.as_deref()
            && !text.is_empty()
        {
            let logical_tsize = (font_size * circle.text_size.scale_factor()).max(8.5);
            let tsize = (logical_tsize * vpr) as f32;
            let diameter = f64::from(radius) * 2.0;
            let pad_x = (4.0 * hpr) as f32;
            let should_emit = match circle.text_overflow {
                ExternalStudyTextOverflow::Visible => true,
                ExternalStudyTextOverflow::Clip => radius > 0.0,
                ExternalStudyTextOverflow::Hide => {
                    let measured_w =
                        self.measure_text_run(text, logical_tsize, font_family, 600, false) * hpr;
                    let avail_w = diameter - 2.0 * f64::from(pad_x);
                    avail_w >= measured_w && diameter >= f64::from(tsize)
                }
            };
            if !should_emit {
                return;
            }
            let tcol = if circle.text_auto_contrast {
                let surface = Color::parse_css(&self.options.get().layout.background.color)
                    .unwrap_or(Color::rgb(0, 0, 0));
                fill.contrast_srgb_over(surface)
            } else {
                unpack_rgba(
                    circle
                        .text_color_rgba
                        .or(circle.border_color_rgba)
                        .unwrap_or(0xE2E8_F0FF),
                )
            };
            let clip_text = circle.text_overflow == ExternalStudyTextOverflow::Clip;
            if clip_text {
                let left = (cx - radius).floor() as i32;
                let top = (cy - radius).floor() as i32;
                let side = (diameter.ceil() as i32).max(1);
                prims.push(Prim::PushClip {
                    rect: IRect {
                        x: left,
                        y: top,
                        w: side,
                        h: side,
                    },
                });
            }
            prims.push(Prim::Text {
                x: cx.round(),
                y: cy.round(),
                text: text.to_owned(),
                color: tcol,
                size: tsize,
                family: font_family.to_owned(),
                align: TextAlign::Center,
                weight: 600,
                italic: false,
            });
            if clip_text {
                prims.push(Prim::PopClip);
            }
        }
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    fn emit_study_scene_label(
        &self,
        binding: StudyPaneBinding,
        label: &ExternalStudySceneLabel,
        pane_width: f64,
        font_family: &str,
        font_size: f64,
        hpr: f64,
        vpr: f64,
        prims: &mut Vec<Prim>,
        points: &mut Vec<[f32; 2]>,
    ) {
        let Some(anchor) = self.study_anchor_to_px(
            binding,
            label.x_unix_nanos,
            label.x_anchor,
            label.y,
            pane_width,
            hpr,
            vpr,
        ) else {
            return;
        };
        let scale = label.size.scale_factor();
        let text_size = ((font_size * scale).max(8.5) * vpr) as f32;
        let wick_gap = (6.0 * vpr) as f32;
        let ax = anchor[0].round();
        let ay = anchor[1].round();

        let is_vector_shape = matches!(
            label.shape,
            ExternalStudyLabelShape::Circle
                | ExternalStudyLabelShape::TriangleUp
                | ExternalStudyLabelShape::TriangleDown
                | ExternalStudyLabelShape::ArrowUp
                | ExternalStudyLabelShape::ArrowDown
                | ExternalStudyLabelShape::Diamond
                | ExternalStudyLabelShape::Square
                | ExternalStudyLabelShape::Cross
                | ExternalStudyLabelShape::Flag
        );

        if is_vector_shape {
            let r = ((5.5 * scale).max(3.5) * hpr.min(vpr)) as f32;
            let cy = match label.placement {
                ExternalStudyLabelPlacement::Above => (ay - wick_gap - r).round(),
                ExternalStudyLabelPlacement::Below => (ay + wick_gap + r).round(),
                _ => ay,
            };
            let shape_col = unpack_rgba(
                label
                    .background_color_rgba
                    .filter(|&c| (c & 0xFF) != 0)
                    .unwrap_or(label.text_color_rgba),
            );
            match label.shape {
                ExternalStudyLabelShape::Circle => {
                    prims.push(Prim::Circle {
                        cx: ax,
                        cy,
                        radius: r,
                        fill: shape_col,
                        stroke_width: 0.0,
                        stroke: shape_col,
                    });
                }
                ExternalStudyLabelShape::TriangleUp => {
                    prims.push(Prim::Triangle {
                        a: [ax, cy - r],
                        b: [ax - r * 1.05, cy + r * 0.9],
                        c: [ax + r * 1.05, cy + r * 0.9],
                        color: shape_col,
                    });
                }
                ExternalStudyLabelShape::TriangleDown => {
                    prims.push(Prim::Triangle {
                        a: [ax, cy + r],
                        b: [ax - r * 1.05, cy - r * 0.9],
                        c: [ax + r * 1.05, cy - r * 0.9],
                        color: shape_col,
                    });
                }
                ExternalStudyLabelShape::ArrowUp => {
                    let stem_w = (r * 0.42).max(1.5);
                    let first = points.len() as u32;
                    points.extend_from_slice(&[
                        [ax, cy - r * 1.2],
                        [ax - r * 1.05, cy - r * 0.05],
                        [ax + r * 1.05, cy - r * 0.05],
                        [ax - stem_w, cy - r * 0.05],
                        [ax + stem_w, cy - r * 0.05],
                        [ax + stem_w, cy + r * 1.15],
                        [ax - stem_w, cy - r * 0.05],
                        [ax + stem_w, cy + r * 1.15],
                        [ax - stem_w, cy + r * 1.15],
                    ]);
                    prims.push(Prim::MeshFill {
                        first_point: first,
                        point_count: 9,
                        color: shape_col,
                    });
                }
                ExternalStudyLabelShape::ArrowDown => {
                    let stem_w = (r * 0.42).max(1.5);
                    let first = points.len() as u32;
                    points.extend_from_slice(&[
                        [ax, cy + r * 1.2],
                        [ax - r * 1.05, cy + r * 0.05],
                        [ax + r * 1.05, cy + r * 0.05],
                        [ax - stem_w, cy - r * 1.15],
                        [ax + stem_w, cy - r * 1.15],
                        [ax + stem_w, cy + r * 0.05],
                        [ax - stem_w, cy - r * 1.15],
                        [ax + stem_w, cy + r * 0.05],
                        [ax - stem_w, cy + r * 0.05],
                    ]);
                    prims.push(Prim::MeshFill {
                        first_point: first,
                        point_count: 9,
                        color: shape_col,
                    });
                }
                ExternalStudyLabelShape::Diamond => {
                    let first = points.len() as u32;
                    points.extend_from_slice(&[
                        [ax, cy - r * 1.1],
                        [ax + r * 1.0, cy],
                        [ax, cy + r * 1.1],
                        [ax, cy - r * 1.1],
                        [ax, cy + r * 1.1],
                        [ax - r * 1.0, cy],
                    ]);
                    prims.push(Prim::MeshFill {
                        first_point: first,
                        point_count: 6,
                        color: shape_col,
                    });
                }
                ExternalStudyLabelShape::Square => {
                    let s = r.round().max(2.0) as i32;
                    prims.push(Prim::Rect {
                        rect: IRect {
                            x: ax.round() as i32 - s,
                            y: cy.round() as i32 - s,
                            w: s * 2,
                            h: s * 2,
                        },
                        color: shape_col,
                    });
                }
                ExternalStudyLabelShape::Cross => {
                    let sw = (2.0 * hpr.min(vpr)).max(1.5) as f32;
                    let f1 = points.len() as u32;
                    points.extend_from_slice(&[[ax - r, cy - r], [ax + r, cy + r]]);
                    prims.push(Prim::Polyline {
                        first_point: f1,
                        point_count: 2,
                        width: sw,
                        style: LineStyle::Solid,
                        line_type: LineType::Simple,
                        color: shape_col,
                    });
                    let f2 = points.len() as u32;
                    points.extend_from_slice(&[[ax - r, cy + r], [ax + r, cy - r]]);
                    prims.push(Prim::Polyline {
                        first_point: f2,
                        point_count: 2,
                        width: sw,
                        style: LineStyle::Solid,
                        line_type: LineType::Simple,
                        color: shape_col,
                    });
                }
                ExternalStudyLabelShape::Flag => {
                    let pole_x = (ax - r * 0.6).round() as i32;
                    prims.push(Prim::VLine {
                        x: pole_x,
                        y0: (cy - r * 1.2).round() as i32,
                        y1: (cy + r * 1.2).round() as i32,
                        width: (1.5 * hpr).round().max(1.0) as i32,
                        style: LineStyle::Solid,
                        color: shape_col,
                    });
                    prims.push(Prim::Triangle {
                        a: [pole_x as f32, cy - r * 1.2],
                        b: [ax + r * 1.0, cy - r * 0.45],
                        c: [pole_x as f32, cy + r * 0.25],
                        color: shape_col,
                    });
                }
                _ => {}
            }
            if !label.text.is_empty() {
                let ty = match label.placement {
                    ExternalStudyLabelPlacement::Above => {
                        cy - r - text_size * 0.65 - (2.0 * vpr) as f32
                    }
                    ExternalStudyLabelPlacement::Below => {
                        cy + r + text_size * 0.65 + (2.0 * vpr) as f32
                    }
                    _ => cy - r - text_size * 0.65 - (2.0 * vpr) as f32,
                };
                prims.push(Prim::Text {
                    x: ax,
                    y: ty.round(),
                    text: label.text.clone(),
                    color: unpack_rgba(label.text_color_rgba),
                    size: text_size * 0.92,
                    family: font_family.to_owned(),
                    align: TextAlign::Center,
                    weight: 600,
                    italic: false,
                });
            }
            return;
        }

        if label.shape == ExternalStudyLabelShape::TextOnly {
            if label.text.is_empty() {
                return;
            }
            let (tx, ty, align) = match label.placement {
                ExternalStudyLabelPlacement::Above => {
                    (ax, ay - wick_gap - text_size * 0.5, TextAlign::Center)
                }
                ExternalStudyLabelPlacement::Below => {
                    (ax, ay + wick_gap + text_size * 0.5, TextAlign::Center)
                }
                ExternalStudyLabelPlacement::Left => (ax - wick_gap, ay, TextAlign::Right),
                ExternalStudyLabelPlacement::Right => (ax + wick_gap, ay, TextAlign::Left),
                ExternalStudyLabelPlacement::Center => (ax, ay, TextAlign::Center),
            };
            prims.push(Prim::Text {
                x: tx.round(),
                y: ty.round(),
                text: label.text.clone(),
                color: unpack_rgba(label.text_color_rgba),
                size: text_size,
                family: font_family.to_owned(),
                align,
                weight: 600,
                italic: false,
            });
            return;
        }

        let pad_x = (6.0 * hpr) as f32;
        let pad_y = (3.5 * vpr) as f32;
        let tip = (5.0 * vpr) as f32;
        let est_text_w = estimate_text_width(&label.text, text_size);
        let est_w = (est_text_w + pad_x * 2.0).max((14.0 * hpr) as f32).round();
        let est_h = (text_size + pad_y * 2.0).round();
        let bg_color = label.background_color_rgba.filter(|&bg| (bg & 0xFF) != 0);
        let has_callout = matches!(
            label.shape,
            ExternalStudyLabelShape::CalloutUp
                | ExternalStudyLabelShape::CalloutDown
                | ExternalStudyLabelShape::CalloutLeft
                | ExternalStudyLabelShape::CalloutRight
        );
        let offset_y = if has_callout {
            tip + (2.0 * vpr) as f32
        } else {
            wick_gap
        };

        let (text_x, text_y, align, rect_x, rect_y) = match label.placement {
            ExternalStudyLabelPlacement::Above => {
                let cy = (ay - offset_y - est_h * 0.5).round();
                (
                    ax,
                    cy,
                    TextAlign::Center,
                    (ax - est_w * 0.5).round(),
                    (cy - est_h * 0.5).round(),
                )
            }
            ExternalStudyLabelPlacement::Below => {
                let cy = (ay + offset_y + est_h * 0.5).round();
                (
                    ax,
                    cy,
                    TextAlign::Center,
                    (ax - est_w * 0.5).round(),
                    (cy - est_h * 0.5).round(),
                )
            }
            ExternalStudyLabelPlacement::Right => {
                let rx = (ax + offset_y).round();
                let (tx, al) = if bg_color.is_some() {
                    ((rx + est_w * 0.5).round(), TextAlign::Center)
                } else {
                    (rx, TextAlign::Left)
                };
                (tx, ay, al, rx, (ay - est_h * 0.5).round())
            }
            ExternalStudyLabelPlacement::Left => {
                let rx = (ax - offset_y - est_w).round();
                let (tx, al) = if bg_color.is_some() {
                    ((rx + est_w * 0.5).round(), TextAlign::Center)
                } else {
                    ((ax - offset_y).round(), TextAlign::Right)
                };
                (tx, ay, al, rx, (ay - est_h * 0.5).round())
            }
            ExternalStudyLabelPlacement::Center => (
                ax,
                ay,
                TextAlign::Center,
                (ax - est_w * 0.5).round(),
                (ay - est_h * 0.5).round(),
            ),
        };

        if let Some(bg) = bg_color {
            let fill = unpack_rgba(bg);
            let radius = (4.0 * hpr) as f32;
            prims.push(Prim::RoundRect {
                x: rect_x,
                y: rect_y,
                w: est_w,
                h: est_h,
                radii: [radius; 4],
                fill,
                border_width: 0.0,
                border_color: Color::rgba(0, 0, 0, 0),
            });
            match label.shape {
                ExternalStudyLabelShape::CalloutDown => {
                    prims.push(Prim::Triangle {
                        a: [ax - tip, rect_y + est_h - 0.5],
                        b: [ax + tip, rect_y + est_h - 0.5],
                        c: [ax, rect_y + est_h + tip],
                        color: fill,
                    });
                }
                ExternalStudyLabelShape::CalloutUp => {
                    prims.push(Prim::Triangle {
                        a: [ax - tip, rect_y + 0.5],
                        b: [ax + tip, rect_y + 0.5],
                        c: [ax, rect_y - tip],
                        color: fill,
                    });
                }
                ExternalStudyLabelShape::CalloutLeft => {
                    prims.push(Prim::Triangle {
                        a: [rect_x + est_w - 0.5, ay - tip * 0.8],
                        b: [rect_x + est_w - 0.5, ay + tip * 0.8],
                        c: [rect_x + est_w + tip, ay],
                        color: fill,
                    });
                }
                ExternalStudyLabelShape::CalloutRight => {
                    prims.push(Prim::Triangle {
                        a: [rect_x + 0.5, ay - tip * 0.8],
                        b: [rect_x + 0.5, ay + tip * 0.8],
                        c: [rect_x - tip, ay],
                        color: fill,
                    });
                }
                _ => {}
            }
        }
        if !label.text.is_empty() {
            prims.push(Prim::Text {
                x: text_x,
                y: text_y,
                text: label.text.clone(),
                color: unpack_rgba(label.text_color_rgba),
                size: text_size,
                family: font_family.to_owned(),
                align,
                weight: 600,
                italic: false,
            });
        }
    }
}

fn estimate_text_width(text: &str, font_size_px: f32) -> f32 {
    let mut units = 0.0_f32;
    for ch in text.chars() {
        units += if matches!(
            ch,
            'i' | 'l' | 'I' | '1' | '.' | ',' | ':' | ';' | '|' | '!' | ' '
        ) {
            0.32
        } else if ch.is_ascii_uppercase() || matches!(ch, 'w' | 'm' | '%' | '@' | '—') {
            0.66
        } else if ch.is_ascii() {
            0.55
        } else {
            0.95
        };
    }
    units * font_size_px
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn emit_study_scene_table(
    table: &ExternalStudySceneTable,
    pane_width: f64,
    pane_height: f64,
    font_family: &str,
    font_size: f64,
    hpr: f64,
    vpr: f64,
    prims: &mut Vec<Prim>,
) {
    let rows = usize::from(table.rows);
    let cols = usize::from(table.cols);
    if rows == 0 || cols == 0 || table.cells.is_empty() {
        return;
    }
    let base_text_size = ((font_size * 0.88).max(9.5) * vpr) as f32;
    let pad_x = (8.0 * hpr) as f32;
    let min_col_w = (32.0 * hpr) as f32;
    let max_col_w = (220.0 * hpr) as f32;
    let mut col_widths = vec![min_col_w; cols];
    let mut row_heights = vec![(21.0 * vpr) as f32; rows];

    for cell in &table.cells {
        let r = usize::from(cell.row);
        let c = usize::from(cell.col);
        if r >= rows || c >= cols {
            continue;
        }
        let cspan = usize::from(cell.colspan.max(1)).min(cols - c);
        let rspan = usize::from(cell.rowspan.max(1)).min(rows - r);
        let csize = base_text_size * (cell.text_size.scale_factor() as f32);
        if rspan == 1 {
            row_heights[r] = row_heights[r].max((csize + (9.0 * vpr) as f32).round());
        }
        let est = estimate_text_width(&cell.text, csize) + pad_x * 2.0;
        if cspan == 1 {
            col_widths[c] = col_widths[c].max(est.clamp(min_col_w, max_col_w));
        } else {
            let per_col = (est / (cspan as f32)).clamp(min_col_w, max_col_w);
            for slot in &mut col_widths[c..(c + cspan)] {
                *slot = (*slot).max(per_col);
            }
        }
    }

    let mut col_offsets = Vec::with_capacity(cols + 1);
    let mut total_w = 0.0_f32;
    for &w in &col_widths {
        col_offsets.push(total_w);
        total_w += w;
    }
    col_offsets.push(total_w);

    let mut row_offsets = Vec::with_capacity(rows + 1);
    let mut total_h = 0.0_f32;
    for &h in &row_heights {
        row_offsets.push(total_h);
        total_h += h;
    }
    row_offsets.push(total_h);

    let margin_x = (12.0 * hpr) as f32;
    let margin_y = (12.0 * vpr) as f32;
    let pw = (pane_width * hpr) as f32;
    let ph = (pane_height * vpr) as f32;

    let origin_x = match table.position {
        ExternalStudyTablePosition::TopLeft
        | ExternalStudyTablePosition::MiddleLeft
        | ExternalStudyTablePosition::BottomLeft => margin_x,
        ExternalStudyTablePosition::TopCenter
        | ExternalStudyTablePosition::MiddleCenter
        | ExternalStudyTablePosition::BottomCenter => ((pw - total_w) * 0.5).max(margin_x),
        ExternalStudyTablePosition::TopRight
        | ExternalStudyTablePosition::MiddleRight
        | ExternalStudyTablePosition::BottomRight => (pw - total_w - margin_x).max(margin_x),
    };
    let origin_y = match table.position {
        ExternalStudyTablePosition::TopLeft
        | ExternalStudyTablePosition::TopCenter
        | ExternalStudyTablePosition::TopRight => margin_y,
        ExternalStudyTablePosition::MiddleLeft
        | ExternalStudyTablePosition::MiddleCenter
        | ExternalStudyTablePosition::MiddleRight => ((ph - total_h) * 0.5).max(margin_y),
        ExternalStudyTablePosition::BottomLeft
        | ExternalStudyTablePosition::BottomCenter
        | ExternalStudyTablePosition::BottomRight => (ph - total_h - margin_y).max(margin_y),
    };

    let card_radius = (5.0 * hpr) as f32;
    let card_bg = table
        .background_color_rgba
        .filter(|&bg| (bg & 0xFF) != 0)
        .unwrap_or(0x0F17_2AE8);
    let bw_px = f64::from(table.border_width.max(1)) * hpr.min(vpr);
    prims.push(Prim::RoundRect {
        x: origin_x.round(),
        y: origin_y.round(),
        w: total_w.round().max(1.0),
        h: total_h.round().max(1.0),
        radii: [card_radius; 4],
        fill: unpack_rgba(card_bg),
        border_width: if table.border_color_rgba.is_some() {
            bw_px.round().max(1.0) as f32
        } else {
            0.0
        },
        border_color: unpack_rgba(table.border_color_rgba.unwrap_or(0)),
    });

    for cell in &table.cells {
        let r = usize::from(cell.row);
        let c = usize::from(cell.col);
        if r >= rows || c >= cols {
            continue;
        }
        let cspan = usize::from(cell.colspan.max(1)).min(cols - c);
        let rspan = usize::from(cell.rowspan.max(1)).min(rows - r);
        let cx = origin_x + col_offsets[c];
        let cy = origin_y + row_offsets[r];
        let cw = col_offsets[c + cspan] - col_offsets[c];
        let ch = row_offsets[r + rspan] - row_offsets[r];
        let cell_rect = IRect {
            x: cx.round() as i32,
            y: cy.round() as i32,
            w: cw.round().max(1.0) as i32,
            h: ch.round().max(1.0) as i32,
        };
        if let Some(bg) = cell.background_color_rgba
            && (bg & 0xFF) != 0
        {
            prims.push(Prim::Rect {
                rect: cell_rect,
                color: unpack_rgba(bg),
            });
        }
        if let Some(border) = table.border_color_rgba
            && (border & 0xFF) != 0
        {
            prims.push(Prim::RectFrame {
                rect: cell_rect,
                border: (bw_px * 0.85).round().max(1.0) as i32,
                color: unpack_rgba(border),
            });
        }
        if !cell.text.is_empty() {
            let resolved_align = cell.align.unwrap_or(if cspan > 1 {
                ExternalStudyTextAlign::Center
            } else if c == 0 {
                ExternalStudyTextAlign::Left
            } else {
                ExternalStudyTextAlign::Right
            });
            let (tx, align) = match resolved_align {
                ExternalStudyTextAlign::Left => (cx + pad_x, TextAlign::Left),
                ExternalStudyTextAlign::Center => (cx + cw * 0.5, TextAlign::Center),
                ExternalStudyTextAlign::Right => (cx + cw - pad_x, TextAlign::Right),
            };
            let csize = base_text_size * (cell.text_size.scale_factor() as f32);
            prims.push(Prim::Text {
                x: tx.round(),
                y: (cy + ch * 0.5).round(),
                text: cell.text.clone(),
                color: unpack_rgba(cell.text_color_rgba.unwrap_or(0xE2E8_F0FF)),
                size: csize,
                family: font_family.to_owned(),
                align,
                weight: if cell.bold { 700 } else { 500 },
                italic: false,
            });
        }
    }
}

/// Triangulates a simple closed polygon (convex or concave) via ear clipping,
/// falling back to a triangle fan if the polygon is degenerate or self-intersecting.
fn triangulate_polygon_ear_clip(pts: &[[f32; 2]], out: &mut Vec<[f32; 2]>) {
    let mut ring: Vec<[f32; 2]> = Vec::with_capacity(pts.len());
    for &p in pts {
        if ring
            .last()
            .is_none_or(|prev| (prev[0] - p[0]).abs() > 1e-4 || (prev[1] - p[1]).abs() > 1e-4)
        {
            ring.push(p);
        }
    }
    if ring.len() >= 2
        && (ring[0][0] - ring[ring.len() - 1][0]).abs() <= 1e-4
        && (ring[0][1] - ring[ring.len() - 1][1]).abs() <= 1e-4
    {
        ring.pop();
    }
    if ring.len() < 3 {
        return;
    }
    if ring.len() == 3 {
        out.extend_from_slice(&ring);
        return;
    }

    let mut area2 = 0.0_f64;
    for i in 0..ring.len() {
        let a = ring[i];
        let b = ring[(i + 1) % ring.len()];
        area2 += f64::from(a[0]) * f64::from(b[1]) - f64::from(b[0]) * f64::from(a[1]);
    }
    if area2.abs() <= 1e-6 {
        return;
    }
    if area2 < 0.0 {
        ring.reverse();
    }

    fn cross(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f64 {
        f64::from(b[0] - a[0]) * f64::from(c[1] - a[1])
            - f64::from(b[1] - a[1]) * f64::from(c[0] - a[0])
    }

    fn point_in_tri(p: [f32; 2], a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> bool {
        let c1 = cross(a, b, p);
        let c2 = cross(b, c, p);
        let c3 = cross(c, a, p);
        c1 >= -1e-6 && c2 >= -1e-6 && c3 >= -1e-6
    }

    let mut indices: Vec<usize> = (0..ring.len()).collect();
    let start_out = out.len();
    let mut guard = ring.len() * ring.len();
    while indices.len() > 3 && guard > 0 {
        guard -= 1;
        let m = indices.len();
        let mut clipped = false;
        for i in 0..m {
            let prev = indices[(i + m - 1) % m];
            let curr = indices[i];
            let next = indices[(i + 1) % m];
            let a = ring[prev];
            let b = ring[curr];
            let c = ring[next];
            if cross(a, b, c) <= 1e-6 {
                continue;
            }
            let any_inside = indices.iter().copied().any(|idx| {
                idx != prev && idx != curr && idx != next && point_in_tri(ring[idx], a, b, c)
            });
            if !any_inside {
                out.extend_from_slice(&[a, b, c]);
                indices.remove(i);
                clipped = true;
                break;
            }
        }
        if !clipped {
            // Self-intersecting or degenerate polygon: fall back to a clean fan.
            out.truncate(start_out);
            let anchor = ring[0];
            for i in 1..(ring.len() - 1) {
                out.extend_from_slice(&[anchor, ring[i], ring[i + 1]]);
            }
            return;
        }
    }
    if indices.len() == 3 {
        out.extend_from_slice(&[ring[indices[0]], ring[indices[1]], ring[indices[2]]]);
    }
}
