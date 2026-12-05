use aeris_charts_core::options::GeneralLegendPosition;
use std::collections::{HashMap, HashSet};
use std::num::NonZeroU32;

use aeris_charts_core::format::time_formatter::MonthNames;
use aeris_charts_core::scale::general_scale::{
    AngularCategoryScale, BandScale, DEFAULT_SYMLOG_CONSTANT, LinearScale, LogScale, PointScale,
    PolarPlot, SymLogScale, nice_linear_domain,
};
use aeris_charts_core::scale::time_tick_marks::{civil_from_timestamp, days_from_civil};
use aeris_charts_core::style::DEFAULT_BORDER_PRIMARY_RGB;
use aeris_charts_core::time_zone::ChartTimeZone;
use aeris_charts_render::color::Color;
use aeris_charts_render::draw_list::{LineStyle, Prim};

use crate::{
    AxisBand, AxisFrame, AxisLabel, AxisLabelCorners, AxisRotatedLabel, AxisTextAlign,
    AxisTextMidpoint, CategoryScaleType, ChartEngine, ChartError, ChartSyncEventKind,
    ContinuousScaleType, ErrorCode, GeneralAxisSyncDomain, GeneralAxisSyncValue,
    GeneralCrosshairSyncPosition, GeneralDataset, GeneralDatasetId, GeneralSeriesKind,
    HorizontalDomain, PaneId, PriceScaleSide,
    axis_metrics::{AXIS_FONT_SCALE, AxisMetrics},
    general_data::GeneralTransitionRow,
};

pub const MAX_GENERAL_AXES: usize = 128;
pub const MAX_GENERAL_AXIS_ID_BYTES: usize = 128;
pub const MAX_GENERAL_AXIS_TITLE_BYTES: usize = 4_096;
pub const MAX_GENERAL_AXIS_TICKS: u16 = 512;
const MAX_GENERAL_TICK_LABEL_LINES: usize = 4;
const GENERAL_TICK_LINE_GAP: f64 = 2.0;
pub const MAX_GENERAL_AXIS_TICK_BYTES: usize = 1_048_576;
pub const MAX_GENERAL_AXIS_CATEGORIES: usize = 65_536;
pub const MAX_GENERAL_AXIS_CATEGORY_BYTES: usize = 1_048_576;
pub const MAX_GENERAL_TEMPORAL_MILLISECONDS: i64 = 9_007_199_254_740_991;

pub(crate) struct CategoryAxisMotion {
    pub(crate) axis_id: String,
    source: HashMap<String, [f64; 2]>,
    target: HashMap<String, [f64; 2]>,
    row_starts: HashMap<usize, [f64; 2]>,
}

impl CategoryAxisMotion {
    fn bounds(&self, category: &str, progress: f64) -> Option<[f64; 2]> {
        let source = self
            .source
            .get(category)
            .or_else(|| self.target.get(category))?;
        let target = self.target.get(category).unwrap_or(source);
        Some([
            source[0] * (1.0 - progress) + target[0] * progress,
            source[1] * (1.0 - progress) + target[1] * progress,
        ])
    }

    pub(crate) fn estimated_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.axis_id.capacity()
            + [&self.source, &self.target]
                .into_iter()
                .map(|values| {
                    values.capacity()
                        * (std::mem::size_of::<String>() + 2 * std::mem::size_of::<f64>())
                        + values.keys().map(String::capacity).sum::<usize>()
                })
                .sum::<usize>()
            + self.row_starts.capacity()
                * (std::mem::size_of::<usize>() + 2 * std::mem::size_of::<f64>() + 1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AxisDimension {
    X,
    Y,
    Angle,
    Radius,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AxisPosition {
    Top,
    Bottom,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum GeneralScaleType {
    Linear,
    Logarithmic,
    SymmetricLog,
    Temporal,
    Band,
    Point,
    RadialLinear,
    AngularCategory,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum GeneralAxisDomain {
    #[default]
    Auto,
    Numeric([f64; 2]),
    Temporal([i64; 2]),
    Category(Vec<String>),
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum GeneralAxisTick {
    Numeric {
        value: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    Temporal {
        value: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    Category {
        value: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
}

impl GeneralAxisTick {
    fn label(&self) -> Option<&str> {
        match self {
            Self::Numeric { label, .. }
            | Self::Temporal { label, .. }
            | Self::Category { label, .. } => label.as_deref(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GeneralAxisOptions {
    pub id: String,
    pub pane: usize,
    pub dimension: AxisDimension,
    pub position: Option<AxisPosition>,
    pub scale: GeneralScaleType,
    pub domain: GeneralAxisDomain,
    pub reverse: bool,
    pub visible: bool,
    pub title: Option<String>,
    pub tick_count: Option<u16>,
    #[serde(default)]
    pub ticks: Option<Vec<GeneralAxisTick>>,
    pub min_tick_gap: f64,
    /// Clockwise degrees for horizontal tick labels, bounded to a quarter turn.
    #[serde(default)]
    pub tick_angle: f64,
    /// Symmetric fractional expansion of a numeric base domain. A value of `0.1` adds ten
    /// percent of the transformed span at each end before any runtime pan or zoom is applied.
    #[serde(default)]
    pub domain_padding: f64,
    pub band_padding_inner: f64,
    pub band_padding_outer: f64,
    pub zero_line: bool,
    pub grid_visible: bool,
    /// Draw the axis line along the plot edge. Ticks and labels are unaffected.
    #[serde(default = "line_visible_default")]
    pub line_visible: bool,
}

fn line_visible_default() -> bool {
    true
}

impl GeneralAxisOptions {
    pub fn new(
        id: impl Into<String>,
        pane: usize,
        dimension: AxisDimension,
        scale: GeneralScaleType,
    ) -> Self {
        Self {
            id: id.into(),
            pane,
            dimension,
            position: None,
            scale,
            domain: GeneralAxisDomain::Auto,
            reverse: false,
            visible: true,
            title: None,
            tick_count: None,
            ticks: None,
            min_tick_gap: 4.0,
            tick_angle: 0.0,
            domain_padding: 0.0,
            band_padding_inner: 0.1,
            // Points sit half a step in from each edge, the same place a band centers its bar,
            // so edge markers never land on the axis line.
            band_padding_outer: if scale == GeneralScaleType::Point {
                0.5
            } else {
                0.1
            },
            zero_line: true,
            grid_visible: true,
            line_visible: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct GeneralAxisHandle(NonZeroU32);

#[derive(Clone, Debug, PartialEq)]
pub struct GeneralAxis {
    handle: GeneralAxisHandle,
    id: String,
    pane_id: PaneId,
    dimension: AxisDimension,
    position: Option<AxisPosition>,
    scale: GeneralScaleType,
    domain: GeneralAxisDomain,
    reverse: bool,
    visible: bool,
    title: Option<String>,
    tick_count: Option<u16>,
    ticks: Option<Vec<GeneralAxisTick>>,
    min_tick_gap: f64,
    tick_angle: f64,
    domain_padding: f64,
    band_padding_inner: f64,
    band_padding_outer: f64,
    zero_line: bool,
    grid_visible: bool,
    line_visible: bool,
    /// Runtime viewport. Configured/auto domain remains canonical and this is reset independently,
    /// matching the financial distinction between data range and visible range. Category views use
    /// an index window so automatic-domain changes never retain stale category strings.
    view_domain: Option<GeneralAxisView>,
    /// Negotiated strip width for vertical axes. Horizontal strip heights are derived from the
    /// shared font metrics because they do not depend on glyph advance.
    pub(crate) layout_thickness: f64,
    /// Whether `layout_thickness` came from measured tick labels. Only a measured width floors
    /// the next grow-only negotiation; the empty-axis placeholder never does.
    pub(crate) layout_measured: bool,
}

#[derive(Clone, Debug, PartialEq)]
enum GeneralAxisView {
    Numeric([f64; 2]),
    Temporal([i64; 2]),
    Category { start: usize, len: usize },
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum NumericAxisScale {
    Linear(LinearScale),
    Logarithmic(LogScale),
    SymmetricLog(SymLogScale),
}

impl NumericAxisScale {
    pub(crate) fn new(
        scale: GeneralScaleType,
        domain: [f64; 2],
        range_from: f64,
        range_to: f64,
    ) -> Option<Self> {
        Some(match scale {
            GeneralScaleType::Linear | GeneralScaleType::RadialLinear => {
                Self::Linear(LinearScale::new(domain[0], domain[1], range_from, range_to).ok()?)
            }
            GeneralScaleType::Logarithmic => {
                Self::Logarithmic(LogScale::new(domain[0], domain[1], range_from, range_to).ok()?)
            }
            GeneralScaleType::SymmetricLog => Self::SymmetricLog(
                SymLogScale::new(
                    domain[0],
                    domain[1],
                    range_from,
                    range_to,
                    DEFAULT_SYMLOG_CONSTANT,
                )
                .ok()?,
            ),
            _ => return None,
        })
    }

    pub(crate) fn coordinate(self, value: f64) -> Option<f64> {
        match self {
            Self::Linear(scale) => scale.coordinate(value),
            Self::Logarithmic(scale) => scale.coordinate(value),
            Self::SymmetricLog(scale) => scale.coordinate(value),
        }
    }

    pub(crate) fn invert(self, coordinate: f64) -> Option<f64> {
        match self {
            Self::Linear(scale) => scale.invert(coordinate),
            Self::Logarithmic(scale) => scale.invert(coordinate),
            Self::SymmetricLog(scale) => scale.invert(coordinate),
        }
    }

    fn ticks(self, target_count: usize) -> Vec<f64> {
        match self {
            Self::Linear(scale) => scale.ticks(target_count),
            Self::Logarithmic(scale) => scale.ticks(target_count),
            Self::SymmetricLog(scale) => scale.ticks(target_count),
        }
    }
}

impl GeneralAxis {
    #[cfg(test)]
    pub(crate) fn handle(&self) -> GeneralAxisHandle {
        self.handle
    }

    #[doc(hidden)]
    pub fn handle_token(&self) -> u32 {
        self.handle.0.get()
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn pane_id(&self) -> PaneId {
        self.pane_id
    }

    pub fn dimension(&self) -> AxisDimension {
        self.dimension
    }

    pub fn position(&self) -> Option<AxisPosition> {
        self.position
    }

    pub fn scale(&self) -> GeneralScaleType {
        self.scale
    }

    pub fn domain(&self) -> &GeneralAxisDomain {
        &self.domain
    }

    pub fn reverse(&self) -> bool {
        self.reverse
    }

    /// Whether the domain maps from the end of the plot range toward its start. Vertical
    /// category axes list their first category at the top, the opposite of a numeric Y axis
    /// that grows upward, so `reverse` flips that top-down default.
    pub(crate) fn range_reversed(&self) -> bool {
        let top_down = self.dimension == AxisDimension::Y
            && matches!(self.scale, GeneralScaleType::Band | GeneralScaleType::Point);
        self.reverse != top_down
    }

    pub fn visible(&self) -> bool {
        self.visible
    }

    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    pub fn tick_count(&self) -> Option<u16> {
        self.tick_count
    }

    pub fn ticks(&self) -> Option<&[GeneralAxisTick]> {
        self.ticks.as_deref()
    }

    pub fn min_tick_gap(&self) -> f64 {
        self.min_tick_gap
    }

    pub fn tick_angle(&self) -> f64 {
        self.tick_angle
    }

    pub fn domain_padding(&self) -> f64 {
        self.domain_padding
    }

    pub fn band_padding_inner(&self) -> f64 {
        self.band_padding_inner
    }

    pub fn band_padding_outer(&self) -> f64 {
        self.band_padding_outer
    }

    pub fn zero_line(&self) -> bool {
        self.zero_line
    }

    pub fn grid_visible(&self) -> bool {
        self.grid_visible
    }

    pub fn line_visible(&self) -> bool {
        self.line_visible
    }

    fn estimated_bytes(&self) -> usize {
        self.id.capacity()
            + self.title.as_ref().map_or(0, String::capacity)
            + self.ticks.as_ref().map_or(0, |ticks| {
                ticks.capacity() * std::mem::size_of::<GeneralAxisTick>()
                    + ticks
                        .iter()
                        .map(|tick| match tick {
                            GeneralAxisTick::Numeric { label, .. }
                            | GeneralAxisTick::Temporal { label, .. } => {
                                label.as_ref().map_or(0, String::capacity)
                            }
                            GeneralAxisTick::Category { value, label } => {
                                value.capacity() + label.as_ref().map_or(0, String::capacity)
                            }
                        })
                        .sum::<usize>()
            })
            + match &self.domain {
                GeneralAxisDomain::Category(values) => {
                    values.capacity() * std::mem::size_of::<String>()
                        + values.iter().map(String::capacity).sum::<usize>()
                }
                _ => 0,
            }
    }
}

#[derive(Clone)]
pub(crate) struct GeneralAxisRegistry {
    axes: Vec<GeneralAxis>,
    next_handle: u32,
}

impl GeneralAxisRegistry {
    pub(crate) fn new() -> Self {
        Self {
            axes: Vec::new(),
            next_handle: 1,
        }
    }

    pub(crate) fn has_issued_handles(&self) -> bool {
        self.next_handle != 1
    }

    fn insert(
        &mut self,
        pane_id: PaneId,
        options: GeneralAxisOptions,
    ) -> Result<GeneralAxisHandle, ChartError> {
        if self.axes.len() >= MAX_GENERAL_AXES {
            return Err(resource(format!(
                "a chart supports at most {MAX_GENERAL_AXES} general axes"
            )));
        }
        if self.axes.iter().any(|axis| axis.id == options.id) {
            return Err(invalid(format!(
                "general axis id {:?} already exists",
                options.id
            )));
        }
        validate_options(&options)?;
        let handle = NonZeroU32::new(self.next_handle)
            .map(GeneralAxisHandle)
            .ok_or_else(|| resource("general axis identity space is exhausted"))?;
        self.next_handle = self
            .next_handle
            .checked_add(1)
            .ok_or_else(|| resource("general axis identity space is exhausted"))?;
        let position = resolved_position(options.dimension, options.position);
        self.axes.push(GeneralAxis {
            handle,
            id: options.id,
            pane_id,
            dimension: options.dimension,
            position,
            scale: options.scale,
            domain: options.domain,
            reverse: options.reverse,
            visible: options.visible,
            title: options.title,
            tick_count: options.tick_count,
            ticks: options.ticks,
            min_tick_gap: options.min_tick_gap,
            tick_angle: options.tick_angle,
            domain_padding: options.domain_padding,
            band_padding_inner: options.band_padding_inner,
            band_padding_outer: options.band_padding_outer,
            zero_line: options.zero_line,
            grid_visible: options.grid_visible,
            line_visible: options.line_visible,
            view_domain: None,
            layout_thickness: 0.0,
            layout_measured: false,
        });
        Ok(handle)
    }

    fn get(&self, id: &str) -> Option<&GeneralAxis> {
        self.axes.iter().find(|axis| axis.id == id)
    }

    fn get_mut(&mut self, id: &str) -> Option<&mut GeneralAxis> {
        self.axes.iter_mut().find(|axis| axis.id == id)
    }

    pub(crate) fn remove(&mut self, id: &str) -> bool {
        let Some(index) = self.axes.iter().position(|axis| axis.id == id) else {
            return false;
        };
        self.axes.remove(index);
        true
    }

    pub(crate) fn remove_pane(&mut self, pane_id: Option<PaneId>) {
        let Some(pane_id) = pane_id else {
            return;
        };
        self.axes.retain(|axis| axis.pane_id != pane_id);
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &GeneralAxis> {
        self.axes.iter()
    }

    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = &mut GeneralAxis> {
        self.axes.iter_mut()
    }

    pub(crate) fn set_pane_order(&mut self, pane_id: PaneId, ids: &[String]) -> bool {
        let positions = self
            .axes
            .iter()
            .enumerate()
            .filter(|(_, axis)| axis.pane_id == pane_id)
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        if positions.len() != ids.len() {
            return false;
        }
        let mut current = positions
            .iter()
            .map(|&index| (self.axes[index].id.clone(), self.axes[index].clone()))
            .collect::<HashMap<_, _>>();
        if current.len() != ids.len() || ids.iter().any(|id| !current.contains_key(id)) {
            return false;
        }
        for (index, id) in positions.into_iter().zip(ids) {
            self.axes[index] = current
                .remove(id)
                .expect("a validated general axis order contains only live ids");
        }
        true
    }

    pub(crate) fn estimated_bytes(&self) -> usize {
        self.axes.capacity() * std::mem::size_of::<GeneralAxis>()
            + self
                .axes
                .iter()
                .map(GeneralAxis::estimated_bytes)
                .sum::<usize>()
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.axes.len()
    }
}

/// Clearance on a general plot side without an axis: at least half an axis text line, so a tick
/// label centered on the plot edge fits completely inside the pane.
pub(crate) fn general_plot_margin(metrics: AxisMetrics) -> f64 {
    (metrics.axis / 2.0 + 2.0).max(8.0)
}

/// How far general series marks may paint past the plot rectangle. Marks sitting exactly on a
/// domain edge (a point marker, a whisker cap, a stroke) stay whole instead of being cut in half,
/// while panned or zoomed data is still kept off the axis labels.
pub(crate) const GENERAL_PLOT_OVERFLOW: f64 = 6.0;

/// Space between a polar plot's outer ring and its angle-axis labels.
const POLAR_ANGLE_LABEL_GAP: f64 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GeneralPlotRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Debug, PartialEq)]
struct AxisTickLayout {
    coordinate: f64,
    label: String,
    align: AxisTextAlign,
}

fn append_polar_ring(
    polar: PolarPlot,
    fraction: f64,
    ratios: [f64; 2],
    style: LineStyle,
    color: Color,
    out: &mut Vec<Prim>,
    points: &mut Vec<[f32; 2]>,
) {
    let [hpr, vpr] = ratios;
    let radius = polar.outer_radius() * fraction;
    let segments =
        ((std::f64::consts::TAU * radius * hpr.max(vpr) / 4.0).ceil() as usize).clamp(16, 512);
    let first_point = points.len() as u32;
    for index in 0..=segments {
        let angle = std::f64::consts::TAU * index as f64 / segments as f64;
        let Some((x, y)) = polar.point(angle, fraction) else {
            points.truncate(first_point as usize);
            return;
        };
        points.push([(x * hpr) as f32, (y * vpr) as f32]);
    }
    out.push(Prim::Polyline {
        first_point,
        point_count: (segments + 1) as u32,
        width: hpr.min(vpr).max(1.0) as f32,
        style,
        line_type: aeris_charts_render::draw_list::LineType::Simple,
        color,
    });
}

impl ChartEngine {
    pub(crate) fn measure_general_axis_widths<F>(&mut self, measure: &F, allow_shrink: bool)
    where
        F: Fn(&str, bool) -> f64,
    {
        let metrics = self.axis_metrics();
        let month_names = &self.month_names;
        let effective_domains: Vec<_> = self
            .general_axes
            .iter()
            .filter_map(|axis| {
                self.effective_general_axis_domain(axis)
                    .map(|domain| (axis.handle, domain))
            })
            .collect();
        for axis in self.general_axes.iter_mut() {
            if axis.visible && axis.dimension == AxisDimension::X {
                let tallest_tick = effective_domains
                    .iter()
                    .find(|(handle, _)| *handle == axis.handle)
                    .map(|(_, domain)| {
                        tick_labels_for_domain(axis, domain, month_names, self.time_zone)
                    })
                    .unwrap_or_default()
                    .into_iter()
                    .map(|label| {
                        let (width, height, _) = tick_label_metrics(&label, measure, metrics);
                        rotated_tick_extent(width, height, axis.tick_angle).1
                    })
                    .fold(0.0_f64, f64::max);
                let title_lane = if axis.title.is_some() {
                    metrics.axis + 4.0
                } else {
                    0.0
                };
                let measured = (1.0
                    + AxisMetrics::TICK_LENGTH
                    + 4.0
                    + tallest_tick.max(metrics.axis)
                    + 4.0
                    + title_lane)
                    .ceil();
                let floor = if axis.layout_measured && !allow_shrink {
                    axis.layout_thickness
                } else {
                    0.0
                };
                let budget = self
                    .panes
                    .iter()
                    .find(|pane| pane.stable_id == Some(axis.pane_id))
                    .map_or(0.0, |pane| (pane.height - 1.0).max(0.0) * 0.45);
                let minimum =
                    1.0 + AxisMetrics::TICK_LENGTH + 4.0 + metrics.axis + 4.0 + title_lane;
                axis.layout_thickness = if budget >= minimum {
                    floor.max(measured).min(budget)
                } else {
                    0.0
                };
                axis.layout_measured = tallest_tick > 0.0;
                continue;
            }
            if !axis.visible || !matches!(axis.dimension, AxisDimension::Y | AxisDimension::Angle) {
                axis.layout_thickness = 0.0;
                axis.layout_measured = false;
                continue;
            }
            let widest_tick = effective_domains
                .iter()
                .find(|(handle, _)| *handle == axis.handle)
                .map(|(_, domain)| {
                    tick_labels_for_domain(axis, domain, month_names, self.time_zone)
                })
                .unwrap_or_default()
                .into_iter()
                .map(|label| tick_label_metrics(&label, measure, metrics).0)
                .fold(0.0_f64, f64::max);
            if axis.dimension == AxisDimension::Angle {
                // Angle labels sit outside the outer ring; the polar plot reserves this width.
                axis.layout_thickness = widest_tick;
                continue;
            }
            // The strip hugs the widest measured label. The financial price-scale text floor would
            // leave an empty band left of short labels such as "0" or "40".
            let text_width = if widest_tick > 0.0 {
                widest_tick
            } else {
                AxisMetrics::DEFAULT_TEXT_WIDTH
            };
            let tick_strip = AxisMetrics::price_strip_width(text_width, 0.0);
            // A vertical general-axis title owns a dedicated rotated-text lane rather than
            // competing with tick labels for the same horizontal strip. This keeps long titles
            // from inflating the tick area and prevents the title from covering the center tick.
            let measured = tick_strip + vertical_axis_title_lane(axis, metrics);
            let floor = if axis.layout_measured && !allow_shrink {
                axis.layout_thickness
            } else {
                0.0
            };
            axis.layout_thickness = floor.max(measured);
            axis.layout_measured = widest_tick > 0.0;
        }
    }

    pub(crate) fn general_axis_side_width(&self, pane_index: usize, side: PriceScaleSide) -> f64 {
        let Some(pane_id) = self.pane_stable_id(pane_index) else {
            return 0.0;
        };
        let position = match side {
            PriceScaleSide::Left => AxisPosition::Left,
            PriceScaleSide::Right => AxisPosition::Right,
        };
        let budget = self.general_vertical_axis_budget(pane_index);
        let axes = fitting_thickness(
            self.general_axes
                .iter()
                .filter(|axis| axis.pane_id == pane_id && axis.visible)
                .filter(|axis| axis.position == Some(position))
                .map(vertical_axis_thickness),
            budget,
        );
        // Mixed charts keep the financial gutters; only general-only charts need a margin on a
        // side without an axis so edge marks and edge-aligned labels do not touch the canvas.
        if axes == 0.0 && !self.has_financial_time_pane() {
            general_plot_margin(self.axis_metrics())
        } else {
            axes
        }
    }

    pub(crate) fn general_plot_rect(&self, pane_index: usize) -> Option<GeneralPlotRect> {
        let pane = self.panes.get(pane_index)?;
        let pane_id = pane.stable_id?;
        let metrics = self.axis_metrics();
        let side_height = |position| {
            fitting_thickness(
                self.general_axes
                    .iter()
                    .filter(|axis| axis.pane_id == pane_id && axis.visible)
                    .filter(|axis| axis.position == Some(position))
                    .map(|axis| horizontal_axis_thickness(axis, metrics)),
                (pane.height - 1.0).max(0.0) * 0.45,
            )
        };
        // A side without an axis keeps a margin so the top tick label, edge markers, and layout
        // marks stay inside the pane instead of touching or crossing its edge.
        let margin = general_plot_margin(metrics);
        let or_margin = |thickness: f64| if thickness > 0.0 { thickness } else { margin };
        let legend_height = self.general_legend_height(pane_index);
        let legend_position = self.options.get().general_legend.position;
        let top = or_margin(side_height(AxisPosition::Top))
            + if legend_position == GeneralLegendPosition::Top {
                legend_height
            } else {
                0.0
            };
        let bottom = or_margin(side_height(AxisPosition::Bottom))
            + if legend_position == GeneralLegendPosition::Bottom {
                legend_height
            } else {
                0.0
            };
        Some(GeneralPlotRect {
            x: self.pane_left,
            y: pane.top + top,
            width: self.pane_w,
            height: (pane.height - top - bottom).max(1.0),
        })
    }

    /// The polar plot of a pane in pane-local X. A visible angle axis labels its categories
    /// outside the outer ring, so the ring shrinks to leave that room inside the plot rect.
    pub(crate) fn general_polar_plot(&self, pane_index: usize) -> Option<PolarPlot> {
        let plot = self.general_plot_rect(pane_index)?;
        let pane_id = self.pane_stable_id(pane_index)?;
        let metrics = self.axis_metrics();
        let widest_angle_label = self
            .general_axes
            .iter()
            .filter(|axis| {
                axis.pane_id == pane_id && axis.visible && axis.dimension == AxisDimension::Angle
            })
            .map(|axis| {
                if axis.layout_thickness > 0.0 {
                    axis.layout_thickness
                } else {
                    AxisMetrics::DEFAULT_TEXT_WIDTH
                }
            })
            .reduce(f64::max);
        let (room_x, room_y) = widest_angle_label.map_or((0.0, 0.0), |width| {
            // Label extent and gap, plus the 2 px edge clearance labels keep from the plot rect.
            (
                width + POLAR_ANGLE_LABEL_GAP + 2.0,
                metrics.axis + POLAR_ANGLE_LABEL_GAP + 2.0,
            )
        });
        let width = plot.width - 2.0 * room_x;
        let height = plot.height - 2.0 * room_y;
        if width < 1.0 || height < 1.0 {
            return PolarPlot::from_rect(0.0, plot.y, plot.width, plot.height).ok();
        }
        PolarPlot::from_rect(room_x, plot.y + room_y, width, height).ok()
    }

    pub(crate) fn append_general_grid_frame(
        &self,
        pane_index: usize,
        hpr: f64,
        vpr: f64,
        out: &mut Vec<Prim>,
        points: &mut Vec<[f32; 2]>,
    ) {
        let Some(pane_id) = self.pane_stable_id(pane_index) else {
            return;
        };
        let grid = &self.options.get().grid;
        let has_rules = self.general_axes.iter().any(|axis| {
            axis.pane_id == pane_id
                && axis.visible
                && (axis.zero_line
                    || axis.grid_visible
                        && match axis.dimension {
                            AxisDimension::X => grid.vert_lines.visible,
                            AxisDimension::Y => grid.horz_lines.visible,
                            AxisDimension::Angle => grid.vert_lines.visible,
                            AxisDimension::Radius => grid.horz_lines.visible,
                        })
        });
        if !has_rules {
            return;
        }
        let Some(plot) = self.general_plot_rect(pane_index) else {
            return;
        };
        let metrics = self.axis_metrics();
        let fallback = Color::rgb(
            DEFAULT_BORDER_PRIMARY_RGB.0,
            DEFAULT_BORDER_PRIMARY_RGB.1,
            DEFAULT_BORDER_PRIMARY_RGB.2,
        );
        let vertical_color = Color::parse_css(&grid.vert_lines.color).unwrap_or(fallback);
        let horizontal_color = Color::parse_css(&grid.horz_lines.color).unwrap_or(fallback);
        let zero_color = Color::parse_css(&self.options.get().right_price_scale.border_color)
            .unwrap_or(fallback);
        let vertical_style = crate::line_style_from_u8(grid.vert_lines.style);
        let horizontal_style = crate::line_style_from_u8(grid.horz_lines.style);
        let mut vertical_grid = Vec::new();
        let mut horizontal_grid = Vec::new();
        let mut vertical_zero = Vec::new();
        let mut horizontal_zero = Vec::new();
        let mut seen_vertical_grid = HashSet::new();
        let mut seen_horizontal_grid = HashSet::new();
        let mut seen_vertical_zero = HashSet::new();
        let mut seen_horizontal_zero = HashSet::new();
        let mut polar_grid_count = 0;

        if let Some(polar) = self.general_polar_plot(pane_index) {
            let (cx, cy) = polar.center();
            let mut seen_polar_rings = HashSet::new();
            let mut seen_polar_spokes = HashSet::new();
            for axis in self.general_axes.iter().filter(|axis| {
                axis.pane_id == pane_id
                    && axis.visible
                    && axis.zero_line
                    && axis.dimension == AxisDimension::Radius
            }) {
                if polar_grid_count >= MAX_GENERAL_AXIS_TICKS as usize {
                    break;
                }
                let Some(GeneralAxisDomain::Numeric(domain)) =
                    self.effective_general_axis_domain(axis)
                else {
                    continue;
                };
                if domain[0] > 0.0 || domain[1] < 0.0 {
                    continue;
                }
                let range = if axis.reverse { (1.0, 0.0) } else { (0.0, 1.0) };
                let Some(fraction) = NumericAxisScale::new(axis.scale, domain, range.0, range.1)
                    .and_then(|scale| scale.coordinate(0.0))
                else {
                    continue;
                };
                if fraction <= 0.0 || fraction > 1.0 {
                    continue;
                }
                let key = (polar.outer_radius() * fraction * hpr.max(vpr)).round() as i32;
                if seen_polar_rings.insert(key) {
                    append_polar_ring(
                        polar,
                        fraction,
                        [hpr, vpr],
                        LineStyle::Solid,
                        zero_color,
                        out,
                        points,
                    );
                    polar_grid_count += 1;
                }
            }
            for axis in self
                .general_axes
                .iter()
                .filter(|axis| axis.pane_id == pane_id && axis.visible && axis.grid_visible)
            {
                if polar_grid_count >= MAX_GENERAL_AXIS_TICKS as usize {
                    break;
                }
                let enabled = match axis.dimension {
                    AxisDimension::Angle => grid.vert_lines.visible,
                    AxisDimension::Radius => grid.horz_lines.visible,
                    AxisDimension::X | AxisDimension::Y => false,
                };
                if !enabled {
                    continue;
                }
                let Some(domain) = self.effective_general_axis_domain(axis) else {
                    continue;
                };
                let (from, to) = match axis.dimension {
                    AxisDimension::Angle => (0.0, std::f64::consts::TAU),
                    AxisDimension::Radius if axis.reverse => (1.0, 0.0),
                    AxisDimension::Radius => (0.0, 1.0),
                    AxisDimension::X | AxisDimension::Y => continue,
                };
                for tick in axis_ticks(self, axis, &domain, from, to, metrics) {
                    if polar_grid_count >= MAX_GENERAL_AXIS_TICKS as usize {
                        break;
                    }
                    if axis.dimension == AxisDimension::Angle {
                        let Some((x, y)) = polar.point(tick.coordinate, 1.0) else {
                            continue;
                        };
                        let key = ((x * hpr).round() as i32, (y * vpr).round() as i32);
                        if !seen_polar_spokes.insert(key) {
                            continue;
                        }
                        let first_point = points.len() as u32;
                        points.push([(cx * hpr) as f32, (cy * vpr) as f32]);
                        points.push([(x * hpr) as f32, (y * vpr) as f32]);
                        out.push(Prim::Polyline {
                            first_point,
                            point_count: 2,
                            width: hpr.min(vpr).max(1.0) as f32,
                            style: vertical_style,
                            line_type: aeris_charts_render::draw_list::LineType::Simple,
                            color: vertical_color,
                        });
                        polar_grid_count += 1;
                    } else if tick.coordinate > 0.0 && tick.coordinate <= 1.0 {
                        let key =
                            (polar.outer_radius() * tick.coordinate * hpr.max(vpr)).round() as i32;
                        if !seen_polar_rings.insert(key) {
                            continue;
                        }
                        append_polar_ring(
                            polar,
                            tick.coordinate,
                            [hpr, vpr],
                            horizontal_style,
                            horizontal_color,
                            out,
                            points,
                        );
                        polar_grid_count += 1;
                    }
                }
            }
        }

        for axis in self
            .general_axes
            .iter()
            .filter(|axis| axis.pane_id == pane_id && axis.visible)
        {
            let range = match axis.dimension {
                AxisDimension::X => {
                    if self.general_axis_range_reversed(axis) {
                        (plot.width, 0.0)
                    } else {
                        (0.0, plot.width)
                    }
                }
                AxisDimension::Y => {
                    let bottom = plot.y + plot.height;
                    if self.general_axis_range_reversed(axis) {
                        (plot.y, bottom)
                    } else {
                        (bottom, plot.y)
                    }
                }
                AxisDimension::Angle | AxisDimension::Radius => continue,
            };
            let Some(domain) = self.effective_general_axis_domain(axis) else {
                continue;
            };

            if axis.grid_visible
                && match axis.dimension {
                    AxisDimension::X => grid.vert_lines.visible,
                    AxisDimension::Y => grid.horz_lines.visible,
                    AxisDimension::Angle | AxisDimension::Radius => false,
                }
            {
                for tick in axis_ticks(self, axis, &domain, range.0, range.1, metrics) {
                    match axis.dimension {
                        AxisDimension::X => {
                            let coordinate = (tick.coordinate * hpr).round() as i32;
                            if seen_vertical_grid.insert(coordinate) {
                                vertical_grid.push(coordinate);
                            }
                        }
                        AxisDimension::Y => {
                            let coordinate = (tick.coordinate * vpr).round() as i32;
                            if seen_horizontal_grid.insert(coordinate) {
                                horizontal_grid.push(coordinate);
                            }
                        }
                        AxisDimension::Angle | AxisDimension::Radius => unreachable!(),
                    }
                }
            }

            if axis.zero_line {
                let GeneralAxisDomain::Numeric(domain) = domain else {
                    continue;
                };
                if domain[0] > 0.0 || domain[1] < 0.0 {
                    continue;
                }
                let Some(coordinate) = NumericAxisScale::new(axis.scale, domain, range.0, range.1)
                    .and_then(|scale| scale.coordinate(0.0))
                else {
                    continue;
                };
                match axis.dimension {
                    AxisDimension::X => {
                        let coordinate = (coordinate * hpr).round() as i32;
                        if seen_vertical_zero.insert(coordinate) {
                            vertical_zero.push(coordinate);
                        }
                    }
                    AxisDimension::Y => {
                        let coordinate = (coordinate * vpr).round() as i32;
                        if seen_horizontal_zero.insert(coordinate) {
                            horizontal_zero.push(coordinate);
                        }
                    }
                    AxisDimension::Angle | AxisDimension::Radius => unreachable!(),
                }
            }
        }

        let top = (plot.y * vpr).round() as i32;
        let bottom = ((plot.y + plot.height) * vpr).round() as i32;
        let right = (plot.width * hpr).round() as i32;
        let vertical_width = hpr.floor().max(1.0) as i32;
        let horizontal_width = vpr.floor().max(1.0) as i32;
        // A rule on a plot edge that carries an axis line would sit beside that line and read as
        // one doubled, thicker axis. The axis line already marks that edge.
        let mut axis_edges = [false; 4];
        for axis in self.general_axes.iter().filter(|axis| {
            axis.pane_id == pane_id
                && axis.visible
                && axis.line_visible
                && matches!(axis.dimension, AxisDimension::X | AxisDimension::Y)
        }) {
            match axis.position {
                Some(AxisPosition::Left) => axis_edges[0] = true,
                Some(AxisPosition::Right) => axis_edges[1] = true,
                Some(AxisPosition::Top) => axis_edges[2] = true,
                Some(AxisPosition::Bottom) => axis_edges[3] = true,
                None => {}
            }
        }
        let on_vertical_axis =
            |x: i32| axis_edges[0] && x.abs() <= 1 || axis_edges[1] && (x - right).abs() <= 1;
        let on_horizontal_axis = |y: i32| {
            axis_edges[2] && (y - top).abs() <= 1 || axis_edges[3] && (y - bottom).abs() <= 1
        };
        vertical_grid.retain(|x| !on_vertical_axis(*x));
        vertical_zero.retain(|x| !on_vertical_axis(*x));
        horizontal_grid.retain(|y| !on_horizontal_axis(*y));
        horizontal_zero.retain(|y| !on_horizontal_axis(*y));
        for x in vertical_grid {
            if !seen_vertical_zero.contains(&x) {
                out.push(Prim::VLine {
                    x,
                    y0: top,
                    y1: bottom,
                    width: vertical_width,
                    style: vertical_style,
                    color: vertical_color,
                });
            }
        }
        for y in horizontal_grid {
            if !seen_horizontal_zero.contains(&y) {
                out.push(Prim::HLine {
                    y,
                    x0: 0,
                    x1: right,
                    width: horizontal_width,
                    style: horizontal_style,
                    color: horizontal_color,
                });
            }
        }
        for x in vertical_zero {
            out.push(Prim::VLine {
                x,
                y0: top,
                y1: bottom,
                width: vertical_width,
                style: LineStyle::Solid,
                color: zero_color,
            });
        }
        for y in horizontal_zero {
            out.push(Prim::HLine {
                y,
                x0: 0,
                x1: right,
                width: horizontal_width,
                style: LineStyle::Solid,
                color: zero_color,
            });
        }
    }

    pub(crate) fn append_general_axis_frame<F>(&self, out: &mut AxisFrame, measure: &F)
    where
        F: Fn(&str, bool) -> f64,
    {
        if self.general_axes.iter().next().is_none() {
            return;
        }
        let metrics = self.axis_metrics();
        let text_color = self.primary_text_color();
        let border_color = Color::parse_css(&self.options.get().right_price_scale.border_color)
            .unwrap_or_else(|| Color::rgb(54, 58, 69));

        for (pane_index, pane) in self.panes.iter().enumerate() {
            let Some(pane_id) = pane.stable_id else {
                continue;
            };
            let Some(plot) = self.general_plot_rect(pane_index) else {
                continue;
            };
            let financial_left = self.financial_axis_side_width(pane_index, PriceScaleSide::Left);
            let financial_right = self.financial_axis_side_width(pane_index, PriceScaleSide::Right);
            let vertical_budget = self.general_vertical_axis_budget(pane_index);
            let horizontal_budget = (pane.height - 1.0).max(0.0) * 0.45;
            let mut top_offset = 0.0;
            let mut bottom_offset = 0.0;
            let mut left_offset = 0.0;
            let mut right_offset = 0.0;
            let mut polar_occupied: Vec<[f64; 4]> = Vec::new();

            for axis in self
                .general_axes
                .iter()
                .filter(|axis| axis.pane_id == pane_id && axis.visible)
            {
                if matches!(axis.dimension, AxisDimension::Angle | AxisDimension::Radius) {
                    let Some(polar) = self.general_polar_plot(pane_index) else {
                        continue;
                    };
                    let Some(domain) = self.effective_general_axis_domain(axis) else {
                        continue;
                    };
                    let (from, to) = match axis.dimension {
                        AxisDimension::Angle => (0.0, std::f64::consts::TAU),
                        AxisDimension::Radius if axis.reverse => (1.0, 0.0),
                        AxisDimension::Radius => (0.0, 1.0),
                        AxisDimension::X | AxisDimension::Y => continue,
                    };
                    for tick in axis_ticks(self, axis, &domain, from, to, metrics) {
                        if polar_occupied.len() >= MAX_GENERAL_AXIS_TICKS as usize {
                            break;
                        }
                        let width = measure(&tick.label, false);
                        if !width.is_finite() || width <= 0.0 || width > plot.width - 4.0 {
                            continue;
                        }
                        let (x, y) = if axis.dimension == AxisDimension::Angle {
                            // Center the label box just outside the ring along its spoke.
                            let extent = tick.coordinate.sin().abs() * width / 2.0
                                + tick.coordinate.cos().abs() * metrics.axis / 2.0;
                            let fraction = (polar.outer_radius() + POLAR_ANGLE_LABEL_GAP + extent)
                                / polar.outer_radius();
                            let Some((x, y)) = polar.point(tick.coordinate, fraction) else {
                                continue;
                            };
                            (plot.x + x, y)
                        } else {
                            let Some((_, y)) = polar.point(0.0, tick.coordinate) else {
                                continue;
                            };
                            (
                                plot.x + polar.center().0 + width / 2.0 + 4.0,
                                y.max(plot.y + metrics.axis / 2.0 + 2.0),
                            )
                        };
                        let rect = [
                            x - width / 2.0,
                            y - metrics.axis / 2.0,
                            x + width / 2.0,
                            y + metrics.axis / 2.0,
                        ];
                        if rect[0] < plot.x + 2.0
                            || rect[2] > plot.x + plot.width - 2.0
                            || rect[1] < plot.y + 2.0
                            || rect[3] > plot.y + plot.height - 2.0
                            || polar_occupied.iter().any(|other| {
                                rect[0] < other[2] + axis.min_tick_gap
                                    && rect[2] > other[0] - axis.min_tick_gap
                                    && rect[1] < other[3] + axis.min_tick_gap
                                    && rect[3] > other[1] - axis.min_tick_gap
                            })
                        {
                            continue;
                        }
                        polar_occupied.push(rect);
                        out.labels.push(plain_axis_label(
                            tick.label,
                            x,
                            y,
                            text_color,
                            AxisTextAlign::Center,
                        ));
                    }
                    continue;
                }
                let Some(position) = axis.position else {
                    continue;
                };
                let (strip_x, strip_y, strip_w, strip_h, label_x, label_y, align) = match position {
                    AxisPosition::Top => {
                        let thickness = horizontal_axis_thickness(axis, metrics);
                        if top_offset + thickness > horizontal_budget {
                            continue;
                        }
                        let y = pane.top + top_offset;
                        top_offset += thickness;
                        (
                            plot.x,
                            y,
                            plot.width,
                            thickness,
                            plot.x + plot.width / 2.0,
                            y + thickness - metrics.axis / 2.0 - 2.0,
                            AxisTextAlign::Center,
                        )
                    }
                    AxisPosition::Bottom => {
                        let thickness = horizontal_axis_thickness(axis, metrics);
                        if bottom_offset + thickness > horizontal_budget {
                            continue;
                        }
                        let y = plot.y + plot.height + bottom_offset;
                        bottom_offset += thickness;
                        (
                            plot.x,
                            y,
                            plot.width,
                            thickness,
                            plot.x + plot.width / 2.0,
                            y + 1.0 + AxisMetrics::TICK_LENGTH + 4.0 + metrics.axis / 2.0,
                            AxisTextAlign::Center,
                        )
                    }
                    AxisPosition::Left => {
                        let thickness = vertical_axis_thickness(axis);
                        if left_offset + thickness > vertical_budget {
                            continue;
                        }
                        let x = self.pane_left - financial_left - left_offset - thickness;
                        left_offset += thickness;
                        (
                            x,
                            plot.y,
                            thickness,
                            plot.height,
                            x + thickness - AxisMetrics::PRICE_TEXT_INSET,
                            plot.y + plot.height / 2.0,
                            AxisTextAlign::Right,
                        )
                    }
                    AxisPosition::Right => {
                        let thickness = vertical_axis_thickness(axis);
                        if right_offset + thickness > vertical_budget {
                            continue;
                        }
                        let x = self.pane_left + self.pane_w + financial_right + right_offset;
                        right_offset += thickness;
                        (
                            x,
                            plot.y,
                            thickness,
                            plot.height,
                            x + AxisMetrics::PRICE_TEXT_INSET,
                            plot.y + plot.height / 2.0,
                            AxisTextAlign::Left,
                        )
                    }
                };

                // Whole device pixels, like the financial price-scale borders: a 1 CSS px rule at a
                // fractional DPR would otherwise round to one or two device pixels by position.
                let line = aeris_charts_core::style::border_width_device_px(self.dpr) / self.dpr;
                let (line_x, line_y, line_w, line_h) = match position {
                    AxisPosition::Top => (strip_x, strip_y + strip_h - line, strip_w, line),
                    AxisPosition::Bottom => (strip_x, strip_y, strip_w, line),
                    AxisPosition::Left => (strip_x + strip_w - line, strip_y, line, strip_h),
                    AxisPosition::Right => (strip_x, strip_y, line, strip_h),
                };
                if axis.line_visible {
                    out.bands.push(AxisBand {
                        x: line_x,
                        y: line_y,
                        width: line_w,
                        height: line_h,
                        color: border_color,
                    });
                }

                let range = match axis.dimension {
                    AxisDimension::X => {
                        let from = plot.x;
                        let to = plot.x + plot.width;
                        if self.general_axis_range_reversed(axis) {
                            (to, from)
                        } else {
                            (from, to)
                        }
                    }
                    AxisDimension::Y => {
                        let from = plot.y + plot.height;
                        let to = plot.y;
                        if self.general_axis_range_reversed(axis) {
                            (to, from)
                        } else {
                            (from, to)
                        }
                    }
                    AxisDimension::Angle | AxisDimension::Radius => continue,
                };
                let Some(domain) = self.effective_general_axis_domain(axis) else {
                    continue;
                };
                let ticks = axis_ticks(self, axis, &domain, range.0, range.1, metrics);
                let ticks =
                    collision_filtered_ticks(axis, ticks, measure, metrics, range.0, range.1);
                for tick in ticks {
                    let (text_width, text_height, line_count) =
                        tick_label_metrics(&tick.label, measure, metrics);
                    let (x, y) = match axis.dimension {
                        AxisDimension::X => (tick.coordinate, label_y),
                        AxisDimension::Y => (label_x, tick.coordinate),
                        AxisDimension::Angle | AxisDimension::Radius => unreachable!(),
                    };
                    let tick_align = if axis.dimension == AxisDimension::X {
                        tick.align
                    } else {
                        align
                    };
                    if axis.tick_angle == 0.0 && line_count == 1 {
                        out.labels
                            .push(plain_axis_label(tick.label, x, y, text_color, tick_align));
                        continue;
                    }
                    let center_y = if axis.dimension == AxisDimension::X {
                        let title_lane = if axis.title.is_some() {
                            metrics.axis + 4.0
                        } else {
                            0.0
                        };
                        let tick_lane =
                            (strip_h - 1.0 - AxisMetrics::TICK_LENGTH - 4.0 - title_lane)
                                .max(metrics.axis);
                        if rotated_tick_extent(text_width, text_height, axis.tick_angle).1
                            > tick_lane
                        {
                            continue;
                        }
                        if position == AxisPosition::Bottom {
                            strip_y + 1.0 + AxisMetrics::TICK_LENGTH + 4.0 + tick_lane / 2.0
                        } else {
                            strip_y + title_lane + tick_lane / 2.0
                        }
                    } else {
                        y
                    };
                    let (sin, cos) = axis.tick_angle.to_radians().sin_cos();
                    for (index, line) in visible_tick_label_lines(&tick.label).enumerate() {
                        let offset = (index as f64 - (line_count - 1) as f64 / 2.0)
                            * (metrics.axis + GENERAL_TICK_LINE_GAP);
                        let line_x = x - offset * sin;
                        let line_y = center_y + offset * cos;
                        if axis.tick_angle != 0.0 {
                            out.rotated_labels.push(AxisRotatedLabel {
                                text: line.to_owned(),
                                x: line_x,
                                y: line_y,
                                color: text_color,
                                align: AxisTextAlign::Center,
                                font_scale: AXIS_FONT_SCALE,
                                bold: false,
                                angle: axis.tick_angle.to_radians(),
                            });
                        } else {
                            out.labels.push(plain_axis_label(
                                line.to_owned(),
                                line_x,
                                line_y,
                                text_color,
                                tick_align,
                            ));
                        }
                    }
                }
                if let Some(title) = axis.title.as_ref() {
                    match position {
                        AxisPosition::Top => out.labels.push(plain_axis_label(
                            title.clone(),
                            label_x,
                            strip_y + metrics.axis / 2.0 + 2.0,
                            text_color,
                            AxisTextAlign::Center,
                        )),
                        AxisPosition::Bottom => out.labels.push(plain_axis_label(
                            title.clone(),
                            label_x,
                            strip_y + strip_h - metrics.axis / 2.0 - 2.0,
                            text_color,
                            AxisTextAlign::Center,
                        )),
                        AxisPosition::Left | AxisPosition::Right => {
                            let lane = vertical_axis_title_lane(axis, metrics);
                            let x = if position == AxisPosition::Left {
                                strip_x + lane / 2.0
                            } else {
                                strip_x + strip_w - lane / 2.0
                            };
                            out.rotated_labels.push(AxisRotatedLabel {
                                text: title.clone(),
                                x,
                                y: label_y,
                                color: text_color,
                                align: AxisTextAlign::Center,
                                font_scale: AXIS_FONT_SCALE,
                                bold: false,
                                angle: if position == AxisPosition::Left {
                                    -std::f64::consts::FRAC_PI_2
                                } else {
                                    std::f64::consts::FRAC_PI_2
                                },
                            });
                        }
                    }
                }
            }
        }
    }

    fn financial_axis_side_width(&self, pane_index: usize, side: PriceScaleSide) -> f64 {
        self.panes[pane_index]
            .ordered_side_targets(side)
            .into_iter()
            .filter(|target| self.price_scale_visible_for(pane_index, *target))
            .filter_map(|target| self.price_scale_axis_width(pane_index, target))
            .sum()
    }

    fn general_vertical_axis_budget(&self, pane_index: usize) -> f64 {
        let financial = self.financial_axis_side_width(pane_index, PriceScaleSide::Left)
            + self.financial_axis_side_width(pane_index, PriceScaleSide::Right);
        (self.css_width - financial - 1.0).max(0.0) * 0.45
    }

    /// Whether an axis maps its domain from the end of the plot range. An axis carrying ranked
    /// xy_line series (bump charts) flips its default so rank 1 sits at the top; `reverse` then
    /// restores the ascending direction.
    pub(crate) fn general_axis_range_reversed(&self, axis: &GeneralAxis) -> bool {
        let ranked = axis.dimension == AxisDimension::Y
            && self.general_series_iter().any(|series| {
                series.rank().is_some()
                    && series.pane_id() == axis.pane_id
                    && series.y_axis_id() == axis.id
            });
        axis.range_reversed() != ranked
    }

    pub(crate) fn effective_general_axis_domain(
        &self,
        axis: &GeneralAxis,
    ) -> Option<GeneralAxisDomain> {
        match axis.view_domain.as_ref() {
            Some(GeneralAxisView::Numeric(domain)) => {
                return Some(GeneralAxisDomain::Numeric(*domain));
            }
            Some(GeneralAxisView::Temporal(domain)) => {
                return Some(GeneralAxisDomain::Temporal(*domain));
            }
            Some(GeneralAxisView::Category { start, len }) => {
                let GeneralAxisDomain::Category(categories) =
                    self.base_general_axis_domain(axis)?
                else {
                    return None;
                };
                if categories.is_empty() {
                    return None;
                }
                let len = (*len).clamp(1, categories.len());
                let start = (*start).min(categories.len() - len);
                return Some(GeneralAxisDomain::Category(
                    categories[start..start + len].to_vec(),
                ));
            }
            None => {}
        }
        self.base_general_axis_domain(axis)
    }

    pub(crate) fn category_axis_values(
        &self,
        axis: &GeneralAxis,
        override_dataset: Option<(GeneralDatasetId, &GeneralDataset)>,
        canonical: bool,
        apply_view: bool,
    ) -> Option<Vec<String>> {
        let mut categories = match &axis.domain {
            GeneralAxisDomain::Category(values) => values.clone(),
            GeneralAxisDomain::Auto => {
                let mut values = Vec::new();
                let mut seen = HashSet::new();
                for series in self.general_series_iter().filter(|series| {
                    series.visible()
                        && series.pane_id() == axis.pane_id
                        && match axis.dimension {
                            AxisDimension::X => series.x_axis_id() == axis.id,
                            AxisDimension::Angle => {
                                series.x_axis_id() == axis.id
                                    && matches!(
                                        series.kind(),
                                        GeneralSeriesKind::Radar
                                            | GeneralSeriesKind::PolarArea
                                            | GeneralSeriesKind::RadialBar
                                    )
                            }
                            AxisDimension::Y => {
                                series.y_axis_id() == axis.id
                                    && matches!(
                                        series.kind(),
                                        GeneralSeriesKind::HorizontalBar
                                            | GeneralSeriesKind::HeatmapGrid
                                            | GeneralSeriesKind::Waterfall
                                            | GeneralSeriesKind::Bullet
                                            | GeneralSeriesKind::Ridgeline
                                    )
                            }
                            AxisDimension::Radius => false,
                        }
                }) {
                    let dataset = override_dataset
                        .filter(|(id, _)| *id == series.dataset())
                        .map(|(_, dataset)| dataset)
                        .or_else(|| {
                            if canonical {
                                self.general_dataset(series.dataset())
                            } else {
                                self.general_geometry_dataset(series.dataset())
                            }
                        });
                    let Some(dataset) = dataset else { continue };
                    let source = if axis.dimension == AxisDimension::Y
                        && series.kind() == GeneralSeriesKind::HeatmapGrid
                    {
                        dataset.heatmap_y_categories()
                    } else {
                        dataset.categories()
                    };
                    for value in source.into_iter().flatten() {
                        if seen.insert(value.clone()) {
                            values.push(value.clone());
                        }
                    }
                }
                for reference in self.general_reference_iter().filter(|reference| {
                    reference.pane_id() == axis.pane_id && reference.options().extend_domain()
                }) {
                    for value in general_reference_values_for_axis(reference.options(), &axis.id)
                        .into_iter()
                        .flatten()
                    {
                        if let crate::GeneralReferenceValue::Category(value) = value
                            && seen.insert(value.clone())
                        {
                            values.push(value.clone());
                        }
                    }
                }
                values
            }
            _ => return None,
        };
        if categories.is_empty() {
            return None;
        }
        if apply_view
            && let Some(GeneralAxisView::Category { start, len }) = axis.view_domain.as_ref()
        {
            let len = (*len).clamp(1, categories.len());
            let start = (*start).min(categories.len() - len);
            categories = categories[start..start + len].to_vec();
        }
        Some(categories)
    }

    pub(crate) fn category_axis_motions_for_dataset(
        &self,
        id: GeneralDatasetId,
        previous: &GeneralDataset,
        rows: &[GeneralTransitionRow],
    ) -> Vec<CategoryAxisMotion> {
        let mut motions = Vec::new();
        let Some(dataset) = self.general_dataset(id) else {
            return motions;
        };
        for axis in self.general_axes.iter().filter(|axis| {
            matches!(
                &axis.domain,
                GeneralAxisDomain::Auto | GeneralAxisDomain::Category(_)
            ) && matches!(
                axis.scale,
                GeneralScaleType::Band
                    | GeneralScaleType::Point
                    | GeneralScaleType::AngularCategory
            ) && self.general_series_iter().any(|series| {
                series.visible()
                    && series.dataset() == id
                    && series.pane_id() == axis.pane_id
                    && match axis.dimension {
                        AxisDimension::X | AxisDimension::Angle => series.x_axis_id() == axis.id,
                        AxisDimension::Y => series.y_axis_id() == axis.id,
                        AxisDimension::Radius => false,
                    }
            })
        }) {
            let Some(source_categories) =
                self.category_axis_values(axis, Some((id, previous)), false, true)
            else {
                continue;
            };
            let Some(target_categories) = self.category_axis_values(axis, None, true, true) else {
                continue;
            };
            let Some(mut source) = normalized_category_bounds(axis, &source_categories) else {
                continue;
            };
            let Some(target) = normalized_category_bounds(axis, &target_categories) else {
                continue;
            };
            for (category, bounds) in source.iter_mut() {
                if let Some(current) = self.category_motion_bounds_normalized(&axis.id, category) {
                    *bounds = current;
                }
            }
            let mut row_starts = HashMap::new();
            for (presentation_row, mapping) in rows.iter().enumerate() {
                let (Some(source_row), Some(target_row)) = (mapping.source, mapping.target) else {
                    continue;
                };
                let (Some(source_category), Some(target_category)) = (
                    axis_category_for_row(axis, previous, source_row),
                    axis_category_for_row(axis, dataset, target_row),
                ) else {
                    continue;
                };
                let Some(start) = self
                    .category_row_motion_bounds_normalized(
                        id,
                        &axis.id,
                        source_row,
                        source_category,
                    )
                    .or_else(|| source.get(source_category).copied())
                else {
                    continue;
                };
                let Some(target_at_start) = source
                    .get(target_category)
                    .or_else(|| target.get(target_category))
                else {
                    continue;
                };
                if start != *target_at_start {
                    row_starts.insert(presentation_row, start);
                }
            }
            let moved = !row_starts.is_empty()
                || (rows
                    .iter()
                    .any(|row| row.source.is_none() || row.target.is_none())
                    && source_categories != target_categories)
                || source.iter().any(|(category, bounds)| {
                    target.get(category).is_some_and(|target| target != bounds)
                });
            if moved {
                motions.push(CategoryAxisMotion {
                    axis_id: axis.id.clone(),
                    source,
                    target,
                    row_starts,
                });
            }
        }
        motions
    }

    pub(crate) fn category_motion_bounds_normalized(
        &self,
        axis_id: &str,
        category: &str,
    ) -> Option<[f64; 2]> {
        let transition = self.general_transitions.iter().rev().find(|transition| {
            transition
                .category_axes
                .iter()
                .any(|motion| motion.axis_id == axis_id)
        })?;
        let motion = transition
            .category_axes
            .iter()
            .find(|motion| motion.axis_id == axis_id)?;
        let progress = ((self.general_transition_time_ms - transition.started_ms)
            / self.general_transition_duration_ms)
            .clamp(0.0, 1.0);
        motion.bounds(category, progress)
    }

    fn category_row_motion_bounds_normalized(
        &self,
        id: GeneralDatasetId,
        axis_id: &str,
        row: usize,
        current_category: &str,
    ) -> Option<[f64; 2]> {
        let transition = self
            .general_transitions
            .iter()
            .find(|transition| transition.dataset == id)?;
        let motion = transition
            .category_axes
            .iter()
            .find(|motion| motion.axis_id == axis_id)?;
        let start = motion.row_starts.get(&row)?;
        let target = self.category_motion_bounds_normalized(axis_id, current_category)?;
        let progress = ((self.general_transition_time_ms - transition.started_ms)
            / self.general_transition_duration_ms)
            .clamp(0.0, 1.0);
        Some([
            start[0] * (1.0 - progress) + target[0] * progress,
            start[1] * (1.0 - progress) + target[1] * progress,
        ])
    }

    pub(crate) fn category_row_motion_bounds(
        &self,
        axis: &GeneralAxis,
        dataset: GeneralDatasetId,
        row: usize,
        target: (f64, f64),
        range: (f64, f64),
    ) -> Option<(f64, f64)> {
        let transition = self
            .general_transitions
            .iter()
            .find(|transition| transition.dataset == dataset)?;
        let motion = transition
            .category_axes
            .iter()
            .find(|motion| motion.axis_id == axis.id)?;
        let start = motion.row_starts.get(&row)?;
        let progress = ((self.general_transition_time_ms - transition.started_ms)
            / self.general_transition_duration_ms)
            .clamp(0.0, 1.0);
        let span = range.1 - range.0;
        let start_first = range.0 + start[0] * span;
        let start_second = range.0 + start[1] * span;
        Some((
            start_first * (1.0 - progress) + target.0 * progress,
            start_second * (1.0 - progress) + target.1 * progress,
        ))
    }

    pub(crate) fn category_motion_bounds(
        &self,
        axis: &GeneralAxis,
        category: &str,
        range_from: f64,
        range_to: f64,
    ) -> Option<(f64, f64)> {
        let [first, second] = self.category_motion_bounds_normalized(&axis.id, category)?;
        let span = range_to - range_from;
        Some((range_from + first * span, range_from + second * span))
    }

    pub(crate) fn base_general_axis_domain(&self, axis: &GeneralAxis) -> Option<GeneralAxisDomain> {
        if axis.domain != GeneralAxisDomain::Auto {
            return padded_axis_domain(axis, axis.domain.clone());
        }

        match (axis.dimension, axis.scale) {
            (
                AxisDimension::X | AxisDimension::Angle,
                GeneralScaleType::Band
                | GeneralScaleType::Point
                | GeneralScaleType::AngularCategory,
            ) => self
                .category_axis_values(axis, None, false, false)
                .map(GeneralAxisDomain::Category),
            (AxisDimension::Y, GeneralScaleType::Band | GeneralScaleType::Point) => self
                .category_axis_values(axis, None, false, false)
                .map(GeneralAxisDomain::Category),
            (AxisDimension::X, GeneralScaleType::Temporal) => {
                let mut bounds: Option<(i64, i64)> = None;
                for series in self.general_series_iter().filter(|series| {
                    series.visible()
                        && series.pane_id() == axis.pane_id
                        && series.x_axis_id() == axis.id
                }) {
                    let Some(dataset) = self.general_geometry_dataset(series.dataset()) else {
                        continue;
                    };
                    let Some(values) = dataset.temporal_x_epoch_ms() else {
                        continue;
                    };
                    for (index, &value) in values.iter().enumerate() {
                        bounds = Some(match bounds {
                            Some((low, high)) => (low.min(value), high.max(value)),
                            None => (value, value),
                        });
                        if series.kind() == crate::GeneralSeriesKind::ErrorBar
                            && dataset.y_is_valid(index)
                        {
                            if let Some(low_values) = dataset.x_low()
                                && dataset.x_low_is_valid(index)
                            {
                                let low = low_values[index] as i64;
                                bounds = Some(match bounds {
                                    Some((from, to)) => (from.min(low), to.max(low)),
                                    None => (low, low),
                                });
                            }
                            if let Some(high_values) = dataset.x_high()
                                && dataset.x_high_is_valid(index)
                            {
                                let high = high_values[index] as i64;
                                bounds = Some(match bounds {
                                    Some((from, to)) => (from.min(high), to.max(high)),
                                    None => (high, high),
                                });
                            }
                        }
                    }
                }
                for reference in self.general_reference_iter().filter(|reference| {
                    reference.pane_id() == axis.pane_id && reference.options().extend_domain()
                }) {
                    for value in general_reference_values_for_axis(reference.options(), &axis.id)
                        .into_iter()
                        .flatten()
                    {
                        if let crate::GeneralReferenceValue::Temporal(value) = value {
                            bounds = Some(match bounds {
                                Some((low, high)) => (low.min(*value), high.max(*value)),
                                None => (*value, *value),
                            });
                        }
                    }
                }
                bounds
                    .and_then(|(low, high)| expanded_temporal_domain(low, high))
                    .map(temporal_domain_with_margin)
            }
            (
                AxisDimension::X | AxisDimension::Y | AxisDimension::Radius,
                GeneralScaleType::Linear
                | GeneralScaleType::Logarithmic
                | GeneralScaleType::SymmetricLog
                | GeneralScaleType::RadialLinear,
            ) => {
                let mut bounds: Option<(f64, f64)> = None;
                let mut include_zero = false;
                // An X axis that only carries histograms spans exactly the outer bin edges.
                let mut exact_histogram_x = axis.dimension == AxisDimension::X;
                let mut histogram_count = 0;
                let mut ranked = 0usize;
                let mut unranked = 0usize;
                for series in self.general_series_iter().filter(|series| {
                    series.visible()
                        && series.pane_id() == axis.pane_id
                        && if axis.dimension == AxisDimension::X {
                            series.x_axis_id() == axis.id
                        } else {
                            series.y_axis_id() == axis.id
                        }
                }) {
                    if axis.dimension == AxisDimension::Y && series.rank().is_some() {
                        ranked += 1;
                        continue;
                    }
                    unranked += 1;
                    if series.kind() == GeneralSeriesKind::Histogram {
                        histogram_count += 1;
                        let Some(bins) = self.general_histogram_bins(series) else {
                            continue;
                        };
                        if axis.dimension == AxisDimension::X {
                            if let Some((low, high)) = bins.extent() {
                                extend_numeric_bounds(&mut bounds, low);
                                extend_numeric_bounds(&mut bounds, high);
                            }
                        } else {
                            include_zero = true;
                            if let Some(high) = bins.max_height() {
                                extend_numeric_bounds(&mut bounds, high);
                            }
                        }
                        continue;
                    }
                    #[cfg(feature = "complete")]
                    if series.kind().requires_complete_build() {
                        exact_histogram_x = false;
                        if let Some((series_bounds, series_zero)) =
                            self.general_stats_axis_bounds(series, axis.dimension, axis.scale)
                        {
                            include_zero |= series_zero;
                            if let Some((low, high)) = series_bounds {
                                extend_numeric_bounds(&mut bounds, low);
                                extend_numeric_bounds(&mut bounds, high);
                            }
                        }
                        continue;
                    }
                    #[cfg(not(feature = "complete"))]
                    if series.kind().requires_complete_build() {
                        exact_histogram_x = false;
                        continue;
                    }
                    exact_histogram_x = false;
                    let Some(dataset) = self.general_geometry_dataset(series.dataset()) else {
                        continue;
                    };
                    let (series_bounds, series_zero) = self.cached_general_series_axis_scan(
                        series,
                        dataset,
                        axis.dimension,
                        axis.scale,
                        || scan_general_series_numeric_bounds(axis, series, dataset),
                    );
                    include_zero |= series_zero;
                    if let Some((low, high)) = series_bounds {
                        extend_numeric_bounds(&mut bounds, low);
                        extend_numeric_bounds(&mut bounds, high);
                    }
                }
                for reference in self.general_reference_iter().filter(|reference| {
                    reference.pane_id() == axis.pane_id && reference.options().extend_domain()
                }) {
                    for value in general_reference_values_for_axis(reference.options(), &axis.id)
                        .into_iter()
                        .flatten()
                    {
                        if let crate::GeneralReferenceValue::Numeric(value) = value {
                            extend_numeric_bounds(&mut bounds, *value);
                            exact_histogram_x = false;
                        }
                    }
                }
                // A rank axis spans every rank with half a rank of margin and no zero baseline.
                if ranked > 0 && unranked == 0 {
                    return Some(GeneralAxisDomain::Numeric([0.5, ranked as f64 + 0.5]));
                }
                if exact_histogram_x && histogram_count > 0 {
                    return bounds.and_then(|(low, high)| {
                        padded_numeric_domain(axis.scale, [low, high], axis.domain_padding)
                            .map(GeneralAxisDomain::Numeric)
                    });
                }
                if axis.dimension == AxisDimension::Y {
                    if let Some((low, high)) =
                        self.general_column_axis_bounds(axis.pane_id, axis.id())
                    {
                        extend_numeric_bounds(&mut bounds, low);
                        extend_numeric_bounds(&mut bounds, high);
                        include_zero = true;
                    }
                    if let Some((low, high)) =
                        self.general_area_stack_axis_bounds(axis.pane_id, axis.id())
                    {
                        extend_numeric_bounds(&mut bounds, low);
                        extend_numeric_bounds(&mut bounds, high);
                        include_zero = true;
                    }
                } else if let Some((low, high)) =
                    self.general_horizontal_bar_axis_bounds(axis.pane_id, axis.id())
                {
                    extend_numeric_bounds(&mut bounds, low);
                    extend_numeric_bounds(&mut bounds, high);
                    include_zero = true;
                }
                // Automatic linear-family axes start at zero, like general-chart convention
                // (Recharts' default [0, auto]); bars, stacks, and radial values always did.
                if (include_zero || bounds.is_some()) && axis.scale != GeneralScaleType::Logarithmic
                {
                    extend_numeric_bounds(&mut bounds, 0.0);
                }
                // Bars, stacks, areas and histograms grow from the axis line, so only axes of
                // point and path marks reserve an edge margin.
                let cartesian_margin = axis.domain_padding == 0.0
                    && !include_zero
                    && matches!(axis.dimension, AxisDimension::X | AxisDimension::Y)
                    && matches!(
                        axis.scale,
                        GeneralScaleType::Linear
                            | GeneralScaleType::Logarithmic
                            | GeneralScaleType::SymmetricLog
                    );
                bounds.and_then(|(low, high)| {
                    expanded_numeric_domain_for_scale(axis.scale, low, high)
                        .map(|domain| match axis.scale {
                            GeneralScaleType::Linear | GeneralScaleType::RadialLinear => {
                                nice_linear_domain(
                                    domain[0],
                                    domain[1],
                                    axis.tick_count.map_or(5, usize::from),
                                )
                            }
                            _ => domain,
                        })
                        .and_then(|domain| {
                            if cartesian_margin {
                                numeric_domain_with_margin(
                                    axis.scale,
                                    domain,
                                    axis.dimension == AxisDimension::Y,
                                )
                            } else {
                                padded_numeric_domain(axis.scale, domain, axis.domain_padding)
                            }
                        })
                        .map(GeneralAxisDomain::Numeric)
                })
            }
            _ => None,
        }
    }

    #[doc(hidden)]
    pub fn general_axis_effective_domain(&self, id: &str) -> Option<GeneralAxisDomain> {
        let axis = self.general_axis(id)?;
        self.effective_general_axis_domain(axis)
    }

    #[doc(hidden)]
    pub fn pan_general_axis(&mut self, id: &str, fraction: f64) -> Result<(), ChartError> {
        if !fraction.is_finite() {
            return Err(invalid("general axis pan fraction must be finite"));
        }
        let (scale_type, domain) = {
            let axis = self.general_axis(id).ok_or_else(|| {
                ChartError::new(ErrorCode::InvalidHandle, "general axis is stale")
            })?;
            let domain = self
                .effective_general_axis_domain(axis)
                .ok_or_else(|| invalid("general axis has no domain to pan"))?;
            (axis.scale, domain)
        };
        let view =
            match domain {
                GeneralAxisDomain::Numeric(domain) => {
                    let scale = NumericAxisScale::new(scale_type, domain, 0.0, 1.0)
                        .ok_or_else(|| invalid("general axis numeric transform is invalid"))?;
                    let from = scale
                        .invert(fraction)
                        .ok_or_else(|| invalid("general axis pan exceeds the numeric transform"))?;
                    let to = scale
                        .invert(1.0 + fraction)
                        .ok_or_else(|| invalid("general axis pan exceeds the numeric transform"))?;
                    GeneralAxisView::Numeric([from.min(to), from.max(to)])
                }
                GeneralAxisDomain::Temporal(domain) => {
                    let scale = temporal_linear_scale(domain, 0.0, 1.0)
                        .ok_or_else(|| invalid("general axis temporal transform is invalid"))?;
                    let from = scale.invert(fraction).ok_or_else(|| {
                        invalid("general axis pan exceeds the temporal transform")
                    })?;
                    let to = scale.invert(1.0 + fraction).ok_or_else(|| {
                        invalid("general axis pan exceeds the temporal transform")
                    })?;
                    GeneralAxisView::Temporal(temporal_domain_from_f64(from, to).ok_or_else(
                        || invalid("general axis pan exceeds safe epoch milliseconds"),
                    )?)
                }
                GeneralAxisDomain::Category(categories) => {
                    if !matches!(scale_type, GeneralScaleType::Band | GeneralScaleType::Point) {
                        return Err(invalid("category pan requires a band or point axis"));
                    }
                    let axis = self.general_axis(id).expect("the axis was resolved above");
                    let GeneralAxisDomain::Category(base) = self
                        .base_general_axis_domain(axis)
                        .ok_or_else(|| invalid("general category axis has no base domain"))?
                    else {
                        return Err(invalid("general category axis has no category domain"));
                    };
                    let len = categories.len();
                    if len == 0 || base.is_empty() {
                        return Err(invalid("general category axis has no domain to pan"));
                    }
                    let current_start = category_view_start(axis, base.len(), len);
                    let shifted = current_start as f64 + fraction * len as f64;
                    if !shifted.is_finite() {
                        return Err(invalid("general category axis pan exceeds its domain"));
                    }
                    let max_start = base.len().saturating_sub(len);
                    GeneralAxisView::Category {
                        start: shifted.round().clamp(0.0, max_start as f64) as usize,
                        len,
                    }
                }
                GeneralAxisDomain::Auto => {
                    return Err(invalid("general axis has no domain to pan"));
                }
            };
        let axis = self
            .general_axes
            .get_mut(id)
            .ok_or_else(|| ChartError::new(ErrorCode::InvalidHandle, "general axis is stale"))?;
        if axis.view_domain.as_ref() == Some(&view) {
            return Ok(());
        }
        axis.view_domain = Some(view);
        self.invalidate_frame_all();
        self.publish_general_axis_view(id);
        Ok(())
    }

    #[doc(hidden)]
    pub fn zoom_general_axis(
        &mut self,
        id: &str,
        factor: f64,
        anchor_value: f64,
    ) -> Result<(), ChartError> {
        if !factor.is_finite() || factor <= 0.0 || !anchor_value.is_finite() {
            return Err(invalid(
                "general axis zoom requires a positive finite factor and finite anchor",
            ));
        }
        let (scale_type, domain) = {
            let axis = self.general_axis(id).ok_or_else(|| {
                ChartError::new(ErrorCode::InvalidHandle, "general axis is stale")
            })?;
            let domain = self
                .effective_general_axis_domain(axis)
                .ok_or_else(|| invalid("general axis has no domain to zoom"))?;
            (axis.scale, domain)
        };
        let view = match domain {
            GeneralAxisDomain::Numeric(domain) => {
                let scale = NumericAxisScale::new(scale_type, domain, 0.0, 1.0)
                    .ok_or_else(|| invalid("general axis numeric transform is invalid"))?;
                let anchor = scale
                    .coordinate(anchor_value)
                    .filter(|value| (0.0..=1.0).contains(value))
                    .ok_or_else(|| {
                        invalid("general axis zoom anchor must be inside the visible domain")
                    })?;
                let from_unit = anchor + (0.0 - anchor) / factor;
                let to_unit = anchor + (1.0 - anchor) / factor;
                let from = scale
                    .invert(from_unit)
                    .ok_or_else(|| invalid("general axis zoom exceeds the numeric transform"))?;
                let to = scale
                    .invert(to_unit)
                    .ok_or_else(|| invalid("general axis zoom exceeds the numeric transform"))?;
                GeneralAxisView::Numeric([from.min(to), from.max(to)])
            }
            GeneralAxisDomain::Temporal(domain) => {
                if anchor_value.fract() != 0.0
                    || anchor_value.abs() > MAX_GENERAL_TEMPORAL_MILLISECONDS as f64
                {
                    return Err(invalid(
                        "general temporal axis zoom anchor must be a safe whole epoch millisecond",
                    ));
                }
                let scale = temporal_linear_scale(domain, 0.0, 1.0)
                    .ok_or_else(|| invalid("general axis temporal transform is invalid"))?;
                let anchor = scale
                    .coordinate(anchor_value)
                    .filter(|value| (0.0..=1.0).contains(value))
                    .ok_or_else(|| {
                        invalid("general axis zoom anchor must be inside the visible domain")
                    })?;
                let from_unit = anchor + (0.0 - anchor) / factor;
                let to_unit = anchor + (1.0 - anchor) / factor;
                let from = scale
                    .invert(from_unit)
                    .ok_or_else(|| invalid("general axis zoom exceeds the temporal transform"))?;
                let to = scale
                    .invert(to_unit)
                    .ok_or_else(|| invalid("general axis zoom exceeds the temporal transform"))?;
                GeneralAxisView::Temporal(
                    temporal_domain_from_f64(from, to).ok_or_else(|| {
                        invalid("general axis zoom exceeds safe epoch milliseconds")
                    })?,
                )
            }
            GeneralAxisDomain::Category(_) => {
                return Err(invalid(
                    "category axes require a category identity zoom anchor",
                ));
            }
            GeneralAxisDomain::Auto => {
                return Err(invalid("general axis has no domain to zoom"));
            }
        };
        let axis = self
            .general_axes
            .get_mut(id)
            .ok_or_else(|| ChartError::new(ErrorCode::InvalidHandle, "general axis is stale"))?;
        if axis.view_domain.as_ref() == Some(&view) {
            return Ok(());
        }
        axis.view_domain = Some(view);
        self.invalidate_frame_all();
        self.publish_general_axis_view(id);
        Ok(())
    }

    #[doc(hidden)]
    pub fn zoom_general_category_axis(
        &mut self,
        id: &str,
        factor: f64,
        anchor_value: &str,
    ) -> Result<(), ChartError> {
        if !factor.is_finite() || factor <= 0.0 {
            return Err(invalid(
                "general category axis zoom requires a positive finite factor",
            ));
        }
        let (start, current_len, next_len, anchor_index, max_start) = {
            let axis = self.general_axis(id).ok_or_else(|| {
                ChartError::new(ErrorCode::InvalidHandle, "general axis is stale")
            })?;
            if !matches!(axis.scale, GeneralScaleType::Band | GeneralScaleType::Point) {
                return Err(invalid("category zoom requires a band or point axis"));
            }
            let GeneralAxisDomain::Category(base) = self
                .base_general_axis_domain(axis)
                .ok_or_else(|| invalid("general category axis has no domain to zoom"))?
            else {
                return Err(invalid("general category axis has no category domain"));
            };
            let current_len = match axis.view_domain.as_ref() {
                Some(GeneralAxisView::Category { len, .. }) => (*len).clamp(1, base.len()),
                _ => base.len(),
            };
            let start = category_view_start(axis, base.len(), current_len);
            let anchor_index = base
                .iter()
                .position(|value| value == anchor_value)
                .filter(|index| *index >= start && *index < start + current_len)
                .ok_or_else(|| {
                    invalid("general category axis zoom anchor must be inside the visible domain")
                })?;
            let next_len = ((current_len as f64 / factor).round() as usize).clamp(1, base.len());
            let max_start = base.len().saturating_sub(next_len);
            (start, current_len, next_len, anchor_index, max_start)
        };
        let relative = if current_len <= 1 {
            0.5
        } else {
            (anchor_index - start) as f64 / (current_len - 1) as f64
        };
        let proposed_start = anchor_index as f64 - relative * (next_len - 1) as f64;
        let axis = self
            .general_axes
            .get_mut(id)
            .ok_or_else(|| ChartError::new(ErrorCode::InvalidHandle, "general axis is stale"))?;
        let view = GeneralAxisView::Category {
            start: proposed_start.round().clamp(0.0, max_start as f64) as usize,
            len: next_len,
        };
        if axis.view_domain.as_ref() == Some(&view) {
            return Ok(());
        }
        axis.view_domain = Some(view);
        self.invalidate_frame_all();
        self.publish_general_axis_view(id);
        Ok(())
    }

    #[doc(hidden)]
    pub fn reset_general_axis_view(&mut self, id: &str) -> bool {
        let Some(axis) = self.general_axes.get_mut(id) else {
            return false;
        };
        if axis.view_domain.take().is_some() {
            self.invalidate_frame_all();
            self.publish_general_axis_view(id);
        }
        true
    }

    fn publish_general_axis_view(&mut self, id: &str) {
        let Some(domain) = self.general_axis(id).and_then(|axis| {
            axis.view_domain
                .as_ref()
                .and_then(|_| self.effective_general_axis_domain(axis))
        }) else {
            self.queue_sync_event(ChartSyncEventKind::GeneralAxisView {
                axis_id: id.to_owned(),
                domain: None,
            });
            return;
        };
        let domain = match domain {
            GeneralAxisDomain::Numeric([from, to]) => GeneralAxisSyncDomain::Numeric { from, to },
            GeneralAxisDomain::Temporal([from, to]) => GeneralAxisSyncDomain::Temporal { from, to },
            GeneralAxisDomain::Category(values) => {
                let (Some(from), Some(to)) = (values.first(), values.last()) else {
                    return;
                };
                GeneralAxisSyncDomain::Category {
                    from: from.clone(),
                    to: to.clone(),
                }
            }
            GeneralAxisDomain::Auto => return,
        };
        self.queue_sync_event(ChartSyncEventKind::GeneralAxisView {
            axis_id: id.to_owned(),
            domain: Some(domain),
        });
    }

    pub(crate) fn apply_external_general_axis_view(
        &mut self,
        id: &str,
        domain: Option<&GeneralAxisSyncDomain>,
    ) -> bool {
        let next = match domain {
            None => None,
            Some(GeneralAxisSyncDomain::Numeric { from, to }) => {
                let axis = match self.general_axis(id) {
                    Some(axis) => axis,
                    None => return false,
                };
                if !matches!(
                    axis.scale,
                    GeneralScaleType::Linear
                        | GeneralScaleType::Logarithmic
                        | GeneralScaleType::SymmetricLog
                        | GeneralScaleType::RadialLinear
                ) || NumericAxisScale::new(axis.scale, [*from, *to], 0.0, 1.0).is_none()
                {
                    return false;
                }
                Some(GeneralAxisView::Numeric([*from, *to]))
            }
            Some(GeneralAxisSyncDomain::Temporal { from, to }) => {
                let axis = match self.general_axis(id) {
                    Some(axis) => axis,
                    None => return false,
                };
                if axis.scale != GeneralScaleType::Temporal
                    || validate_domain(axis.scale, &GeneralAxisDomain::Temporal([*from, *to]))
                        .is_err()
                {
                    return false;
                }
                Some(GeneralAxisView::Temporal([*from, *to]))
            }
            Some(GeneralAxisSyncDomain::Category { from, to }) => {
                let axis = match self.general_axis(id) {
                    Some(axis) => axis,
                    None => return false,
                };
                if !matches!(
                    axis.scale,
                    GeneralScaleType::Band
                        | GeneralScaleType::Point
                        | GeneralScaleType::AngularCategory
                ) {
                    return false;
                }
                let Some(GeneralAxisDomain::Category(base)) = self.base_general_axis_domain(axis)
                else {
                    return false;
                };
                let (Some(start), Some(end)) = (
                    base.iter().position(|value| value == from),
                    base.iter().position(|value| value == to),
                ) else {
                    return false;
                };
                if start > end {
                    return false;
                }
                Some(GeneralAxisView::Category {
                    start,
                    len: end - start + 1,
                })
            }
        };
        let Some(axis) = self.general_axes.get_mut(id) else {
            return false;
        };
        if axis.view_domain == next {
            return false;
        }
        axis.view_domain = next;
        self.invalidate_frame_all();
        true
    }
}

impl ChartEngine {
    pub(crate) fn general_crosshair_sync_at(
        &self,
        pane_index: usize,
    ) -> Option<GeneralCrosshairSyncPosition> {
        let (series_id, row) = self.general_hovered_key()?;
        let series = self.general_series(series_id)?;
        let dataset = self.general_dataset(series.dataset())?;
        let x_axis = self.general_axis(series.x_axis_id())?;
        let y_axis = self.general_axis(series.y_axis_id())?;
        if self.general_axis_pane_index(x_axis.id()) != Some(pane_index)
            || self.general_axis_pane_index(y_axis.id()) != Some(pane_index)
        {
            return None;
        }
        let horizontal = self.general_series_horizontal(series);
        let x = if horizontal {
            dataset
                .y_is_valid(row)
                .then(|| GeneralAxisSyncValue::Numeric {
                    value: dataset.y()[row],
                })
        } else {
            general_index_sync_value(dataset, row)
        }?;
        let y = if horizontal {
            general_index_sync_value(dataset, row)
        } else if series.kind() == GeneralSeriesKind::HeatmapGrid {
            if let Some(values) = dataset.heatmap_y_numeric() {
                values
                    .get(row)
                    .map(|value| GeneralAxisSyncValue::Numeric { value: *value })
            } else {
                let index =
                    usize::try_from(*dataset.heatmap_y_category_indices()?.get(row)?).ok()?;
                Some(GeneralAxisSyncValue::Category {
                    value: dataset.heatmap_y_categories()?.get(index)?.clone(),
                })
            }
        } else {
            dataset
                .y_is_valid(row)
                .then(|| GeneralAxisSyncValue::Numeric {
                    value: dataset.y()[row],
                })
        }?;
        Some(GeneralCrosshairSyncPosition {
            pane_index,
            x_axis_id: x_axis.id().to_owned(),
            y_axis_id: y_axis.id().to_owned(),
            x,
            y,
        })
    }

    /// The hover dimension of a pane whose marks follow an index axis (the Recharts `axis`
    /// tooltip): a pane with an index-axis Cartesian family and no polar family. Horizontal bars
    /// put their category axis on Y. Other panes hover the exact mark under the pointer.
    pub(crate) fn general_axis_hover_dimension(&self, pane_index: usize) -> Option<AxisDimension> {
        let pane_id = self.pane_stable_id(pane_index)?;
        let mut dimension = None;
        for series in self
            .general_series_iter()
            .filter(|series| series.visible() && series.pane_id() == pane_id)
        {
            match series.kind() {
                GeneralSeriesKind::Pie
                | GeneralSeriesKind::Radar
                | GeneralSeriesKind::RadialBar
                | GeneralSeriesKind::PolarArea => return None,
                kind if dimension.is_none() && general_kind_uses_axis_hover(kind) => {
                    dimension = Some(general_index_dimension(kind));
                }
                _ => {}
            }
        }
        dimension
    }

    /// The row whose index-axis position is nearest the pointer among the pane's index-axis
    /// series of `dimension`. Like an exact hit, a pointer outside the plot hovers nothing.
    pub(crate) fn general_axis_hover_hit(
        &self,
        pane_index: usize,
        x_css: f64,
        y_css: f64,
        dimension: AxisDimension,
    ) -> Option<crate::GeneralSeriesHit> {
        if !x_css.is_finite() || !y_css.is_finite() {
            return None;
        }
        let pane_id = self.pane_stable_id(pane_index)?;
        let plot = self.general_plot_rect(pane_index)?;
        if x_css < 0.0 || x_css >= plot.width || y_css < plot.y || y_css >= plot.y + plot.height {
            return None;
        }
        let pointer = if dimension == AxisDimension::Y {
            y_css
        } else {
            x_css
        };
        let mut best: Option<(f64, crate::GeneralSeriesId, usize)> = None;
        for series in self.general_series_iter().filter(|series| {
            series.visible()
                && series.pane_id() == pane_id
                && general_kind_uses_axis_hover(series.kind())
                && general_index_dimension(series.kind()) == dimension
        }) {
            let Some(dataset) = self.general_dataset(series.dataset()) else {
                continue;
            };
            let Some(axis) = self.general_index_axis(series, dimension) else {
                continue;
            };
            let Some((from, to)) =
                general_sync_axis_range(axis, self.general_axis_range_reversed(axis), &plot)
            else {
                continue;
            };
            let Some(domain) = self.effective_general_axis_domain(axis) else {
                continue;
            };
            let (low, high) = (from.min(to), from.max(to));
            let mut consider = |row: usize, coordinate: Option<f64>| {
                let Some(coordinate) = coordinate.filter(|value| (low..=high).contains(value))
                else {
                    return;
                };
                let distance = (coordinate - pointer).abs();
                if best.is_none_or(|(current, _, _)| distance < current) {
                    best = Some((distance, series.id(), row));
                }
            };
            match domain {
                GeneralAxisDomain::Numeric(bounds) => {
                    let (Some(values), Some(scale)) = (
                        dataset.numeric_x(),
                        NumericAxisScale::new(axis.scale, bounds, from, to),
                    ) else {
                        continue;
                    };
                    for (row, value) in values.iter().enumerate() {
                        consider(row, scale.coordinate(*value));
                    }
                }
                GeneralAxisDomain::Temporal(bounds) => {
                    let (Some(values), Some(scale)) = (
                        dataset.temporal_x_epoch_ms(),
                        temporal_linear_scale(bounds, from, to),
                    ) else {
                        continue;
                    };
                    for (row, value) in values.iter().enumerate() {
                        consider(row, scale.coordinate(*value as f64));
                    }
                }
                GeneralAxisDomain::Category(values) => {
                    let (Some(indices), Some(categories)) =
                        (dataset.category_indices(), dataset.categories())
                    else {
                        continue;
                    };
                    let positions: HashMap<&str, usize> = values
                        .iter()
                        .enumerate()
                        .map(|(index, value)| (value.as_str(), index))
                        .collect();
                    let coordinates: Vec<Option<f64>> = categories
                        .iter()
                        .map(|category| {
                            positions.get(category.as_str()).and_then(|&index| {
                                general_sync_category_coordinate(
                                    axis,
                                    values.len(),
                                    from,
                                    to,
                                    index,
                                )
                            })
                        })
                        .collect();
                    for (row, index) in indices.iter().enumerate() {
                        let coordinate = usize::try_from(*index)
                            .ok()
                            .and_then(|index| coordinates.get(index).copied().flatten());
                        consider(row, coordinate);
                    }
                }
                GeneralAxisDomain::Auto => {}
            }
        }
        let (distance, series, row) = best?;
        let dataset = self.general_dataset(self.general_series(series)?.dataset())?;
        Some(crate::GeneralSeriesHit {
            series,
            row,
            row_id: dataset.row_identity(row)?.clone(),
            distance,
        })
    }

    /// The index-axis cursor of an axis-mode hover in `pane_index`: its dimension and its
    /// pane-local X (or chart-space Y for horizontal bars), centered on a band like the marks.
    pub(crate) fn general_axis_hover_cursor(
        &self,
        pane_index: usize,
    ) -> Option<(AxisDimension, f64)> {
        if !self.general_hover_is_axis() {
            return None;
        }
        let (series_id, row) = self.general_hovered_key()?;
        self.general_row_index_coordinate(pane_index, series_id, row)
    }

    /// One row's index-axis dimension and coordinate in `pane_index`, in the cursor's space.
    pub(crate) fn general_row_index_coordinate(
        &self,
        pane_index: usize,
        series_id: crate::GeneralSeriesId,
        row: usize,
    ) -> Option<(AxisDimension, f64)> {
        let series = self.general_series(series_id)?;
        if self.pane_index_for_id(series.pane_id()) != Some(pane_index) {
            return None;
        }
        let dimension = general_index_dimension(series.kind());
        let dataset = self.general_dataset(series.dataset())?;
        let axis = self.general_index_axis(series, dimension)?;
        let plot = self.general_plot_rect(pane_index)?;
        let value = general_index_sync_value(dataset, row)?;
        self.general_sync_coordinate(axis, &value, &plot)
            .map(|coordinate| (dimension, coordinate))
    }

    fn general_index_axis(
        &self,
        series: &crate::GeneralSeries,
        dimension: AxisDimension,
    ) -> Option<&GeneralAxis> {
        self.general_axis(if dimension == AxisDimension::Y {
            series.y_axis_id()
        } else {
            series.x_axis_id()
        })
    }

    pub(crate) fn apply_external_general_crosshair(
        &mut self,
        position: &GeneralCrosshairSyncPosition,
    ) -> bool {
        let Some(pane_index) = self.general_axis_pane_index(&position.x_axis_id) else {
            return false;
        };
        let Some(plot) = self.general_plot_rect(pane_index) else {
            return false;
        };
        let Some(x_axis) = self.general_axis(&position.x_axis_id) else {
            return false;
        };
        let Some(y_axis) = self.general_axis(&position.y_axis_id) else {
            return false;
        };
        if self.general_axis_pane_index(y_axis.id()) != Some(pane_index) {
            return false;
        }
        let Some(x) = self.general_sync_coordinate(x_axis, &position.x, &plot) else {
            return false;
        };
        let Some(y) = self.general_sync_coordinate(y_axis, &position.y, &plot) else {
            return false;
        };
        let changed = self.crosshair != Some((x, y));
        if changed {
            self.crosshair = Some((x, y));
            self.invalidate_frame_overlay();
        }
        // A linked chart shows the same hover feedback as its source: cursor, dots, tooltip.
        let previous = self.general_hovered_key();
        self.update_general_hover(pane_index, x, y);
        changed || previous != self.general_hovered_key()
    }

    fn general_sync_coordinate(
        &self,
        axis: &GeneralAxis,
        value: &GeneralAxisSyncValue,
        plot: &GeneralPlotRect,
    ) -> Option<f64> {
        let (from, to) =
            general_sync_axis_range(axis, self.general_axis_range_reversed(axis), plot)?;
        let coordinate = match (self.effective_general_axis_domain(axis)?, value) {
            (GeneralAxisDomain::Numeric(bounds), GeneralAxisSyncValue::Numeric { value }) => {
                NumericAxisScale::new(axis.scale, bounds, from, to)?.coordinate(*value)?
            }
            (GeneralAxisDomain::Temporal(bounds), GeneralAxisSyncValue::Temporal { value }) => {
                temporal_linear_scale(bounds, from, to)?.coordinate(*value as f64)?
            }
            (GeneralAxisDomain::Category(values), GeneralAxisSyncValue::Category { value }) => {
                let index = values.iter().position(|candidate| candidate == value)?;
                self.category_motion_bounds(axis, value, from, to)
                    .map(|(first, second)| (first + second) / 2.0)
                    .or_else(|| {
                        general_sync_category_coordinate(axis, values.len(), from, to, index)
                    })?
            }
            _ => return None,
        };
        (coordinate >= from.min(to) && coordinate <= from.max(to)).then_some(coordinate)
    }
}

/// Cartesian families whose hover follows their index axis instead of the exact mark.
pub(crate) fn general_kind_uses_axis_hover(kind: GeneralSeriesKind) -> bool {
    matches!(
        kind,
        GeneralSeriesKind::XyLine
            | GeneralSeriesKind::XyArea
            | GeneralSeriesKind::RangeArea
            | GeneralSeriesKind::RangeBar
            | GeneralSeriesKind::ErrorBar
            | GeneralSeriesKind::Column
            | GeneralSeriesKind::HorizontalBar
            | GeneralSeriesKind::BoxPlot
    )
}

fn general_index_dimension(kind: GeneralSeriesKind) -> AxisDimension {
    if kind == GeneralSeriesKind::HorizontalBar {
        AxisDimension::Y
    } else {
        AxisDimension::X
    }
}

/// A row's index-axis datum: its numeric, temporal, or category X.
fn general_index_sync_value(dataset: &GeneralDataset, row: usize) -> Option<GeneralAxisSyncValue> {
    if let Some(values) = dataset.numeric_x() {
        return values
            .get(row)
            .map(|value| GeneralAxisSyncValue::Numeric { value: *value });
    }
    if let Some(values) = dataset.temporal_x_epoch_ms() {
        return values
            .get(row)
            .map(|value| GeneralAxisSyncValue::Temporal { value: *value });
    }
    let index = usize::try_from(*dataset.category_indices()?.get(row)?).ok()?;
    Some(GeneralAxisSyncValue::Category {
        value: dataset.categories()?.get(index)?.clone(),
    })
}

fn general_sync_axis_range(
    axis: &GeneralAxis,
    reversed: bool,
    plot: &GeneralPlotRect,
) -> Option<(f64, f64)> {
    match axis.dimension {
        AxisDimension::X => Some(if reversed {
            (plot.width, 0.0)
        } else {
            (0.0, plot.width)
        }),
        AxisDimension::Y => {
            let bottom = plot.y + plot.height;
            Some(if reversed {
                (plot.y, bottom)
            } else {
                (bottom, plot.y)
            })
        }
        AxisDimension::Angle | AxisDimension::Radius => None,
    }
}

fn general_sync_category_coordinate(
    axis: &GeneralAxis,
    count: usize,
    from: f64,
    to: f64,
    index: usize,
) -> Option<f64> {
    match axis.scale {
        GeneralScaleType::Band => BandScale::new(
            count,
            from,
            to,
            axis.band_padding_inner,
            axis.band_padding_outer,
            0.5,
        )
        .ok()?
        .center(index),
        GeneralScaleType::Point => PointScale::new(count, from, to, axis.band_padding_outer, 0.5)
            .ok()?
            .coordinate(index),
        _ => None,
    }
}

fn normalized_category_bounds(
    axis: &GeneralAxis,
    categories: &[String],
) -> Option<HashMap<String, [f64; 2]>> {
    let band = (axis.scale == GeneralScaleType::Band)
        .then(|| {
            BandScale::new(
                categories.len(),
                0.0,
                1.0,
                axis.band_padding_inner,
                axis.band_padding_outer,
                0.5,
            )
            .ok()
        })
        .flatten();
    let point = (axis.scale == GeneralScaleType::Point)
        .then(|| PointScale::new(categories.len(), 0.0, 1.0, axis.band_padding_outer, 0.5).ok())
        .flatten();
    let angular = (axis.scale == GeneralScaleType::AngularCategory)
        .then(|| {
            let step = std::f64::consts::TAU / categories.len() as f64;
            let start = if axis.reverse {
                step / 2.0
            } else {
                -step / 2.0
            };
            AngularCategoryScale::new(categories.len(), start, !axis.reverse).ok()
        })
        .flatten();
    let mut result = HashMap::with_capacity(categories.len());
    for (index, category) in categories.iter().enumerate() {
        let bounds = if let Some(scale) = band {
            let (first, second) = scale.bounds(index)?;
            [first, second]
        } else if let Some(scale) = angular {
            let (first, second) = scale.sector(index)?;
            [
                first / std::f64::consts::TAU,
                second / std::f64::consts::TAU,
            ]
        } else {
            let coordinate = point?.coordinate(index)?;
            [coordinate, coordinate]
        };
        result.insert(category.clone(), bounds);
    }
    Some(result)
}

fn axis_category_for_row<'a>(
    axis: &GeneralAxis,
    dataset: &'a GeneralDataset,
    row: usize,
) -> Option<&'a str> {
    let (categories, indices) =
        if axis.dimension == AxisDimension::Y && dataset.heatmap_y_categories().is_some() {
            (
                dataset.heatmap_y_categories()?,
                dataset.heatmap_y_category_indices()?,
            )
        } else {
            (dataset.categories()?, dataset.category_indices()?)
        };
    let index = usize::try_from(*indices.get(row)?).ok()?;
    categories.get(index).map(String::as_str)
}

fn category_view_start(axis: &GeneralAxis, base_len: usize, view_len: usize) -> usize {
    match axis.view_domain.as_ref() {
        Some(GeneralAxisView::Category { start, .. }) => {
            (*start).min(base_len.saturating_sub(view_len))
        }
        _ => 0,
    }
}

fn general_reference_values_for_axis<'a>(
    options: &'a crate::GeneralReferenceOptions,
    axis_id: &str,
) -> [Option<&'a crate::GeneralReferenceValue>; 2] {
    match options {
        crate::GeneralReferenceOptions::Line {
            axis_id: reference_axis,
            value,
            ..
        } if reference_axis == axis_id => [Some(value), None],
        crate::GeneralReferenceOptions::Dot {
            x_axis_id,
            y_axis_id,
            x,
            y,
            ..
        } if x_axis_id == axis_id => [Some(x), None],
        crate::GeneralReferenceOptions::Dot {
            x_axis_id,
            y_axis_id,
            x,
            y,
            ..
        } if y_axis_id == axis_id => [Some(y), None],
        crate::GeneralReferenceOptions::Region {
            x_axis_id,
            x_from,
            x_to,
            ..
        } if x_axis_id == axis_id => [x_from.as_ref(), x_to.as_ref()],
        crate::GeneralReferenceOptions::Region {
            y_axis_id,
            y_from,
            y_to,
            ..
        } if y_axis_id == axis_id => [y_from.as_ref(), y_to.as_ref()],
        _ => [None, None],
    }
}

fn fitting_thickness<I>(thicknesses: I, budget: f64) -> f64
where
    I: Iterator<Item = f64>,
{
    thicknesses
        .scan(0.0, |used, thickness| {
            if *used + thickness <= budget {
                *used += thickness;
                Some(Some(thickness))
            } else {
                Some(None)
            }
        })
        .flatten()
        .sum()
}

fn vertical_axis_thickness(axis: &GeneralAxis) -> f64 {
    if axis.layout_thickness > 0.0 {
        axis.layout_thickness
    } else {
        AxisMetrics::price_strip_width(AxisMetrics::DEFAULT_TEXT_WIDTH, 0.0)
    }
}

fn vertical_axis_title_lane(axis: &GeneralAxis, metrics: AxisMetrics) -> f64 {
    if axis.title.is_some() {
        // Rotated titles need one text-height lane plus breathing room from the tick column.
        metrics.axis + 8.0
    } else {
        0.0
    }
}

fn horizontal_axis_thickness(axis: &GeneralAxis, metrics: AxisMetrics) -> f64 {
    if axis.layout_thickness > 0.0 {
        return axis.layout_thickness;
    }
    let rows = if axis.title.is_some() { 2.0 } else { 1.0 };
    (1.0 + AxisMetrics::TICK_LENGTH + 4.0 + rows * (metrics.axis + 4.0)).ceil()
}

fn rotated_tick_extent(width: f64, height: f64, angle_degrees: f64) -> (f64, f64) {
    let (sin, cos) = angle_degrees.to_radians().sin_cos();
    (
        width * cos.abs() + height * sin.abs(),
        width * sin.abs() + height * cos.abs(),
    )
}

fn visible_tick_label_lines(label: &str) -> impl Iterator<Item = &str> {
    label
        .split('\n')
        .take(MAX_GENERAL_TICK_LABEL_LINES)
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
}

fn tick_label_metrics<F>(label: &str, measure: &F, metrics: AxisMetrics) -> (f64, f64, usize)
where
    F: Fn(&str, bool) -> f64,
{
    let mut width = 0.0_f64;
    let mut lines = 0usize;
    for line in visible_tick_label_lines(label) {
        width = width.max(measure(line, false));
        lines += 1;
    }
    let height =
        metrics.axis * lines as f64 + GENERAL_TICK_LINE_GAP * lines.saturating_sub(1) as f64;
    (width, height, lines)
}

fn tick_labels_for_domain(
    axis: &GeneralAxis,
    domain: &GeneralAxisDomain,
    month_names: &MonthNames,
    time_zone: ChartTimeZone,
) -> Vec<String> {
    match (&axis.scale, domain) {
        (
            GeneralScaleType::Linear
            | GeneralScaleType::Logarithmic
            | GeneralScaleType::SymmetricLog
            | GeneralScaleType::RadialLinear,
            GeneralAxisDomain::Numeric(domain),
        ) => {
            let Some(scale) = NumericAxisScale::new(axis.scale, *domain, 0.0, 1.0) else {
                return Vec::new();
            };
            numeric_tick_entries(axis, scale, *domain, axis.tick_count.unwrap_or(6) as usize)
                .into_iter()
                .filter_map(|(value, label)| {
                    scale
                        .coordinate(value)
                        .filter(|coordinate| (0.0..=1.0).contains(coordinate))
                        .map(|_| label)
                })
                .collect()
        }
        (
            GeneralScaleType::Band | GeneralScaleType::Point | GeneralScaleType::AngularCategory,
            GeneralAxisDomain::Category(values),
        ) => category_tick_entries(axis, values)
            .into_iter()
            .map(|(_, label)| label)
            .collect(),
        (GeneralScaleType::Temporal, GeneralAxisDomain::Temporal(domain)) => temporal_tick_entries(
            axis,
            *domain,
            axis.tick_count.unwrap_or(6) as usize,
            month_names,
            time_zone,
        )
        .into_iter()
        .map(|(_, label)| label)
        .collect(),
        _ => Vec::new(),
    }
}

fn axis_ticks(
    chart: &ChartEngine,
    axis: &GeneralAxis,
    domain: &GeneralAxisDomain,
    range_from: f64,
    range_to: f64,
    metrics: AxisMetrics,
) -> Vec<AxisTickLayout> {
    let month_names = &chart.month_names;
    let time_zone = chart.time_zone;
    match (&axis.scale, domain) {
        (
            GeneralScaleType::Linear
            | GeneralScaleType::Logarithmic
            | GeneralScaleType::SymmetricLog
            | GeneralScaleType::RadialLinear,
            GeneralAxisDomain::Numeric(domain),
        ) => {
            let Some(scale) = NumericAxisScale::new(axis.scale, *domain, range_from, range_to)
            else {
                return Vec::new();
            };
            let span = (range_to - range_from).abs();
            let target = axis.tick_count.map_or_else(
                || {
                    // Radius ticks map onto a 0..1 ring fraction, not pixels; use the same five
                    // intervals the automatic radius domain is rounded to.
                    if axis.dimension == AxisDimension::Radius {
                        return 5;
                    }
                    (span / (metrics.axis + axis.min_tick_gap + 8.0))
                        .floor()
                        .clamp(2.0, 10.0) as usize
                },
                usize::from,
            );
            numeric_tick_entries(axis, scale, *domain, target)
                .into_iter()
                .filter_map(|(value, label)| {
                    scale
                        .coordinate(value)
                        .filter(|coordinate| {
                            let low = range_from.min(range_to);
                            let high = range_from.max(range_to);
                            *coordinate >= low && *coordinate <= high
                        })
                        .map(|coordinate| AxisTickLayout {
                            coordinate,
                            label,
                            align: AxisTextAlign::Center,
                        })
                })
                .collect()
        }
        (GeneralScaleType::Temporal, GeneralAxisDomain::Temporal(domain)) => {
            let Some(scale) = temporal_linear_scale(*domain, range_from, range_to) else {
                return Vec::new();
            };
            let span = (range_to - range_from).abs();
            let target = axis.tick_count.map_or_else(
                || {
                    (span / (metrics.axis + axis.min_tick_gap + 8.0))
                        .floor()
                        .clamp(2.0, 10.0) as usize
                },
                usize::from,
            );
            temporal_tick_entries(axis, *domain, target, month_names, time_zone)
                .into_iter()
                .filter_map(|(value, label)| {
                    scale
                        .coordinate(value as f64)
                        .filter(|coordinate| {
                            let low = range_from.min(range_to);
                            let high = range_from.max(range_to);
                            *coordinate >= low && *coordinate <= high
                        })
                        .map(|coordinate| AxisTickLayout {
                            coordinate,
                            label,
                            align: AxisTextAlign::Center,
                        })
                })
                .collect()
        }
        (GeneralScaleType::Band, GeneralAxisDomain::Category(values)) => {
            let Ok(scale) = BandScale::new(
                values.len(),
                range_from,
                range_to,
                axis.band_padding_inner,
                axis.band_padding_outer,
                0.5,
            ) else {
                return Vec::new();
            };
            sampled_category_ticks(axis, values, |index| {
                chart
                    .category_motion_bounds(axis, &values[index], range_from, range_to)
                    .map(|(first, second)| (first + second) / 2.0)
                    .or_else(|| scale.center(index))
            })
        }
        (GeneralScaleType::Point, GeneralAxisDomain::Category(values)) => {
            let Ok(scale) = PointScale::new(
                values.len(),
                range_from,
                range_to,
                axis.band_padding_outer,
                0.5,
            ) else {
                return Vec::new();
            };
            sampled_category_ticks(axis, values, |index| {
                chart
                    .category_motion_bounds(axis, &values[index], range_from, range_to)
                    .map(|(first, second)| (first + second) / 2.0)
                    .or_else(|| scale.coordinate(index))
            })
        }
        (GeneralScaleType::AngularCategory, GeneralAxisDomain::Category(values)) => {
            let step = std::f64::consts::TAU / values.len() as f64;
            let start = if axis.reverse {
                step / 2.0
            } else {
                -step / 2.0
            };
            let Ok(scale) =
                AngularCategoryScale::new(values.len(), range_from + start, !axis.reverse)
            else {
                return Vec::new();
            };
            sampled_category_ticks(axis, values, |index| {
                chart
                    .category_motion_bounds(
                        axis,
                        &values[index],
                        range_from,
                        range_from + std::f64::consts::TAU,
                    )
                    .map(|(first, second)| (first + second) / 2.0)
                    .or_else(|| scale.center(index))
            })
        }
        _ => Vec::new(),
    }
}

fn numeric_tick_entries(
    axis: &GeneralAxis,
    scale: NumericAxisScale,
    domain: [f64; 2],
    target: usize,
) -> Vec<(f64, String)> {
    let explicit = axis.ticks.as_ref().map(|ticks| {
        ticks
            .iter()
            .filter_map(|tick| match tick {
                GeneralAxisTick::Numeric { value, label }
                    if *value >= domain[0] && *value <= domain[1] =>
                {
                    Some((*value, label.as_deref()))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    });
    let values = explicit.as_ref().map_or_else(
        || scale.ticks(target),
        |ticks| ticks.iter().map(|(value, _)| *value).collect(),
    );
    let automatic = format_numeric_ticks(&values);
    values
        .into_iter()
        .zip(automatic)
        .enumerate()
        .map(|(index, (value, automatic))| {
            let label = explicit
                .as_ref()
                .and_then(|ticks| ticks[index].1)
                .map_or(automatic, str::to_owned);
            (value, label)
        })
        .collect()
}

fn temporal_tick_entries(
    axis: &GeneralAxis,
    domain: [i64; 2],
    target: usize,
    month_names: &MonthNames,
    time_zone: ChartTimeZone,
) -> Vec<(i64, String)> {
    let interval = temporal_tick_interval(domain, target);
    if let Some(ticks) = axis.ticks.as_ref() {
        return ticks
            .iter()
            .filter_map(|tick| match tick {
                GeneralAxisTick::Temporal { value, label }
                    if *value >= domain[0] && *value <= domain[1] =>
                {
                    Some((
                        *value,
                        label.clone().unwrap_or_else(|| {
                            format_temporal_tick(*value, interval, month_names, time_zone)
                        }),
                    ))
                }
                _ => None,
            })
            .collect();
    }
    automatic_temporal_ticks(domain, target, month_names, time_zone)
}

/// Calendar-aligned automatic ticks and labels for a temporal domain in epoch milliseconds.
pub(crate) fn automatic_temporal_ticks(
    domain: [i64; 2],
    target: usize,
    month_names: &MonthNames,
    time_zone: ChartTimeZone,
) -> Vec<(i64, String)> {
    let interval = temporal_tick_interval(domain, target);
    temporal_tick_values(domain, interval, time_zone)
        .into_iter()
        .map(|value| {
            (
                value,
                format_temporal_tick(value, interval, month_names, time_zone),
            )
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TemporalTickInterval {
    Fixed(i64),
    Months(i64),
    Years(i64),
}

impl TemporalTickInterval {
    fn approximate_milliseconds(self) -> i64 {
        const DAY: i64 = 86_400_000;
        match self {
            Self::Fixed(milliseconds) => milliseconds,
            Self::Months(months) => months.saturating_mul(30 * DAY),
            Self::Years(years) => years.saturating_mul(365 * DAY),
        }
    }
}

fn temporal_linear_scale(domain: [i64; 2], range_from: f64, range_to: f64) -> Option<LinearScale> {
    LinearScale::new(domain[0] as f64, domain[1] as f64, range_from, range_to).ok()
}

fn temporal_domain_from_f64(from: f64, to: f64) -> Option<[i64; 2]> {
    if !from.is_finite() || !to.is_finite() {
        return None;
    }
    let from = from.round();
    let to = to.round();
    let limit = MAX_GENERAL_TEMPORAL_MILLISECONDS as f64;
    if from.abs() > limit || to.abs() > limit || from >= to {
        return None;
    }
    Some([from as i64, to as i64])
}

fn temporal_tick_interval(domain: [i64; 2], target: usize) -> TemporalTickInterval {
    const FIXED: [i64; 23] = [
        1,
        5,
        10,
        50,
        100,
        250,
        500,
        1_000,
        5_000,
        15_000,
        30_000,
        60_000,
        300_000,
        900_000,
        1_800_000,
        3_600_000,
        10_800_000,
        21_600_000,
        43_200_000,
        86_400_000,
        172_800_000,
        604_800_000,
        1_209_600_000,
    ];
    let span = domain[1] - domain[0];
    let divisor = i64::try_from(target.saturating_sub(1).max(1)).unwrap_or(1);
    let desired = (span + divisor - 1) / divisor;
    if let Some(interval) = FIXED.into_iter().find(|interval| *interval >= desired) {
        return TemporalTickInterval::Fixed(interval);
    }
    for interval in [
        TemporalTickInterval::Months(1),
        TemporalTickInterval::Months(3),
        TemporalTickInterval::Months(6),
        TemporalTickInterval::Years(1),
        TemporalTickInterval::Years(2),
        TemporalTickInterval::Years(5),
        TemporalTickInterval::Years(10),
        TemporalTickInterval::Years(25),
        TemporalTickInterval::Years(50),
        TemporalTickInterval::Years(100),
    ] {
        if interval.approximate_milliseconds() >= desired {
            return interval;
        }
    }

    let year_milliseconds = 365 * 86_400_000;
    let desired_years = ((desired + year_milliseconds - 1) / year_milliseconds).max(1);
    let mut magnitude = 1_i64;
    while magnitude <= desired_years / 10 {
        magnitude = magnitude.saturating_mul(10);
    }
    for multiplier in [1_i64, 2, 5, 10] {
        let step = magnitude.saturating_mul(multiplier);
        if step >= desired_years {
            return TemporalTickInterval::Years(step);
        }
    }
    TemporalTickInterval::Years(desired_years)
}

fn temporal_tick_values(
    domain: [i64; 2],
    interval: TemporalTickInterval,
    time_zone: ChartTimeZone,
) -> Vec<i64> {
    const DAY: i64 = 86_400_000;
    let mut values = Vec::new();

    match interval {
        TemporalTickInterval::Fixed(step) => {
            let start_seconds = domain[0].div_euclid(1_000);
            let start_millis = domain[0].rem_euclid(1_000);
            let local_start = time_zone
                .local_epoch_seconds(start_seconds)
                .checked_mul(1_000)
                .and_then(|value| value.checked_add(start_millis));
            let first = local_start
                .and_then(|value| value.div_euclid(step).checked_mul(step))
                .and_then(|value| {
                    if value < local_start? {
                        value.checked_add(step)
                    } else {
                        Some(value)
                    }
                });
            if let Some(mut local_value) = first {
                while values.len() < usize::from(MAX_GENERAL_AXIS_TICKS) {
                    if let Some(value) = time_zone.utc_millis_from_local_epoch_millis(local_value) {
                        if value > domain[1] {
                            break;
                        }
                        if value >= domain[0] && values.last().copied() != Some(value) {
                            values.push(value);
                        }
                    }
                    let Some(next) = local_value.checked_add(step) else {
                        break;
                    };
                    local_value = next;
                }
            }
        }
        TemporalTickInterval::Months(step) => {
            let seconds = domain[0].div_euclid(1_000);
            let (year, month, _) = if time_zone == ChartTimeZone::default() {
                civil_from_timestamp(seconds)
            } else {
                let Some(parts) = time_zone.local_parts(seconds) else {
                    return values;
                };
                (i64::from(parts.year), parts.month, parts.day)
            };
            let Some(total_month) = year
                .checked_mul(12)
                .and_then(|value| value.checked_add(i64::from(month) - 1))
            else {
                return values;
            };
            let aligned = total_month.div_euclid(step).saturating_mul(step);
            let mut current_month = aligned;
            if calendar_month_milliseconds(current_month, time_zone)
                .is_none_or(|value| value < domain[0])
            {
                current_month = current_month.saturating_add(step);
            }
            if calendar_month_milliseconds(current_month, time_zone).is_some() {
                while values.len() < usize::from(MAX_GENERAL_AXIS_TICKS) {
                    let Some(value) = calendar_month_milliseconds(current_month, time_zone) else {
                        break;
                    };
                    if value > domain[1] {
                        break;
                    }
                    values.push(value);
                    let Some(next) = current_month.checked_add(step) else {
                        break;
                    };
                    current_month = next;
                }
            }
        }
        TemporalTickInterval::Years(step) => {
            let seconds = domain[0].div_euclid(1_000);
            let year = if time_zone == ChartTimeZone::default() {
                civil_from_timestamp(seconds).0
            } else {
                let Some(parts) = time_zone.local_parts(seconds) else {
                    return values;
                };
                i64::from(parts.year)
            };
            let aligned = year.div_euclid(step).saturating_mul(step);
            let first_year = days_from_civil(aligned, 1, 1)
                .and_then(|days| days.checked_mul(DAY))
                .and_then(|local| time_zone.utc_millis_from_local_epoch_millis(local))
                .filter(|value| *value >= domain[0])
                .map_or_else(|| aligned.saturating_add(step), |_| aligned);
            let mut current_year = first_year;
            while values.len() < usize::from(MAX_GENERAL_AXIS_TICKS) {
                let Some(value) = days_from_civil(current_year, 1, 1)
                    .and_then(|days| days.checked_mul(DAY))
                    .and_then(|local| time_zone.utc_millis_from_local_epoch_millis(local))
                else {
                    break;
                };
                if value > domain[1] {
                    break;
                }
                values.push(value);
                let Some(next) = current_year.checked_add(step) else {
                    break;
                };
                current_year = next;
            }
        }
    }
    values
}

fn calendar_month_milliseconds(total_month: i64, time_zone: ChartTimeZone) -> Option<i64> {
    let year = total_month.div_euclid(12);
    let month = u32::try_from(total_month.rem_euclid(12) + 1).ok()?;
    let local = days_from_civil(year, month, 1)?.checked_mul(86_400_000)?;
    time_zone.utc_millis_from_local_epoch_millis(local)
}

fn format_temporal_tick(
    epoch_ms: i64,
    interval: TemporalTickInterval,
    month_names: &MonthNames,
    time_zone: ChartTimeZone,
) -> String {
    let seconds = epoch_ms.div_euclid(1_000);
    let (year, month, day, hour, minute, second) = if time_zone == ChartTimeZone::default() {
        let (year, month, day) = civil_from_timestamp(seconds);
        let seconds_of_day = seconds.rem_euclid(86_400);
        (
            year,
            month,
            day,
            seconds_of_day / 3_600,
            seconds_of_day.rem_euclid(3_600) / 60,
            seconds_of_day.rem_euclid(60),
        )
    } else {
        let Some(parts) = time_zone.local_parts(seconds) else {
            return String::new();
        };
        (
            i64::from(parts.year),
            parts.month,
            parts.day,
            i64::from(parts.hour),
            i64::from(parts.minute),
            i64::from(parts.second),
        )
    };
    let seconds_of_day = hour * 3_600 + minute * 60 + second;
    let month_name = &month_names.short[(month - 1) as usize];
    match interval {
        TemporalTickInterval::Fixed(step) if step < 1_000 => {
            let millisecond = epoch_ms.rem_euclid(1_000);
            format!("{hour:02}:{minute:02}:{second:02}.{millisecond:03}")
        }
        TemporalTickInterval::Fixed(step) if step < 60_000 => {
            format!("{hour:02}:{minute:02}:{second:02}")
        }
        TemporalTickInterval::Fixed(step) if step < 86_400_000 => {
            if seconds_of_day == 0 {
                format!("{day} {month_name}")
            } else {
                format!("{hour:02}:{minute:02}")
            }
        }
        TemporalTickInterval::Fixed(_) => format!("{day} {month_name}"),
        TemporalTickInterval::Months(_) => format!("{month_name} {year}"),
        TemporalTickInterval::Years(_) => year.to_string(),
    }
}

/// One series' contribution to an automatic numeric axis domain: its data bounds and whether the
/// series anchors the domain at zero. This is the O(rows) part of auto-domain resolution, so
/// callers memoize it per dataset generation.
fn scan_general_series_numeric_bounds(
    axis: &GeneralAxis,
    series: &crate::GeneralSeries,
    dataset: &crate::general_data::GeneralDataset,
) -> (Option<(f64, f64)>, bool) {
    let mut bounds: Option<(f64, f64)> = None;
    let mut include_zero = false;
    // Only the value axis of a waterfall or bullet is numeric, in either orientation.
    if series.kind() == crate::GeneralSeriesKind::Waterfall {
        for (start, end, _) in crate::general_series::general_waterfall_rows(dataset)
            .into_iter()
            .flatten()
        {
            extend_numeric_bounds(&mut bounds, start);
            extend_numeric_bounds(&mut bounds, end);
        }
        return (bounds, true);
    }
    if series.kind() == crate::GeneralSeriesKind::Bullet {
        for row in 0..dataset.len() {
            let channels = [
                dataset.y_is_valid(row).then(|| dataset.y()[row]),
                dataset
                    .high_is_valid(row)
                    .then(|| dataset.high().map(|values| values[row]))
                    .flatten(),
                dataset
                    .low_is_valid(row)
                    .then(|| dataset.low().map(|values| values[row]))
                    .flatten(),
            ];
            for value in channels
                .into_iter()
                .chain(dataset.bullet_bands(row))
                .flatten()
            {
                extend_numeric_bounds(&mut bounds, value);
            }
        }
        return (bounds, true);
    }
    if axis.dimension == AxisDimension::Y
        || (axis.dimension == AxisDimension::Radius
            && matches!(
                series.kind(),
                crate::GeneralSeriesKind::Radar
                    | crate::GeneralSeriesKind::PolarArea
                    | crate::GeneralSeriesKind::RadialBar
            ))
    {
        if axis.dimension == AxisDimension::Radius {
            include_zero = true;
        }
        if series.kind() == crate::GeneralSeriesKind::HeatmapGrid
            && let Some(values) = dataset.heatmap_y_numeric()
        {
            for &value in values {
                if axis.scale == GeneralScaleType::Logarithmic && value <= 0.0 {
                    continue;
                }
                extend_numeric_bounds(&mut bounds, value);
            }
            return (bounds, include_zero);
        }
        if series.kind() == crate::GeneralSeriesKind::Column {
            include_zero = true;
            return (bounds, include_zero);
        }
        if series.kind() == crate::GeneralSeriesKind::XyArea && series.stack_id().is_some() {
            include_zero = true;
            return (bounds, include_zero);
        }
        if matches!(
            series.kind(),
            crate::GeneralSeriesKind::RangeArea | crate::GeneralSeriesKind::RangeBar
        ) {
            let Some(low_values) = dataset.low() else {
                return (bounds, include_zero);
            };
            for (index, &high) in dataset.y().iter().enumerate() {
                let low = low_values[index];
                if !dataset.y_is_valid(index)
                    || !dataset.low_is_valid(index)
                    || (axis.scale == GeneralScaleType::Logarithmic && (low <= 0.0 || high <= 0.0))
                {
                    continue;
                }
                extend_numeric_bounds(&mut bounds, low);
                extend_numeric_bounds(&mut bounds, high);
            }
            return (bounds, include_zero);
        }
        if series.kind() == crate::GeneralSeriesKind::BoxPlot {
            let (Some(min_values), Some(max_values), Some(q1_values), Some(q3_values)) = (
                dataset.low(),
                dataset.high(),
                dataset.x_low(),
                dataset.x_high(),
            ) else {
                return (bounds, include_zero);
            };
            for (index, &median) in dataset.y().iter().enumerate() {
                if !dataset.y_is_valid(index)
                    || !dataset.low_is_valid(index)
                    || !dataset.high_is_valid(index)
                    || !dataset.x_low_is_valid(index)
                    || !dataset.x_high_is_valid(index)
                {
                    continue;
                }
                let values = [
                    min_values[index],
                    q1_values[index],
                    median,
                    q3_values[index],
                    max_values[index],
                ];
                if axis.scale == GeneralScaleType::Logarithmic
                    && values.iter().any(|value| *value <= 0.0)
                {
                    continue;
                }
                extend_numeric_bounds(&mut bounds, min_values[index]);
                extend_numeric_bounds(&mut bounds, max_values[index]);
            }
            return (bounds, include_zero);
        }
        if series.kind() == crate::GeneralSeriesKind::ErrorBar {
            let (Some(low_values), Some(high_values)) = (dataset.low(), dataset.high()) else {
                return (bounds, include_zero);
            };
            for (index, &value) in dataset.y().iter().enumerate() {
                if !dataset.y_is_valid(index)
                    || (axis.scale == GeneralScaleType::Logarithmic && value <= 0.0)
                {
                    continue;
                }
                extend_numeric_bounds(&mut bounds, value);
                if dataset.low_is_valid(index) {
                    let low = low_values[index];
                    if axis.scale != GeneralScaleType::Logarithmic || low > 0.0 {
                        extend_numeric_bounds(&mut bounds, low);
                    }
                }
                if dataset.high_is_valid(index) {
                    let high = high_values[index];
                    if axis.scale != GeneralScaleType::Logarithmic || high > 0.0 {
                        extend_numeric_bounds(&mut bounds, high);
                    }
                }
            }
            return (bounds, include_zero);
        }
        for (index, &value) in dataset.y().iter().enumerate() {
            if !dataset.y_is_valid(index)
                || (axis.scale == GeneralScaleType::Logarithmic && value <= 0.0)
            {
                continue;
            }
            extend_numeric_bounds(&mut bounds, value);
        }
    } else if series.kind() == crate::GeneralSeriesKind::HorizontalBar {
        include_zero = true;
        if series.stack_id().is_some() {
            return (bounds, include_zero);
        }
        for (index, &value) in dataset.y().iter().enumerate() {
            if dataset.y_is_valid(index) {
                extend_numeric_bounds(&mut bounds, value);
            }
        }
    } else if let Some(values) = dataset.numeric_x() {
        for (index, &value) in values.iter().enumerate() {
            if axis.scale == GeneralScaleType::Logarithmic && value <= 0.0 {
                continue;
            }
            extend_numeric_bounds(&mut bounds, value);
            if series.kind() == crate::GeneralSeriesKind::ErrorBar && dataset.y_is_valid(index) {
                if let Some(low_values) = dataset.x_low()
                    && dataset.x_low_is_valid(index)
                {
                    let low = low_values[index];
                    if axis.scale != GeneralScaleType::Logarithmic || low > 0.0 {
                        extend_numeric_bounds(&mut bounds, low);
                    }
                }
                if let Some(high_values) = dataset.x_high()
                    && dataset.x_high_is_valid(index)
                {
                    let high = high_values[index];
                    if axis.scale != GeneralScaleType::Logarithmic || high > 0.0 {
                        extend_numeric_bounds(&mut bounds, high);
                    }
                }
            }
        }
    }
    (bounds, include_zero)
}

pub(crate) fn extend_numeric_bounds(bounds: &mut Option<(f64, f64)>, value: f64) {
    *bounds = Some(match *bounds {
        Some((low, high)) => (low.min(value), high.max(value)),
        None => (value, value),
    });
}

fn expanded_numeric_domain(low: f64, high: f64) -> Option<[f64; 2]> {
    if low < high {
        return ascending_numeric_domain(low, high);
    }
    let delta = low.abs().max(1.0) * 0.01;
    ascending_numeric_domain(low - delta, high + delta)
        .or_else(|| ascending_numeric_domain(low - delta, low))
        .or_else(|| ascending_numeric_domain(low, high + delta))
}

fn expanded_numeric_domain_for_scale(
    scale: GeneralScaleType,
    low: f64,
    high: f64,
) -> Option<[f64; 2]> {
    match scale {
        GeneralScaleType::Logarithmic => {
            if low <= 0.0 || !low.is_finite() || !high.is_finite() {
                return None;
            }
            if low < high {
                return Some([low, high]);
            }
            let factor = 1.01;
            let lower = low / factor;
            let upper = high * factor;
            ascending_numeric_domain(lower, upper)
                .or_else(|| ascending_numeric_domain(lower, low))
                .or_else(|| ascending_numeric_domain(low, upper))
                .or_else(|| {
                    let next = f64::from_bits(low.to_bits().saturating_add(1));
                    ascending_numeric_domain(low, next)
                })
        }
        GeneralScaleType::Linear
        | GeneralScaleType::SymmetricLog
        | GeneralScaleType::RadialLinear => expanded_numeric_domain(low, high),
        _ => None,
    }
}

fn padded_axis_domain(axis: &GeneralAxis, domain: GeneralAxisDomain) -> Option<GeneralAxisDomain> {
    match domain {
        GeneralAxisDomain::Numeric(domain) => {
            padded_numeric_domain(axis.scale, domain, axis.domain_padding)
                .map(GeneralAxisDomain::Numeric)
        }
        domain => Some(domain),
    }
}

fn padded_numeric_domain(
    scale_type: GeneralScaleType,
    domain: [f64; 2],
    padding: f64,
) -> Option<[f64; 2]> {
    if padding == 0.0 {
        return Some(domain);
    }
    let scale = NumericAxisScale::new(scale_type, domain, 0.0, 1.0)?;
    let lower = scale
        .invert(-padding)
        .filter(|value| value.is_finite())
        .unwrap_or(domain[0]);
    let upper = scale
        .invert(1.0 + padding)
        .filter(|value| value.is_finite())
        .unwrap_or(domain[1]);
    ascending_numeric_domain(lower, upper).or(Some(domain))
}

/// Share of the transformed span an automatic Cartesian domain reserves at each end, so edge
/// points, markers and line caps stay off the axis lines instead of being painted over them.
const AUTO_DOMAIN_MARGIN: f64 = 0.04;

/// An automatic numeric domain with [`AUTO_DOMAIN_MARGIN`] at each end. With `zero_baseline`, an
/// end at exactly zero stays on the axis line, the conventional baseline of a value axis.
fn numeric_domain_with_margin(
    scale_type: GeneralScaleType,
    domain: [f64; 2],
    zero_baseline: bool,
) -> Option<[f64; 2]> {
    let scale = NumericAxisScale::new(scale_type, domain, 0.0, 1.0)?;
    let end = |value: f64, fraction: f64| {
        if zero_baseline && value == 0.0 {
            value
        } else {
            scale
                .invert(fraction)
                .filter(|value| value.is_finite())
                .unwrap_or(value)
        }
    };
    ascending_numeric_domain(
        end(domain[0], -AUTO_DOMAIN_MARGIN),
        end(domain[1], 1.0 + AUTO_DOMAIN_MARGIN),
    )
    .or(Some(domain))
}

fn temporal_domain_with_margin(domain: GeneralAxisDomain) -> GeneralAxisDomain {
    let GeneralAxisDomain::Temporal([low, high]) = domain else {
        return domain;
    };
    let pad = ((high - low) as f64 * AUTO_DOMAIN_MARGIN).round() as i64;
    GeneralAxisDomain::Temporal([
        (low - pad).max(-MAX_GENERAL_TEMPORAL_MILLISECONDS),
        (high + pad).min(MAX_GENERAL_TEMPORAL_MILLISECONDS),
    ])
}

fn ascending_numeric_domain(from: f64, to: f64) -> Option<[f64; 2]> {
    (from.is_finite() && to.is_finite() && from < to).then_some([from, to])
}

fn expanded_temporal_domain(low: i64, high: i64) -> Option<GeneralAxisDomain> {
    if low < high {
        return Some(GeneralAxisDomain::Temporal([low, high]));
    }
    if low < MAX_GENERAL_TEMPORAL_MILLISECONDS {
        Some(GeneralAxisDomain::Temporal([low, low + 1]))
    } else if low > -MAX_GENERAL_TEMPORAL_MILLISECONDS {
        Some(GeneralAxisDomain::Temporal([low - 1, low]))
    } else {
        None
    }
}

fn sampled_category_ticks<F>(
    axis: &GeneralAxis,
    values: &[String],
    coordinate: F,
) -> Vec<AxisTickLayout>
where
    F: Fn(usize) -> Option<f64>,
{
    if axis.ticks.is_some() {
        return category_tick_entries(axis, values)
            .into_iter()
            .filter_map(|(index, label)| {
                coordinate(index).map(|coordinate| AxisTickLayout {
                    coordinate,
                    label,
                    align: AxisTextAlign::Center,
                })
            })
            .collect();
    }
    let limit = axis
        .tick_count
        .map(usize::from)
        .unwrap_or(MAX_GENERAL_AXIS_TICKS as usize)
        .min(MAX_GENERAL_AXIS_TICKS as usize);
    if values.is_empty() || limit == 0 {
        return Vec::new();
    }
    let stride = values.len().div_ceil(limit).max(1);
    values
        .iter()
        .enumerate()
        .step_by(stride)
        .filter_map(|(index, label)| {
            coordinate(index).map(|coordinate| AxisTickLayout {
                coordinate,
                label: label.clone(),
                align: AxisTextAlign::Center,
            })
        })
        .collect()
}

fn category_tick_entries(axis: &GeneralAxis, values: &[String]) -> Vec<(usize, String)> {
    let Some(ticks) = axis.ticks.as_ref() else {
        return values
            .iter()
            .take(MAX_GENERAL_AXIS_TICKS as usize)
            .enumerate()
            .map(|(index, value)| (index, value.clone()))
            .collect();
    };
    let requested: HashMap<&str, &GeneralAxisTick> = ticks
        .iter()
        .filter_map(|tick| match tick {
            GeneralAxisTick::Category { value, .. } => Some((value.as_str(), tick)),
            _ => None,
        })
        .collect();
    values
        .iter()
        .enumerate()
        .filter_map(|(index, value)| {
            let tick = requested.get(value.as_str())?;
            Some((
                index,
                tick.label().map_or_else(|| value.clone(), str::to_owned),
            ))
        })
        .collect()
}

fn collision_filtered_ticks<F>(
    axis: &GeneralAxis,
    mut ticks: Vec<AxisTickLayout>,
    measure: &F,
    metrics: AxisMetrics,
    range_from: f64,
    range_to: f64,
) -> Vec<AxisTickLayout>
where
    F: Fn(&str, bool) -> f64,
{
    ticks.sort_by(|left, right| left.coordinate.total_cmp(&right.coordinate));
    let mut previous_end = f64::NEG_INFINITY;
    let range_start = range_from.min(range_to);
    let range_end = range_from.max(range_to);
    ticks.retain_mut(|tick| {
        let (measured, text_height, lines) = tick_label_metrics(&tick.label, measure, metrics);
        let (start, end) = if axis.dimension == AxisDimension::X {
            let width = if axis.tick_angle == 0.0 {
                measured
            } else {
                rotated_tick_extent(measured, text_height, axis.tick_angle).0
            };
            if !width.is_finite() || width <= 0.0 || width > range_end - range_start {
                return false;
            }
            let half = width / 2.0;
            if axis.tick_angle != 0.0 {
                tick.coordinate = tick.coordinate.clamp(range_start + half, range_end - half);
                tick.align = AxisTextAlign::Center;
                (tick.coordinate - half, tick.coordinate + half)
            } else if tick.coordinate - half < range_start {
                tick.align = AxisTextAlign::Left;
                (tick.coordinate, tick.coordinate + width)
            } else if tick.coordinate + half > range_end {
                tick.align = AxisTextAlign::Right;
                (tick.coordinate - width, tick.coordinate)
            } else {
                tick.align = AxisTextAlign::Center;
                (tick.coordinate - half, tick.coordinate + half)
            }
        } else {
            let extent = text_height / 2.0;
            if lines > 1 {
                if text_height > range_end - range_start {
                    return false;
                }
                tick.coordinate = tick
                    .coordinate
                    .clamp(range_start + extent, range_end - extent);
            }
            (tick.coordinate - extent, tick.coordinate + extent)
        };
        let keep = start >= previous_end + axis.min_tick_gap;
        if keep {
            previous_end = end;
        }
        keep
    });
    ticks
}

fn format_numeric_ticks(values: &[f64]) -> Vec<String> {
    if values.is_empty() {
        return Vec::new();
    }
    let mut positive_steps = values
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .filter(|step| step.is_finite() && *step > 0.0);
    let step = positive_steps
        .next()
        .map(|first| positive_steps.fold(first, f64::min));
    let max_abs = values
        .iter()
        .copied()
        .filter(|value| value.is_finite())
        .map(f64::abs)
        .fold(0.0_f64, f64::max);
    let scientific = max_abs >= 1.0e9
        || (max_abs > 0.0 && max_abs < 1.0e-4)
        || step.is_some_and(|value| value < 1.0e-6);
    if scientific {
        return values
            .iter()
            .map(|value| {
                let normalized = if value.abs() < f64::EPSILON {
                    0.0
                } else {
                    *value
                };
                format!("{normalized:.3e}")
            })
            .collect();
    }

    let precision = step.map_or(0, numeric_tick_precision);
    values
        .iter()
        .map(|value| {
            let zero_epsilon = step.unwrap_or(1.0).abs() * 1.0e-9;
            if value.abs() <= zero_epsilon {
                "0".to_owned()
            } else {
                format!("{value:.precision$}")
            }
        })
        .collect()
}

fn numeric_tick_precision(step: f64) -> usize {
    if !step.is_finite() || step <= 0.0 {
        return 0;
    }
    for precision in 0..=6 {
        let scaled = step * 10_f64.powi(precision as i32);
        if (scaled - scaled.round()).abs() <= scaled.abs().max(1.0) * 1.0e-9 {
            return precision;
        }
    }
    6
}

fn plain_axis_label(text: String, x: f64, y: f64, color: Color, align: AxisTextAlign) -> AxisLabel {
    AxisLabel {
        text,
        x,
        y,
        color,
        align,
        midpoint: AxisTextMidpoint::Label,
        font_scale: AXIS_FONT_SCALE,
        bold: false,
        background: None,
        background_corners: AxisLabelCorners::NONE,
        measure_extra: 0.0,
        attach_group: None,
        border: None,
        open_border_side: None,
    }
}

impl Default for GeneralAxisRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ChartEngine {
    /// Validate one axis definition against its pane without inserting or replacing it.
    pub fn validate_general_axis_definition(
        &self,
        options: &GeneralAxisOptions,
    ) -> Result<(), ChartError> {
        self.pane_stable_id(options.pane)
            .ok_or_else(|| invalid("general axis references a stale pane"))?;
        let horizontal_domain = self
            .pane_horizontal_domain(options.pane)
            .ok_or_else(|| invalid("general axis pane has no horizontal domain"))?;
        validate_options(options)?;
        validate_compatibility(horizontal_domain, options)
    }

    pub fn add_general_axis(&mut self, options: GeneralAxisOptions) -> Result<(), ChartError> {
        let pane_id = self
            .pane_stable_id(options.pane)
            .ok_or_else(|| invalid("general axis references a stale pane"))?;
        self.validate_general_axis_definition(&options)?;
        self.general_axes.insert(pane_id, options)?;
        self.invalidate_frame_all();
        Ok(())
    }

    pub fn general_axis(&self, id: &str) -> Option<&GeneralAxis> {
        self.general_axes.get(id)
    }

    pub fn general_axis_pane_index(&self, id: &str) -> Option<usize> {
        self.pane_index_for_id(self.general_axes.get(id)?.pane_id)
    }

    /// General axes in insertion order, optionally filtered to the pane currently at `pane`.
    pub fn general_axes(&self, pane: Option<usize>) -> Vec<&GeneralAxis> {
        let pane_id = match pane {
            Some(index) => match self.pane_stable_id(index) {
                Some(id) => Some(id),
                None => return Vec::new(),
            },
            None => None,
        };
        self.general_axes
            .iter()
            .filter(|axis| pane_id.is_none_or(|id| axis.pane_id == id))
            .collect()
    }

    pub fn set_general_axis_visible(&mut self, id: &str, visible: bool) -> bool {
        let Some(axis) = self.general_axes.get_mut(id) else {
            return false;
        };
        if axis.visible == visible {
            return true;
        }
        axis.visible = visible;
        self.invalidate_frame_all();
        true
    }

    pub fn update_general_axis_options(
        &mut self,
        options: GeneralAxisOptions,
    ) -> Result<(), ChartError> {
        let current = self.general_axis(&options.id).cloned().ok_or_else(|| {
            ChartError::new(ErrorCode::InvalidHandle, "general axis handle is stale")
        })?;
        let pane = self
            .pane_index_for_id(current.pane_id)
            .ok_or_else(|| invalid("general axis references a stale pane"))?;
        if options.pane != pane
            || options.dimension != current.dimension
            || options.scale != current.scale
        {
            return Err(invalid(
                "general axis pane, dimension, and scale are structural",
            ));
        }
        self.validate_general_axis_definition(&options)?;

        let axis = self
            .general_axes
            .get_mut(&options.id)
            .expect("a resolved general axis remains live during one mutation");
        if axis.domain != options.domain {
            axis.view_domain = None;
        }
        axis.position = resolved_position(options.dimension, options.position);
        axis.domain = options.domain;
        axis.reverse = options.reverse;
        axis.visible = options.visible;
        axis.title = options.title;
        axis.tick_count = options.tick_count;
        axis.ticks = options.ticks;
        axis.min_tick_gap = options.min_tick_gap;
        if axis.tick_angle != options.tick_angle {
            axis.layout_thickness = 0.0;
            axis.layout_measured = false;
        }
        axis.tick_angle = options.tick_angle;
        axis.domain_padding = options.domain_padding;
        axis.band_padding_inner = options.band_padding_inner;
        axis.band_padding_outer = options.band_padding_outer;
        axis.zero_line = options.zero_line;
        axis.grid_visible = options.grid_visible;
        axis.line_visible = options.line_visible;
        self.invalidate_frame_all();
        Ok(())
    }

    /// Remove an unpopulated general axis. General-series ownership will add the populated-axis
    /// guard at the same registry boundary when those series are introduced.
    pub fn remove_general_axis(&mut self, id: &str) -> bool {
        if self.general_series_uses_axis(id) {
            return false;
        }
        let removed = self.general_axes.remove(id);
        if removed {
            self.disarm_general_brush_input_for_axis(id);
            self.invalidate_frame_all();
        }
        removed
    }
}

fn validate_options(options: &GeneralAxisOptions) -> Result<(), ChartError> {
    if options.id.is_empty() || options.id.len() > MAX_GENERAL_AXIS_ID_BYTES {
        return Err(invalid(format!(
            "general axis id must contain 1..={MAX_GENERAL_AXIS_ID_BYTES} UTF-8 bytes"
        )));
    }
    if options
        .title
        .as_ref()
        .is_some_and(|title| title.len() > MAX_GENERAL_AXIS_TITLE_BYTES)
    {
        return Err(resource(format!(
            "general axis title exceeds {MAX_GENERAL_AXIS_TITLE_BYTES} UTF-8 bytes"
        )));
    }
    if options
        .tick_count
        .is_some_and(|count| count == 0 || count > MAX_GENERAL_AXIS_TICKS)
    {
        return Err(invalid(format!(
            "general axis tick_count must be in 1..={MAX_GENERAL_AXIS_TICKS}"
        )));
    }
    validate_ticks(options)?;
    if !options.min_tick_gap.is_finite() || !(0.0..=10_000.0).contains(&options.min_tick_gap) {
        return Err(invalid(
            "general axis min_tick_gap must be finite and in 0..=10000",
        ));
    }
    if !options.tick_angle.is_finite() || !(-90.0..=90.0).contains(&options.tick_angle) {
        return Err(invalid(
            "general axis tick_angle must be finite and in -90..=90 degrees",
        ));
    }
    if options.tick_angle != 0.0 && options.dimension != AxisDimension::X {
        return Err(invalid(
            "general axis tick_angle requires a horizontal X axis",
        ));
    }
    if !options.domain_padding.is_finite() || !(0.0..=1.0).contains(&options.domain_padding) {
        return Err(invalid(
            "general axis domain_padding must be finite and in 0..=1",
        ));
    }
    if options.domain_padding != 0.0
        && !matches!(
            options.scale,
            GeneralScaleType::Linear
                | GeneralScaleType::Logarithmic
                | GeneralScaleType::SymmetricLog
        )
    {
        return Err(invalid(
            "general axis domain_padding requires a Cartesian numeric scale",
        ));
    }
    for (name, value) in [
        ("band_padding_inner", options.band_padding_inner),
        ("band_padding_outer", options.band_padding_outer),
    ] {
        if !value.is_finite() || !(0.0..=1.0).contains(&value) {
            return Err(invalid(format!(
                "general axis {name} must be finite and in 0..=1"
            )));
        }
    }
    validate_position(options.dimension, options.position)?;
    validate_domain(options.scale, &options.domain)
}

fn validate_ticks(options: &GeneralAxisOptions) -> Result<(), ChartError> {
    let Some(ticks) = options.ticks.as_ref() else {
        return Ok(());
    };
    if options.tick_count.is_some() {
        return Err(invalid(
            "general axis tick_count and explicit ticks are mutually exclusive",
        ));
    }
    if ticks.len() > usize::from(MAX_GENERAL_AXIS_TICKS) {
        return Err(resource(format!(
            "general axis explicit ticks exceed {MAX_GENERAL_AXIS_TICKS} entries"
        )));
    }
    let tick_bytes = ticks.iter().try_fold(0usize, |total, tick| {
        total
            .checked_add(tick.label().map_or(0, str::len))
            .and_then(|total| match tick {
                GeneralAxisTick::Category { value, .. } => total.checked_add(value.len()),
                _ => Some(total),
            })
            .ok_or_else(|| resource("general axis explicit tick byte count overflow"))
    })?;
    if tick_bytes > MAX_GENERAL_AXIS_TICK_BYTES {
        return Err(resource(format!(
            "general axis explicit ticks exceed {MAX_GENERAL_AXIS_TICK_BYTES} UTF-8 bytes"
        )));
    }

    match options.scale {
        GeneralScaleType::Linear
        | GeneralScaleType::Logarithmic
        | GeneralScaleType::SymmetricLog
        | GeneralScaleType::RadialLinear => {
            let mut seen = HashSet::with_capacity(ticks.len());
            for tick in ticks {
                let GeneralAxisTick::Numeric { value, .. } = tick else {
                    return Err(invalid("numeric axes require numeric explicit ticks"));
                };
                if !value.is_finite() {
                    return Err(invalid("numeric explicit ticks must be finite"));
                }
                if options.scale == GeneralScaleType::Logarithmic && *value <= 0.0 {
                    return Err(invalid("logarithmic explicit ticks must be positive"));
                }
                let key = if *value == 0.0 { 0 } else { value.to_bits() };
                if !seen.insert(key) {
                    return Err(invalid("general axis explicit tick values must be unique"));
                }
            }
        }
        GeneralScaleType::Temporal => {
            let mut seen = HashSet::with_capacity(ticks.len());
            for tick in ticks {
                let GeneralAxisTick::Temporal { value, .. } = tick else {
                    return Err(invalid("temporal axes require temporal explicit ticks"));
                };
                if value.unsigned_abs() > MAX_GENERAL_TEMPORAL_MILLISECONDS as u64 {
                    return Err(invalid(
                        "temporal explicit ticks must be safe epoch milliseconds",
                    ));
                }
                if !seen.insert(*value) {
                    return Err(invalid("general axis explicit tick values must be unique"));
                }
            }
        }
        GeneralScaleType::Band | GeneralScaleType::Point | GeneralScaleType::AngularCategory => {
            let mut seen = HashSet::with_capacity(ticks.len());
            for tick in ticks {
                let GeneralAxisTick::Category { value, .. } = tick else {
                    return Err(invalid("category axes require category explicit ticks"));
                };
                if !seen.insert(value.as_str()) {
                    return Err(invalid("general axis explicit tick values must be unique"));
                }
            }
        }
    }
    Ok(())
}

fn validate_position(
    dimension: AxisDimension,
    position: Option<AxisPosition>,
) -> Result<(), ChartError> {
    let valid = match (dimension, position) {
        (_, None) => true,
        (AxisDimension::X, Some(AxisPosition::Top | AxisPosition::Bottom)) => true,
        (AxisDimension::Y, Some(AxisPosition::Left | AxisPosition::Right)) => true,
        (AxisDimension::Angle | AxisDimension::Radius, Some(_)) => false,
        _ => false,
    };
    if valid {
        Ok(())
    } else {
        Err(invalid(
            "general axis position is incompatible with its dimension",
        ))
    }
}

fn resolved_position(
    dimension: AxisDimension,
    position: Option<AxisPosition>,
) -> Option<AxisPosition> {
    position.or(match dimension {
        AxisDimension::X => Some(AxisPosition::Bottom),
        AxisDimension::Y => Some(AxisPosition::Left),
        AxisDimension::Angle | AxisDimension::Radius => None,
    })
}

fn validate_domain(scale: GeneralScaleType, domain: &GeneralAxisDomain) -> Result<(), ChartError> {
    match domain {
        GeneralAxisDomain::Auto => Ok(()),
        GeneralAxisDomain::Numeric([from, to]) => {
            if !matches!(
                scale,
                GeneralScaleType::Linear
                    | GeneralScaleType::Logarithmic
                    | GeneralScaleType::SymmetricLog
                    | GeneralScaleType::RadialLinear
            ) {
                return Err(invalid("numeric domain requires a numeric scale"));
            }
            if !from.is_finite() || !to.is_finite() || from >= to {
                return Err(invalid(
                    "numeric domain bounds must be finite and strictly ascending",
                ));
            }
            if scale == GeneralScaleType::Logarithmic && *from <= 0.0 {
                return Err(invalid("logarithmic domain bounds must be positive"));
            }
            Ok(())
        }
        GeneralAxisDomain::Temporal([from, to]) => {
            if scale != GeneralScaleType::Temporal {
                return Err(invalid("temporal domain requires a temporal scale"));
            }
            if from >= to
                || from.unsigned_abs() > MAX_GENERAL_TEMPORAL_MILLISECONDS as u64
                || to.unsigned_abs() > MAX_GENERAL_TEMPORAL_MILLISECONDS as u64
            {
                return Err(invalid(
                    "temporal domain bounds must be strictly ascending safe epoch milliseconds",
                ));
            }
            Ok(())
        }
        GeneralAxisDomain::Category(values) => {
            if !matches!(
                scale,
                GeneralScaleType::Band
                    | GeneralScaleType::Point
                    | GeneralScaleType::AngularCategory
            ) {
                return Err(invalid("category domain requires a category scale"));
            }
            if values.len() > MAX_GENERAL_AXIS_CATEGORIES {
                return Err(resource(format!(
                    "general axis category domain exceeds {MAX_GENERAL_AXIS_CATEGORIES} labels"
                )));
            }
            let bytes = values.iter().try_fold(0usize, |total, value| {
                total
                    .checked_add(value.len())
                    .ok_or_else(|| resource("general axis category domain byte count overflow"))
            })?;
            if bytes > MAX_GENERAL_AXIS_CATEGORY_BYTES {
                return Err(resource(format!(
                    "general axis category domain exceeds {MAX_GENERAL_AXIS_CATEGORY_BYTES} UTF-8 bytes"
                )));
            }
            let mut unique = HashSet::with_capacity(values.len());
            if values.iter().any(|value| !unique.insert(value.as_str())) {
                return Err(invalid("general axis category labels must be unique"));
            }
            Ok(())
        }
    }
}

fn validate_compatibility(
    horizontal_domain: HorizontalDomain,
    options: &GeneralAxisOptions,
) -> Result<(), ChartError> {
    let compatible = match (horizontal_domain, options.dimension, options.scale) {
        (HorizontalDomain::FinancialTime, _, _) => false,
        (HorizontalDomain::Continuous { scale: domain }, AxisDimension::X, axis_scale) => {
            numeric_scale_for_domain(domain) == axis_scale
        }
        (HorizontalDomain::Temporal, AxisDimension::X, GeneralScaleType::Temporal) => true,
        (HorizontalDomain::Category { scale: domain }, AxisDimension::X, axis_scale) => {
            category_scale_for_domain(domain) == axis_scale
        }
        (
            HorizontalDomain::Continuous { .. }
            | HorizontalDomain::Temporal
            | HorizontalDomain::Category { .. },
            AxisDimension::Y,
            GeneralScaleType::Linear
            | GeneralScaleType::Logarithmic
            | GeneralScaleType::SymmetricLog
            | GeneralScaleType::Band
            | GeneralScaleType::Point,
        ) => true,
        (HorizontalDomain::Polar, AxisDimension::Angle, GeneralScaleType::AngularCategory) => true,
        (HorizontalDomain::Polar, AxisDimension::Radius, GeneralScaleType::RadialLinear) => true,
        _ => false,
    };
    if compatible {
        Ok(())
    } else {
        Err(invalid(
            "general axis scale or dimension is incompatible with the pane domain",
        ))
    }
}

fn numeric_scale_for_domain(scale: ContinuousScaleType) -> GeneralScaleType {
    match scale {
        ContinuousScaleType::Linear => GeneralScaleType::Linear,
        ContinuousScaleType::Logarithmic => GeneralScaleType::Logarithmic,
        ContinuousScaleType::SymmetricLog => GeneralScaleType::SymmetricLog,
    }
}

fn category_scale_for_domain(scale: CategoryScaleType) -> GeneralScaleType {
    match scale {
        CategoryScaleType::Band => GeneralScaleType::Band,
        CategoryScaleType::Point => GeneralScaleType::Point,
    }
}

fn invalid(message: impl Into<String>) -> ChartError {
    ChartError::new(ErrorCode::InvalidOptions, message)
}

fn resource(message: impl Into<String>) -> ChartError {
    ChartError::new(ErrorCode::ResourceLimit, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_numeric_domains_keep_marks_off_the_axis_lines() {
        let close = |actual: Option<[f64; 2]>, expected: [f64; 2]| {
            let actual = actual.unwrap();
            assert!(
                (actual[0] - expected[0]).abs() < 1e-9 && (actual[1] - expected[1]).abs() < 1e-9,
                "{actual:?} != {expected:?}"
            );
        };
        let linear = GeneralScaleType::Linear;
        close(
            numeric_domain_with_margin(linear, [10.0, 20.0], true),
            [9.6, 20.4],
        );
        close(
            numeric_domain_with_margin(linear, [0.0, 100.0], false),
            [-4.0, 104.0],
        );
        // A zero end on a value axis stays on the axis line.
        close(
            numeric_domain_with_margin(linear, [0.0, 100.0], true),
            [0.0, 104.0],
        );
        // Logarithmic margins are equal in screen space, not in value.
        close(
            numeric_domain_with_margin(GeneralScaleType::Logarithmic, [1.0, 100.0], true),
            [10f64.powf(-0.08), 10f64.powf(2.08)],
        );
    }
    fn category_axis(pane: usize, id: &str) -> GeneralAxisOptions {
        GeneralAxisOptions::new(id, pane, AxisDimension::X, GeneralScaleType::Band)
    }

    #[test]
    fn horizontal_axis_reserves_more_height_for_title_and_larger_text() {
        let mut chart = ChartEngine::new_with_initial_domain(
            400.0,
            300.0,
            1.0,
            HorizontalDomain::Category {
                scale: CategoryScaleType::Point,
            },
        )
        .unwrap();
        let x = GeneralAxisOptions::new("x", 0, AxisDimension::X, GeneralScaleType::Point);
        chart.add_general_axis(x.clone()).unwrap();
        chart.recompute_layout_with_measure(true, |text, _| text.len() as f64 * 7.0, |_, _| 0.0);
        let plain = chart.general_plot_rect(0).unwrap();

        let mut titled = x;
        titled.title = Some("Quarter".into());
        chart.update_general_axis_options(titled).unwrap();
        chart.recompute_layout_with_measure(true, |text, _| text.len() as f64 * 7.0, |_, _| 0.0);
        let with_title = chart.general_plot_rect(0).unwrap();
        assert!(with_title.height < plain.height - 10.0);

        chart
            .apply_options(r#"{"layout":{"fontSize":22}}"#)
            .unwrap();
        chart.recompute_layout_with_measure(true, |text, _| text.len() as f64 * 12.0, |_, _| 0.0);
        let large_text = chart.general_plot_rect(0).unwrap();
        assert!(large_text.height < with_title.height - 10.0);
    }

    #[test]
    fn rotated_horizontal_ticks_reserve_height_and_enter_the_shared_axis_frame() {
        let mut chart = ChartEngine::new_with_initial_domain(
            400.0,
            300.0,
            1.0,
            HorizontalDomain::Category {
                scale: CategoryScaleType::Point,
            },
        )
        .unwrap();
        let mut x = GeneralAxisOptions::new("x", 0, AxisDimension::X, GeneralScaleType::Point);
        x.domain = GeneralAxisDomain::Category(vec![
            "January revenue".into(),
            "February revenue".into(),
            "March revenue".into(),
        ]);
        chart.add_general_axis(x.clone()).unwrap();
        let measure = |text: &str, _: bool| text.len() as f64 * 7.0;
        chart.recompute_layout_with_measure(true, measure, |_, _| 0.0);
        let plain = chart.general_plot_rect(0).unwrap();

        x.tick_angle = -60.0;
        chart.update_general_axis_options(x.clone()).unwrap();
        chart.recompute_layout_with_measure(true, measure, |_, _| 0.0);
        let rotated = chart.general_plot_rect(0).unwrap();
        assert!(rotated.height < plain.height - 35.0);
        let mut frame = AxisFrame::default();
        chart.append_general_axis_frame(&mut frame, &measure);
        assert_eq!(frame.rotated_labels.len(), 3);
        assert!(
            frame
                .rotated_labels
                .iter()
                .all(|label| (label.angle + std::f64::consts::PI / 3.0).abs() < 1e-9)
        );
        assert!(
            frame
                .labels
                .iter()
                .all(|label| !label.text.contains("revenue"))
        );

        x.tick_angle = f64::NAN;
        assert_eq!(
            validate_options(&x).unwrap_err().code(),
            ErrorCode::InvalidOptions
        );
        x.tick_angle = 45.0;
        x.dimension = AxisDimension::Y;
        assert_eq!(
            validate_options(&x).unwrap_err().code(),
            ErrorCode::InvalidOptions
        );
    }

    #[test]
    fn rotated_ticks_keep_the_axis_line_when_a_small_pane_cannot_fit_text() {
        let mut chart = ChartEngine::new_with_initial_domain(
            320.0,
            120.0,
            1.0,
            HorizontalDomain::Category {
                scale: CategoryScaleType::Point,
            },
        )
        .unwrap();
        let mut x = GeneralAxisOptions::new("x", 0, AxisDimension::X, GeneralScaleType::Point);
        x.domain = GeneralAxisDomain::Category(vec!["A long January revenue label".into()]);
        x.tick_angle = -90.0;
        x.title = Some("Month".into());
        chart.add_general_axis(x).unwrap();
        let measure = |text: &str, _: bool| text.len() as f64 * 7.0;
        chart.recompute_layout_with_measure(true, measure, |_, _| 0.0);
        let mut frame = AxisFrame::default();
        chart.append_general_axis_frame(&mut frame, &measure);
        assert!(
            frame
                .bands
                .iter()
                .any(|band| band.width > 100.0 && band.height <= 2.0)
        );
        assert!(frame.labels.iter().any(|label| label.text == "Month"));
        assert!(frame.rotated_labels.is_empty());
        let plot = chart.general_plot_rect(0).unwrap();
        assert!(plot.height > 50.0);
    }

    #[test]
    fn multiline_ticks_use_bounded_shared_lines_for_measurement_and_frame() {
        let mut chart = ChartEngine::new_with_initial_domain(
            400.0,
            300.0,
            1.0,
            HorizontalDomain::Category {
                scale: CategoryScaleType::Point,
            },
        )
        .unwrap();
        let mut x = GeneralAxisOptions::new("x", 0, AxisDimension::X, GeneralScaleType::Point);
        x.domain = GeneralAxisDomain::Category(vec!["Jan".into(), "Feb".into()]);
        x.ticks = Some(vec![
            GeneralAxisTick::Category {
                value: "Jan".into(),
                label: Some("Jan\nRevenue".into()),
            },
            GeneralAxisTick::Category {
                value: "Feb".into(),
                label: Some("Feb\r\nRevenue".into()),
            },
        ]);
        chart.add_general_axis(x.clone()).unwrap();
        let measure = |text: &str, _: bool| text.len() as f64 * 7.0;
        chart.recompute_layout_with_measure(true, measure, |_, _| 0.0);
        let plain_plot = chart.general_plot_rect(0).unwrap();
        let mut plain = AxisFrame::default();
        chart.append_general_axis_frame(&mut plain, &measure);
        assert_eq!(
            plain
                .labels
                .iter()
                .filter(|label| label.text == "Revenue")
                .count(),
            2
        );
        assert!(plain.labels.iter().any(|label| label.text == "Jan"));
        assert!(plain.labels.iter().all(|label| !label.text.contains('\r')));

        x.tick_angle = -45.0;
        chart.update_general_axis_options(x.clone()).unwrap();
        chart.recompute_layout_with_measure(true, measure, |_, _| 0.0);
        let rotated_plot = chart.general_plot_rect(0).unwrap();
        let mut rotated = AxisFrame::default();
        chart.append_general_axis_frame(&mut rotated, &measure);
        assert!(rotated_plot.height < plain_plot.height - 5.0);
        assert_eq!(rotated.rotated_labels.len(), 4);
        assert_eq!(
            rotated
                .rotated_labels
                .iter()
                .filter(|label| label.text == "Revenue")
                .count(),
            2
        );
        assert!(
            rotated
                .rotated_labels
                .iter()
                .all(|label| (label.angle + std::f64::consts::FRAC_PI_4).abs() < 1e-9)
        );

        let mut y = GeneralAxisOptions::new("y", 0, AxisDimension::Y, GeneralScaleType::Linear);
        y.domain = GeneralAxisDomain::Numeric([0.0, 10.0]);
        y.ticks = Some(vec![GeneralAxisTick::Numeric {
            value: 0.0,
            label: Some("Zero\nunits".into()),
        }]);
        chart.add_general_axis(y).unwrap();
        chart.recompute_layout_with_measure(true, measure, |_, _| 0.0);
        let mut both = AxisFrame::default();
        chart.append_general_axis_frame(&mut both, &measure);
        assert!(both.labels.iter().any(|label| label.text == "Zero"));
        assert!(both.labels.iter().any(|label| label.text == "units"));
        assert_eq!(
            tick_label_metrics("1\n2\n3\n4\n5", &measure, chart.axis_metrics()).2,
            4
        );
        x.ticks = Some(vec![GeneralAxisTick::Category {
            value: "Jan".into(),
            label: Some("1\n2\n3\n4\n5".into()),
        }]);
        chart.update_general_axis_options(x).unwrap();
        chart.recompute_layout_with_measure(true, measure, |_, _| 0.0);
        let mut capped = AxisFrame::default();
        chart.append_general_axis_frame(&mut capped, &measure);
        let lines = capped
            .rotated_labels
            .iter()
            .map(|label| label.text.as_str())
            .collect::<Vec<_>>();
        assert_eq!(lines, ["1", "2", "3", "4"]);
    }
    #[test]
    fn compatibility_matrix_accepts_only_matching_axes() {
        let cases = [
            (
                HorizontalDomain::Continuous {
                    scale: ContinuousScaleType::Linear,
                },
                AxisDimension::X,
                GeneralScaleType::Linear,
            ),
            (
                HorizontalDomain::Temporal,
                AxisDimension::X,
                GeneralScaleType::Temporal,
            ),
            (
                HorizontalDomain::Category {
                    scale: CategoryScaleType::Point,
                },
                AxisDimension::X,
                GeneralScaleType::Point,
            ),
            (
                HorizontalDomain::Category {
                    scale: CategoryScaleType::Band,
                },
                AxisDimension::Y,
                GeneralScaleType::Logarithmic,
            ),
            (
                HorizontalDomain::Polar,
                AxisDimension::Angle,
                GeneralScaleType::AngularCategory,
            ),
            (
                HorizontalDomain::Polar,
                AxisDimension::Radius,
                GeneralScaleType::RadialLinear,
            ),
        ];
        for (domain, dimension, scale) in cases {
            let options = GeneralAxisOptions::new("axis", 0, dimension, scale);
            assert!(validate_compatibility(domain, &options).is_ok());
        }

        for (domain, dimension, scale) in [
            (
                HorizontalDomain::FinancialTime,
                AxisDimension::Y,
                GeneralScaleType::Linear,
            ),
            (
                HorizontalDomain::Temporal,
                AxisDimension::X,
                GeneralScaleType::Linear,
            ),
            (
                HorizontalDomain::Category {
                    scale: CategoryScaleType::Band,
                },
                AxisDimension::X,
                GeneralScaleType::Point,
            ),
            (
                HorizontalDomain::Polar,
                AxisDimension::X,
                GeneralScaleType::Linear,
            ),
        ] {
            let options = GeneralAxisOptions::new("axis", 0, dimension, scale);
            assert_eq!(
                validate_compatibility(domain, &options).unwrap_err().code(),
                ErrorCode::InvalidOptions
            );
        }
    }

    #[test]
    fn explicit_domains_validate_scale_bounds_and_category_identity() {
        let mut numeric =
            GeneralAxisOptions::new("value", 0, AxisDimension::Y, GeneralScaleType::Logarithmic);
        numeric.domain = GeneralAxisDomain::Numeric([0.0, 10.0]);
        assert!(validate_options(&numeric).is_err());
        numeric.domain = GeneralAxisDomain::Numeric([0.1, 10.0]);
        assert!(validate_options(&numeric).is_ok());
        numeric.scale = GeneralScaleType::Linear;
        numeric.domain = GeneralAxisDomain::Numeric([-f64::MAX, f64::MAX]);
        assert!(validate_options(&numeric).is_ok());

        let mut temporal =
            GeneralAxisOptions::new("time", 0, AxisDimension::X, GeneralScaleType::Temporal);
        temporal.domain = GeneralAxisDomain::Temporal([
            -MAX_GENERAL_TEMPORAL_MILLISECONDS,
            MAX_GENERAL_TEMPORAL_MILLISECONDS,
        ]);
        assert!(validate_options(&temporal).is_ok());
        temporal.domain = GeneralAxisDomain::Temporal([0, i64::MAX]);
        assert!(validate_options(&temporal).is_err());

        let mut category = category_axis(0, "category");
        category.domain = GeneralAxisDomain::Category(vec!["".into(), "A".into(), "A".into()]);
        assert!(validate_options(&category).is_err());
        category.domain = GeneralAxisDomain::Category(vec!["".into(), "A".into()]);
        assert!(validate_options(&category).is_ok());
    }

    #[test]
    fn position_defaults_and_validation_follow_dimension() {
        assert_eq!(
            resolved_position(AxisDimension::X, None),
            Some(AxisPosition::Bottom)
        );
        assert_eq!(
            resolved_position(AxisDimension::Y, None),
            Some(AxisPosition::Left)
        );
        assert_eq!(resolved_position(AxisDimension::Angle, None), None);
        assert!(validate_position(AxisDimension::X, Some(AxisPosition::Top)).is_ok());
        assert!(validate_position(AxisDimension::X, Some(AxisPosition::Left)).is_err());
        assert!(validate_position(AxisDimension::Radius, Some(AxisPosition::Right)).is_err());
    }

    #[test]
    fn numeric_tick_labels_use_one_stable_precision_per_axis() {
        assert_eq!(
            format_numeric_ticks(&[0.0, 0.25, 0.5, 0.75, 1.0]),
            ["0", "0.25", "0.50", "0.75", "1.00"]
        );
        assert_eq!(
            format_numeric_ticks(&[40.0, 50.0, 60.0, 70.0]),
            ["40", "50", "60", "70"]
        );
        assert_eq!(
            format_numeric_ticks(&[-0.5, 0.0, 0.5]),
            ["-0.5", "0", "0.5"]
        );
        assert!(
            format_numeric_ticks(&[1.0e9, 2.0e9])
                .iter()
                .all(|label| label.contains('e'))
        );
    }

    #[test]
    fn memoized_auto_domains_follow_dataset_generations() {
        use crate::{GeneralSeriesOptions, GeneralXyInput};

        let mut chart = ChartEngine::new(800.0, 400.0, 1.0);
        let pane = chart
            .add_pane_with_domain(
                true,
                HorizontalDomain::Continuous {
                    scale: ContinuousScaleType::Linear,
                },
            )
            .unwrap();
        for (id, dimension) in [("x", AxisDimension::X), ("y", AxisDimension::Y)] {
            chart
                .add_general_axis(GeneralAxisOptions::new(
                    id,
                    pane,
                    dimension,
                    GeneralScaleType::Linear,
                ))
                .unwrap();
        }
        let input = |high: f64| GeneralXyInput::Numeric {
            ids: None,
            x: vec![1.0, 2.0, 3.0],
            y: vec![1.0, high / 2.0, high],
            y_valid: None,
        };
        let dataset = chart.create_general_xy_dataset(input(10.0)).unwrap();
        chart
            .add_general_series(GeneralSeriesOptions::xy_line(pane, dataset, "x", "y"))
            .unwrap();
        let y_high = |chart: &ChartEngine| match chart.general_axis_effective_domain("y") {
            Some(GeneralAxisDomain::Numeric([_, high])) => high,
            other => panic!("unexpected domain {other:?}"),
        };
        let small = y_high(&chart);
        assert!((10.0..100.0).contains(&small));
        // Repeated resolution reuses the scan; a new dataset generation must rescan it.
        assert_eq!(y_high(&chart), small);
        chart
            .replace_general_xy_dataset(dataset, input(1_000.0))
            .unwrap();
        assert!(y_high(&chart) >= 1_000.0);
    }

    #[test]
    fn degenerate_numeric_auto_domains_remain_finite_at_extreme_values() {
        for (scale, value) in [
            (GeneralScaleType::Linear, f64::MAX),
            (GeneralScaleType::Linear, -f64::MAX),
            (GeneralScaleType::SymmetricLog, f64::MAX),
            (GeneralScaleType::Logarithmic, f64::MAX),
            (GeneralScaleType::Logarithmic, f64::from_bits(1)),
        ] {
            let domain = expanded_numeric_domain_for_scale(scale, value, value).unwrap();
            assert!(domain[0].is_finite() && domain[1].is_finite());
            assert!(domain[0] < domain[1]);
            assert!(domain[0] <= value && value <= domain[1]);
            assert!(NumericAxisScale::new(scale, domain, 0.0, 100.0).is_some());
        }
    }

    #[test]
    fn explicit_ticks_are_typed_bounded_unique_and_unambiguous() {
        let mut axis =
            GeneralAxisOptions::new("value", 0, AxisDimension::Y, GeneralScaleType::Linear);
        axis.ticks = Some(vec![
            GeneralAxisTick::Numeric {
                value: 0.0,
                label: Some("Baseline".into()),
            },
            GeneralAxisTick::Numeric {
                value: 1.0,
                label: None,
            },
        ]);
        assert!(validate_options(&axis).is_ok());

        axis.tick_count = Some(2);
        assert!(validate_options(&axis).is_err());
        axis.tick_count = None;
        axis.ticks.as_mut().unwrap().push(GeneralAxisTick::Numeric {
            value: 1.0,
            label: None,
        });
        assert!(validate_options(&axis).is_err());

        axis.ticks = Some(vec![GeneralAxisTick::Temporal {
            value: 0,
            label: None,
        }]);
        assert!(validate_options(&axis).is_err());

        axis.scale = GeneralScaleType::Logarithmic;
        axis.ticks = Some(vec![GeneralAxisTick::Numeric {
            value: 0.0,
            label: None,
        }]);
        assert!(validate_options(&axis).is_err());

        axis.dimension = AxisDimension::Radius;
        axis.scale = GeneralScaleType::RadialLinear;
        axis.ticks = Some(vec![GeneralAxisTick::Numeric {
            value: 1.0,
            label: None,
        }]);
        assert!(validate_options(&axis).is_ok());
        axis.ticks = Some(vec![GeneralAxisTick::Temporal {
            value: 1,
            label: None,
        }]);
        assert!(validate_options(&axis).is_err());
    }

    #[test]
    fn category_views_zoom_by_identity_pan_by_window_and_reset() {
        let mut chart = ChartEngine::new(640.0, 400.0, 1.0);
        let pane = chart
            .add_pane_with_domain(
                true,
                HorizontalDomain::Category {
                    scale: CategoryScaleType::Point,
                },
            )
            .unwrap();
        let mut options = GeneralAxisOptions::new(
            "category-x",
            pane,
            AxisDimension::X,
            GeneralScaleType::Point,
        );
        options.domain = GeneralAxisDomain::Category(
            ["A", "B", "C", "D", "E", "F"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
        );
        chart.add_general_axis(options).unwrap();

        chart
            .zoom_general_category_axis("category-x", 2.0, "C")
            .unwrap();
        assert_eq!(
            chart.general_axis_effective_domain("category-x"),
            Some(GeneralAxisDomain::Category(vec![
                "B".into(),
                "C".into(),
                "D".into(),
            ]))
        );

        chart.pan_general_axis("category-x", 0.34).unwrap();
        assert_eq!(
            chart.general_axis_effective_domain("category-x"),
            Some(GeneralAxisDomain::Category(vec![
                "C".into(),
                "D".into(),
                "E".into(),
            ]))
        );
        let before_rejection = chart.general_axis_effective_domain("category-x");
        assert!(
            chart
                .zoom_general_category_axis("category-x", 2.0, "A")
                .is_err()
        );
        assert_eq!(
            chart.general_axis_effective_domain("category-x"),
            before_rejection
        );

        assert!(chart.reset_general_axis_view("category-x"));
        assert_eq!(
            chart.general_axis_effective_domain("category-x"),
            Some(GeneralAxisDomain::Category(
                ["A", "B", "C", "D", "E", "F"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
            ))
        );
    }

    #[test]
    fn general_axis_sync_uses_category_identity_and_does_not_echo() {
        use crate::{GeneralSeriesOptions, GeneralXyInput, PointerInput};
        let make_chart = |categories: &[&str]| {
            let mut chart = ChartEngine::new(640.0, 400.0, 1.0);
            let pane = chart
                .add_pane_with_domain(
                    true,
                    HorizontalDomain::Category {
                        scale: CategoryScaleType::Point,
                    },
                )
                .unwrap();
            let mut options = GeneralAxisOptions::new(
                "category-x",
                pane,
                AxisDimension::X,
                GeneralScaleType::Point,
            );
            options.domain =
                GeneralAxisDomain::Category(categories.iter().map(|s| (*s).into()).collect());
            chart.add_general_axis(options).unwrap();
            let mut y =
                GeneralAxisOptions::new("y", pane, AxisDimension::Y, GeneralScaleType::Linear);
            y.domain = GeneralAxisDomain::Numeric([0.0, 10.0]);
            chart.add_general_axis(y).unwrap();
            chart.recompute_layout_with_measure(
                true,
                |text, _| text.len() as f64 * 7.0,
                |_, _| 0.0,
            );
            chart
        };
        let mut source = make_chart(&["A", "B", "C", "D", "E"]);
        let mut target = make_chart(&["A", "X", "B", "C", "D", "Y", "E"]);
        source
            .zoom_general_category_axis("category-x", 2.0, "C")
            .unwrap();
        let events = source.take_sync_events();
        assert_eq!(events.len(), 1);
        assert!(matches!(
            events[0].kind,
            ChartSyncEventKind::GeneralAxisView { .. }
        ));
        assert!(target.apply_external_sync_envelope(&events[0]));
        assert!(!target.apply_external_sync_envelope(&events[0]));
        assert_eq!(
            target.general_axis_effective_domain("category-x"),
            Some(GeneralAxisDomain::Category(vec![
                "B".into(),
                "C".into(),
                "D".into()
            ])),
        );
        assert!(target.take_sync_events().is_empty());
        assert!(source.reset_general_axis_view("category-x"));
        let reset = source.take_sync_events();
        assert!(target.apply_external_sync_envelope(&reset[0]));
        assert!(!target.apply_external_sync_envelope(&events[0]));
        assert!(target.take_sync_events().is_empty());
        assert_eq!(
            target.general_axis_effective_domain("category-x"),
            target
                .general_axis("category-x")
                .map(|axis| axis.domain().clone())
        );
        let pane = source.general_axis_pane_index("category-x").unwrap();
        let dataset = source
            .create_general_xy_dataset(GeneralXyInput::Category {
                ids: None,
                categories: ["A", "B", "C", "D", "E"].map(str::to_owned).to_vec(),
                category_indices: vec![0, 1, 2, 3, 4],
                y: vec![1.0, 3.0, 5.0, 7.0, 9.0],
                y_valid: None,
            })
            .unwrap();
        let mut series = GeneralSeriesOptions::xy_line(pane, dataset, "category-x", "y");
        series.point_markers = true;
        source.add_general_series(series).unwrap();
        source.recompute_layout_with_measure(true, |text, _| text.len() as f64 * 7.0, |_, _| 0.0);
        let plot = source.general_plot_rect(pane).unwrap();
        let axis = source.general_axis("category-x").unwrap();
        let x = PointScale::new(5, 0.0, plot.width, axis.band_padding_outer, 0.5)
            .unwrap()
            .coordinate(2)
            .unwrap();
        let y = NumericAxisScale::new(
            GeneralScaleType::Linear,
            [0.0, 10.0],
            plot.y + plot.height,
            plot.y,
        )
        .unwrap()
        .coordinate(5.0)
        .unwrap();
        source.input_pointer_move(
            PointerInput {
                x,
                y,
                ..PointerInput::default()
            },
            false,
        );
        let crosshair_events = source.take_sync_events();
        assert_eq!(crosshair_events.len(), 1);
        assert!(
            matches!(&crosshair_events[0].kind, ChartSyncEventKind::GeneralCrosshair { position }
            if position.x == GeneralAxisSyncValue::Category { value: "C".into() }
                && position.y == GeneralAxisSyncValue::Numeric { value: 5.0 })
        );
        let mut routed_crosshair = crosshair_events[0].clone();
        if let ChartSyncEventKind::GeneralCrosshair { position } = &mut routed_crosshair.kind {
            position.pane_index = 0;
        }
        assert!(target.apply_external_sync_envelope(&routed_crosshair));
        assert!(target.crosshair.is_some());
        let frame = target.build_frame();
        let general_pane = target.general_axis_pane_index("category-x").unwrap();
        let general_segments = target.frame_pane_segments(general_pane).unwrap();
        // General panes keep the synced hover position but paint no crosshair lines.
        assert!(
            !frame.panes[general_pane].main
                [general_segments.trading_end..general_segments.overlay_end]
                .iter()
                .any(|prim| matches!(prim, Prim::VLine { .. } | Prim::HLine { .. }))
        );
        let financial_segments = target.frame_pane_segments(0).unwrap();
        assert!(
            !frame.panes[0].main[financial_segments.trading_end..financial_segments.overlay_end]
                .iter()
                .any(|prim| matches!(prim, Prim::VLine { .. }))
        );
        assert!(!target.apply_external_sync_envelope(&routed_crosshair));
        assert!(target.take_sync_events().is_empty());
        source.input_pointer_move(
            PointerInput {
                x,
                y,
                ..PointerInput::default()
            },
            false,
        );
        assert!(source.take_sync_events().is_empty());
        source.input_pointer_move(
            PointerInput {
                x: -20.0,
                y: -20.0,
                ..PointerInput::default()
            },
            false,
        );
        let leave = source.take_sync_events();
        assert_eq!(leave.len(), 1);
        assert!(matches!(leave[0].kind, ChartSyncEventKind::ClearCrosshair));
        assert!(target.apply_external_sync_envelope(&leave[0]));
        assert!(target.crosshair.is_none());
    }

    #[test]
    fn month_long_temporal_spans_step_by_week_between_two_days_and_two_weeks() {
        const DAY: i64 = 86_400_000;
        let start = 1_717_200_000_000;
        assert_eq!(
            temporal_tick_interval([start, start + 35 * DAY], 6),
            TemporalTickInterval::Fixed(7 * DAY)
        );
        assert_eq!(
            temporal_tick_interval([start, start + 70 * DAY], 6),
            TemporalTickInterval::Fixed(14 * DAY)
        );
        assert_eq!(
            temporal_tick_interval([start, start + 10 * DAY], 6),
            TemporalTickInterval::Fixed(2 * DAY)
        );
    }

    #[test]
    fn temporal_ticks_are_calendar_aligned_bounded_and_locale_aware() {
        let months = MonthNames::english();
        let quarter = TemporalTickInterval::Months(3);
        let values = temporal_tick_values(
            [1_767_225_600_000, 1_783_036_800_000],
            quarter,
            ChartTimeZone::default(),
        );
        assert_eq!(
            values,
            [1_767_225_600_000, 1_775_001_600_000, 1_782_864_000_000]
        );
        assert_eq!(
            values
                .iter()
                .map(|value| {
                    format_temporal_tick(*value, quarter, &months, ChartTimeZone::default())
                })
                .collect::<Vec<_>>(),
            ["Jan 2026", "Apr 2026", "Jul 2026"]
        );

        let full_safe_range = temporal_tick_values(
            [
                -MAX_GENERAL_TEMPORAL_MILLISECONDS,
                MAX_GENERAL_TEMPORAL_MILLISECONDS,
            ],
            temporal_tick_interval(
                [
                    -MAX_GENERAL_TEMPORAL_MILLISECONDS,
                    MAX_GENERAL_TEMPORAL_MILLISECONDS,
                ],
                usize::from(MAX_GENERAL_AXIS_TICKS),
            ),
            ChartTimeZone::default(),
        );
        assert!(!full_safe_range.is_empty());
        assert!(full_safe_range.len() <= usize::from(MAX_GENERAL_AXIS_TICKS));
        assert!(full_safe_range.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn temporal_ticks_use_local_calendar_boundaries() {
        let new_york = ChartTimeZone::parse("America/New_York").unwrap();
        let year = TemporalTickInterval::Years(1);
        let domain = [1_767_200_000_000, 1_767_400_000_000];
        let values = temporal_tick_values(domain, year, new_york);
        assert_eq!(values, [1_767_243_600_000]); // 2026-01-01 00:00 EST = 05:00 UTC.
        assert_eq!(
            format_temporal_tick(values[0], year, &MonthNames::english(), new_york),
            "2026"
        );
    }
}
