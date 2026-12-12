//! Engine-owned projection of host-computed scalar studies.
//!
//! A host owns provider subscriptions and computes values. The chart engine owns validation,
//! generation fencing, series/pane lifecycle, presentation, and group operations.

use crate::indicators::{indicator_output_style, output_style_is_valid};
use crate::{
    ChartEngine, IndicatorChromeOptions, IndicatorOutputStyle, SeriesId, SeriesKind,
    SeriesThresholdRegion,
};
use aeris_charts_core::model::data_validation::{MAX_SAFE_VALUE, validate_timestamp};
use std::fmt;

const NANOS_PER_SECOND: i64 = 1_000_000_000;
const DEFAULT_EXTERNAL_STUDY_LINE_WIDTH: f64 = 2.0;
const MAX_EXTERNAL_STUDY_TITLE_BYTES: usize = 256;
const MAX_EXTERNAL_STUDY_LEGEND_LABEL_BYTES: usize = 128;
const DEFAULT_EXTERNAL_STUDY_COLORS: [&str; 5] =
    ["#335cff", "#FF9800", "#7d52f4", "#fb4ba3", "#fb3748"];

/// Hard chart-local bound for host-computed scalar outputs.
pub const MAX_EXTERNAL_STUDY_OUTPUTS: usize = 256;
/// Hard chart-local bound for study-owned scene objects per study instance.
pub const MAX_EXTERNAL_STUDY_SCENE_OBJECTS: usize = 1_200;
/// Hard chart-local bound for polyline vertices on one study scene object.
pub const MAX_EXTERNAL_STUDY_POLYLINE_POINTS: usize = 512;
/// Hard chart-local bound for cells in one study-owned viewport table.
pub const MAX_EXTERNAL_STUDY_TABLE_CELLS: usize = 256;
/// Hard chart-local bound for horizontal levels per study.
pub const MAX_EXTERNAL_STUDY_LEVELS: usize = 64;
/// Hard chart-local bound for fill-between-series regions per study.
pub const MAX_EXTERNAL_STUDY_FILLS: usize = 32;
/// Fixed-point sub-pixel scale for viewport-edge study scene coordinates
/// (`1_000` units = `1.0` logical CSS pixel).
pub const EXTERNAL_STUDY_EDGE_PX_SCALE: f64 = 1_000.0;
const MAX_EXTERNAL_STUDY_EDGE_MILLIPX: i64 = 100_000_000;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ExternalStudyInputRequirements(u8);

impl ExternalStudyInputRequirements {
    const BARS_BIT: u8 = 1 << 0;
    const TRADES_BIT: u8 = 1 << 1;
    const QUOTES_BIT: u8 = 1 << 2;
    const DEPTH_BIT: u8 = 1 << 3;

    pub const NONE: Self = Self(0);
    pub const BARS: Self = Self(Self::BARS_BIT);

    #[must_use]
    pub const fn with(self, stream: ExternalStudyInputStream) -> Self {
        let bit = match stream {
            ExternalStudyInputStream::Bars => Self::BARS_BIT,
            ExternalStudyInputStream::Trades => Self::TRADES_BIT,
            ExternalStudyInputStream::Quotes => Self::QUOTES_BIT,
            ExternalStudyInputStream::Depth => Self::DEPTH_BIT,
        };
        Self(self.0 | bit)
    }

    #[must_use]
    pub const fn contains(self, stream: ExternalStudyInputStream) -> bool {
        let bit = match stream {
            ExternalStudyInputStream::Bars => Self::BARS_BIT,
            ExternalStudyInputStream::Trades => Self::TRADES_BIT,
            ExternalStudyInputStream::Quotes => Self::QUOTES_BIT,
            ExternalStudyInputStream::Depth => Self::DEPTH_BIT,
        };
        self.0 & bit != 0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExternalStudyInputStream {
    Bars,
    Trades,
    Quotes,
    Depth,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExternalStudyPlotKind {
    Line,
    LineWithBreaks,
    StepLine,
    Histogram,
    Columns,
    Area,
    Circles,
    Cross,
}

/// Horizontal text alignment for study-owned boxes and table cells.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ExternalStudyTextAlign {
    Left,
    #[default]
    Center,
    Right,
}

/// Overflow handling for text rendered inside an [`ExternalStudySceneBox`].
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ExternalStudyTextOverflow {
    /// Legacy behavior: text renders unconstrained relative to box bounds.
    #[default]
    Visible,
    /// Clip text strictly to the box's pixel bounds.
    Clip,
    /// Skip drawing text if measured width (plus horizontal padding) or height exceeds box bounds.
    Hide,
}

/// Vertical text alignment inside study-owned boxes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ExternalStudyTextVAlign {
    Top,
    #[default]
    Middle,
    Bottom,
}

/// Semantic font/marker size scale for study-owned labels, shapes, boxes, and table cells.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ExternalStudyTextSize {
    Tiny,
    Small,
    #[default]
    Normal,
    Large,
}

impl ExternalStudyTextSize {
    #[must_use]
    pub const fn scale_factor(self) -> f64 {
        match self {
            Self::Tiny => 0.74,
            Self::Small => 0.86,
            Self::Normal => 1.0,
            Self::Large => 1.22,
        }
    }
}

/// Semantic vector marker or callout shape for study-owned labels (`plot_shape` / `label.new`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ExternalStudyLabelShape {
    #[default]
    Pill,
    CalloutUp,
    CalloutDown,
    CalloutLeft,
    CalloutRight,
    TextOnly,
    Circle,
    TriangleUp,
    TriangleDown,
    ArrowUp,
    ArrowDown,
    Diamond,
    Square,
    Cross,
    Flag,
}

/// Per-output presentation refinements (line style, horizontal bar offset, histogram baseline,
/// decimal precision, and price-line/value-chip toggles).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ExternalStudyOutputPresentation {
    pub line_style: Option<ExternalStudyLineStyle>,
    pub bar_offset: i32,
    pub histbase: Option<f64>,
    pub precision: Option<u8>,
    pub price_line_visible: Option<bool>,
    pub last_value_visible: Option<bool>,
}

/// One bar-aligned custom OHLC candle/bar emitted by an external study (`plotcandle` / `plotbar`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExternalStudyCandleBar {
    pub timestamp_unix_nanos: i64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub body_color_rgba: Option<u32>,
    pub wick_color_rgba: Option<u32>,
    pub border_color_rgba: Option<u32>,
}

/// Viewport corner anchor for a study-owned dashboard table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExternalStudyTablePosition {
    TopLeft,
    TopCenter,
    TopRight,
    MiddleLeft,
    MiddleCenter,
    MiddleRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

/// Horizontal coordinate space for study-owned scene objects (lines, boxes, polylines, labels).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ExternalStudyHorizontalAnchor {
    /// Horizontal values are bar timestamps in Unix nanoseconds (default).
    #[default]
    Time,
    /// Horizontal values are logical CSS pixel offsets inward from the pane's left edge
    /// (`0` = flush on left edge, positive extends right into the plot), scaled by
    /// [`EXTERNAL_STUDY_EDGE_PX_SCALE`].
    LeftEdgePx,
    /// Horizontal values are logical CSS pixel offsets inward from the pane's right edge
    /// (`0` = flush against the right price axis, positive extends left into the plot), scaled by
    /// [`EXTERNAL_STUDY_EDGE_PX_SCALE`].
    RightEdgePx,
}

/// Study-owned line segment between two `(x, price)` anchors.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ExternalStudySceneLine {
    pub x1_unix_nanos: i64,
    pub y1: f64,
    pub x2_unix_nanos: i64,
    pub y2: f64,
    pub color_rgba: u32,
    pub width: u8,
    pub style: ExternalStudyLineStyle,
    pub extend_left: bool,
    pub extend_right: bool,
    pub x_anchor: ExternalStudyHorizontalAnchor,
}

/// Study-owned shaded fill connecting two [`ExternalStudySceneLine`] objects in the same study.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExternalStudySceneLineFill {
    pub first_object_id: u64,
    pub second_object_id: u64,
    pub color_rgba: u32,
}

/// Study-owned shaded rectangle between two `(x, price)` corners.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExternalStudySceneBox {
    pub left_unix_nanos: i64,
    pub top: f64,
    pub right_unix_nanos: i64,
    pub bottom: f64,
    pub border_color_rgba: Option<u32>,
    pub fill_color_rgba: Option<u32>,
    pub border_width: u8,
    pub border_style: ExternalStudyLineStyle,
    pub extend_left: bool,
    pub extend_right: bool,
    pub text: Option<String>,
    pub text_color_rgba: Option<u32>,
    pub text_halign: ExternalStudyTextAlign,
    pub text_valign: ExternalStudyTextVAlign,
    pub text_size: ExternalStudyTextSize,
    pub x_anchor: ExternalStudyHorizontalAnchor,
    pub text_overflow: ExternalStudyTextOverflow,
    pub text_padding: Option<f64>,
    pub text_auto_contrast: bool,
}

/// Study-owned polyline connecting `(x, price)` vertices.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExternalStudyScenePolyline {
    pub points: Vec<(i64, f64)>,
    pub closed: bool,
    pub line_color_rgba: u32,
    pub fill_color_rgba: Option<u32>,
    pub width: u8,
    pub style: ExternalStudyLineStyle,
    pub x_anchor: ExternalStudyHorizontalAnchor,
}

/// Study-owned circle or circular sector anchored at `(x_unix_nanos, y)`.
#[derive(Clone, Debug, PartialEq)]
pub struct ExternalStudySceneCircle {
    pub x_unix_nanos: i64,
    pub y: f64,
    pub radius_px: f64,
    pub dx_px: f64,
    pub dy_px: f64,
    pub start_angle_rad: f64,
    pub sweep_angle_rad: f64,
    pub fill_color_rgba: Option<u32>,
    pub border_color_rgba: Option<u32>,
    pub border_width: u8,
    pub text: Option<String>,
    pub text_color_rgba: Option<u32>,
    pub text_size: ExternalStudyTextSize,
    pub x_anchor: ExternalStudyHorizontalAnchor,
    pub text_overflow: ExternalStudyTextOverflow,
    pub text_auto_contrast: bool,
}

impl Default for ExternalStudySceneCircle {
    fn default() -> Self {
        Self {
            x_unix_nanos: 0,
            y: 0.0,
            radius_px: 0.0,
            dx_px: 0.0,
            dy_px: 0.0,
            start_angle_rad: 0.0,
            sweep_angle_rad: core::f64::consts::TAU,
            fill_color_rgba: None,
            border_color_rgba: None,
            border_width: 1,
            text: None,
            text_color_rgba: None,
            text_size: ExternalStudyTextSize::Small,
            x_anchor: ExternalStudyHorizontalAnchor::default(),
            text_overflow: ExternalStudyTextOverflow::Visible,
            text_auto_contrast: false,
        }
    }
}

/// Label anchor placement relative to `(x_unix_nanos, y)`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ExternalStudyLabelPlacement {
    #[default]
    Center,
    Above,
    Below,
    Right,
    Left,
}

/// Study-owned text annotation or vector marker anchored at `(x, price)`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExternalStudySceneLabel {
    pub x_unix_nanos: i64,
    pub y: f64,
    pub text: String,
    pub text_color_rgba: u32,
    pub background_color_rgba: Option<u32>,
    pub placement: ExternalStudyLabelPlacement,
    pub shape: ExternalStudyLabelShape,
    pub size: ExternalStudyTextSize,
    pub x_anchor: ExternalStudyHorizontalAnchor,
}

/// One cell inside an [`ExternalStudySceneTable`].
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ExternalStudySceneTableCell {
    pub row: u16,
    pub col: u16,
    pub text: String,
    pub text_color_rgba: Option<u32>,
    pub background_color_rgba: Option<u32>,
    pub align: Option<ExternalStudyTextAlign>,
    pub text_size: ExternalStudyTextSize,
    pub bold: bool,
    pub colspan: u16,
    pub rowspan: u16,
}

/// Study-owned viewport-anchored grid table.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExternalStudySceneTable {
    pub position: ExternalStudyTablePosition,
    pub rows: u16,
    pub cols: u16,
    pub border_color_rgba: Option<u32>,
    pub background_color_rgba: Option<u32>,
    pub border_width: u8,
    pub cells: Vec<ExternalStudySceneTableCell>,
}

/// One study-owned visual scene object kept strictly separate from user drawings.
#[derive(Clone, Debug, PartialEq)]
pub enum ExternalStudySceneObject {
    Line(ExternalStudySceneLine),
    LineFill(ExternalStudySceneLineFill),
    Box(ExternalStudySceneBox),
    Polyline(ExternalStudyScenePolyline),
    Circle(ExternalStudySceneCircle),
    Label(ExternalStudySceneLabel),
    Table(ExternalStudySceneTable),
}

/// Line stroke pattern for study-owned horizontal levels, lines, boxes, and polylines.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ExternalStudyLineStyle {
    #[default]
    Solid,
    Dashed,
    Dotted,
}

/// Study-owned horizontal reference level (`hline`).
#[derive(Clone, Debug, PartialEq)]
pub struct ExternalStudyLevel {
    pub value: f64,
    pub color_rgba: u32,
    pub style: ExternalStudyLineStyle,
    pub title: Option<String>,
}

/// Study-owned shaded band between two scalar outputs of the same study (supports uniform,
/// vertical top-to-bottom gradient, or per-bar dynamic cloud colors).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExternalStudyFill {
    pub first_output_index: usize,
    pub second_output_index: usize,
    pub color_rgba: u32,
    pub bottom_color_rgba: Option<u32>,
    pub per_bar_colors: Vec<(i64, u32)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ExternalStudyOverlayState {
    pub(crate) background_colors: Vec<(i64, u32)>,
    pub(crate) levels: Vec<ExternalStudyLevel>,
    pub(crate) fills: Vec<ExternalStudyFill>,
}

/// Compact incremental scene delta applied to one study's owned scene layer.
#[derive(Clone, Debug, PartialEq)]
pub enum ExternalStudySceneDelta {
    Create {
        object_id: u64,
        object: ExternalStudySceneObject,
    },
    Update {
        object_id: u64,
        object: ExternalStudySceneObject,
    },
    Delete {
        object_id: u64,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExternalStudyPaneTarget {
    Price,
    Dedicated { group: u8 },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExternalStudyScaleTarget {
    Primary,
    Left,
    Overlay,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExternalStudyThresholdRegion {
    pub lower: f64,
    pub upper: f64,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ExternalStudyPointStyle {
    #[default]
    Uniform,
    MomentumHistogram,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExternalStudyOutputDescriptor<'a> {
    pub title: &'a str,
    pub legend_label: Option<&'a str>,
    pub plot: ExternalStudyPlotKind,
    pub pane: ExternalStudyPaneTarget,
    pub scale: ExternalStudyScaleTarget,
    pub settings_available: bool,
    pub threshold_region: Option<ExternalStudyThresholdRegion>,
    pub point_style: ExternalStudyPointStyle,
    pub input_requirements: ExternalStudyInputRequirements,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExternalStudyOutputInfo {
    pub study_id: u64,
    pub output_index: usize,
    pub series_id: SeriesId,
    pub generation: u64,
    pub settings_available: bool,
    pub legend_label: Option<String>,
    pub input_requirements: ExternalStudyInputRequirements,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ExternalStudyOutputState {
    pub(crate) series_id: SeriesId,
    generation: u64,
    settings_available: bool,
    pub(crate) legend_label: Option<String>,
    input_requirements: ExternalStudyInputRequirements,
    /// The output's own visibility from its style, kept apart from the whole-study toggle so
    /// showing the study again never brings back a line the host hid. The series paints only
    /// when both are set.
    output_visible: bool,
    study_visible: bool,
    momentum_histogram: bool,
    presentation: Option<ExternalStudyOutputPresentation>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExternalStudyError {
    LengthMismatch,
    UnsupportedTimestampPrecision,
    NonIncreasingTimestamp,
    InvalidValue,
    InvalidPresentation,
    MetadataTooLong,
    CapacityExceeded,
    InstallationRejected,
}

impl fmt::Display for ExternalStudyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::LengthMismatch => "study timestamps and values must have the same length",
            Self::UnsupportedTimestampPrecision => {
                "study timestamps must be whole supported UTC seconds"
            }
            Self::NonIncreasingTimestamp => "study timestamps must be strictly increasing",
            Self::InvalidValue => {
                "study values must be finite and within the supported scalar range"
            }
            Self::InvalidPresentation => "study presentation is invalid for its plot kind",
            Self::MetadataTooLong => {
                "study title or legend label exceeds the bounded metadata limit"
            }
            Self::CapacityExceeded => "chart external-study output capacity is exhausted",
            Self::InstallationRejected => "chart rejected the study output",
        })
    }
}

impl std::error::Error for ExternalStudyError {}

struct PreparedColumns {
    times: Vec<f64>,
    scalar: Vec<f64>,
}

impl ChartEngine {
    pub fn install_external_study_output(
        &mut self,
        study_id: u64,
        output_index: usize,
        descriptor: ExternalStudyOutputDescriptor<'_>,
        generation: u64,
        timestamps_unix_nanos: &[i64],
        values: &[Option<f64>],
    ) -> Result<bool, ExternalStudyError> {
        self.install_output(
            study_id,
            output_index,
            descriptor,
            generation,
            timestamps_unix_nanos,
            values,
        )
    }

    fn install_output(
        &mut self,
        study_id: u64,
        output_index: usize,
        descriptor: ExternalStudyOutputDescriptor<'_>,
        generation: u64,
        timestamps_unix_nanos: &[i64],
        values: &[Option<f64>],
    ) -> Result<bool, ExternalStudyError> {
        let key = (study_id, output_index);
        if self
            .external_study_outputs
            .get(&key)
            .is_some_and(|state| state.generation >= generation)
        {
            return Ok(false);
        }
        validate_descriptor(descriptor)?;
        let columns = prepare_columns(timestamps_unix_nanos, values)?;
        let columns = match self.primary_buckets() {
            Some(buckets) => fold_scalar_columns(&columns, &buckets),
            None => columns,
        };
        let existing = self.external_study_outputs.get(&key).map(|state| {
            (
                state.series_id,
                state.output_visible,
                state.study_visible,
                state.presentation,
            )
        });
        let (series_id, output_visible, study_visible, saved_presentation) =
            if let Some(existing) = existing {
                let desired_kind = series_kind(descriptor.plot);
                if self.series_entry(existing.0).map(|entry| entry.kind) != Some(desired_kind) {
                    self.convert_series_kind(existing.0, desired_kind);
                }
                set_series_data(self, existing.0, &columns)?;
                existing
            } else {
                if self.external_study_outputs.len() >= MAX_EXTERNAL_STUDY_OUTPUTS {
                    return Err(ExternalStudyError::CapacityExceeded);
                }
                // An output that first arrives while its study is hidden joins it hidden.
                let study_visible = self.external_study_visible(study_id).unwrap_or(true);
                let series_id = self.install_new_external_study_series(
                    study_id,
                    output_index,
                    descriptor,
                    &columns,
                )?;
                self.set_series_visible(series_id, study_visible);
                (series_id, true, study_visible, None)
            };
        apply_presentation(self, series_id, descriptor);
        if let Some(pres) = saved_presentation {
            apply_output_presentation_refinements(self, series_id, pres);
        }
        self.external_study_outputs.insert(
            key,
            ExternalStudyOutputState {
                series_id,
                generation,
                settings_available: descriptor.settings_available,
                legend_label: descriptor.legend_label.map(str::to_owned),
                input_requirements: descriptor.input_requirements,
                output_visible,
                study_visible,
                momentum_histogram: descriptor.point_style
                    == ExternalStudyPointStyle::MomentumHistogram,
                presentation: saved_presentation,
            },
        );
        Ok(true)
    }

    /// Refines per-output presentation (`line_style`, `bar_offset`, `histbase`, `precision`,
    /// `price_line_visible`, `last_value_visible`) on an installed external study output and
    /// retains those refinements across subsequent data pushes.
    pub fn set_external_study_output_presentation(
        &mut self,
        study_id: u64,
        output_index: usize,
        presentation: ExternalStudyOutputPresentation,
    ) -> bool {
        if let Some(base) = presentation.histbase
            && (!base.is_finite() || base.abs() > MAX_SAFE_VALUE)
        {
            return false;
        }
        let key = (study_id, output_index);
        let Some(series_id) = self
            .external_study_outputs
            .get(&key)
            .map(|state| state.series_id)
        else {
            return false;
        };
        if self.series_entry(series_id).is_none() {
            return false;
        }
        if let Some(state) = self.external_study_outputs.get_mut(&key) {
            if state.presentation == Some(presentation) {
                return false;
            }
            state.presentation = Some(presentation);
        }
        apply_output_presentation_refinements(self, series_id, presentation);
        self.invalidate_frame_all();
        true
    }

    /// Installs or replaces a study-owned custom OHLC candlestick or bar series (`plotcandle` /
    /// `plotbar`) with optional per-bar body, wick, and border RGBA overrides.
    #[allow(clippy::too_many_arguments)]
    pub fn set_external_study_candles(
        &mut self,
        study_id: u64,
        output_index: usize,
        title: &str,
        pane: ExternalStudyPaneTarget,
        scale: ExternalStudyScaleTarget,
        ohlc_bars: bool,
        generation: u64,
        bars: &[ExternalStudyCandleBar],
    ) -> Result<bool, ExternalStudyError> {
        if title.len() > MAX_EXTERNAL_STUDY_TITLE_BYTES {
            return Err(ExternalStudyError::MetadataTooLong);
        }
        let key = (study_id, output_index);
        if self
            .external_study_outputs
            .get(&key)
            .is_some_and(|state| state.generation >= generation)
        {
            return Ok(false);
        }
        let mut times = Vec::with_capacity(bars.len());
        let mut open = Vec::with_capacity(bars.len());
        let mut high = Vec::with_capacity(bars.len());
        let mut low = Vec::with_capacity(bars.len());
        let mut close = Vec::with_capacity(bars.len());
        let mut body_colors = Vec::with_capacity(bars.len());
        let mut wick_colors = Vec::with_capacity(bars.len());
        let mut border_colors = Vec::with_capacity(bars.len());
        let buckets = self.primary_buckets();
        let mut previous_second = None;
        let mut previous_slot = None;
        for bar in bars {
            let (second, _) = validate_bar_timestamp(bar.timestamp_unix_nanos)?;
            if previous_second.is_some_and(|prev| prev >= second) {
                return Err(ExternalStudyError::NonIncreasingTimestamp);
            }
            previous_second = Some(second);
            for value in [bar.open, bar.high, bar.low, bar.close] {
                if !value.is_finite() || value.abs() > MAX_SAFE_VALUE {
                    return Err(ExternalStudyError::InvalidValue);
                }
            }
            let Some(slot) = PrimaryBuckets::slot(buckets.as_ref(), second) else {
                continue;
            };
            let colors = [
                bar.body_color_rgba.unwrap_or(0),
                bar.wick_color_rgba.unwrap_or(0),
                bar.border_color_rgba.unwrap_or(0),
            ];
            if previous_slot == Some(slot) {
                // A later bar inside the same primary bar folds into it: the open stays, the
                // range widens, and the close and colors follow the newest bar.
                let last = times.len() - 1;
                high[last] = f64::max(high[last], bar.high);
                low[last] = f64::min(low[last], bar.low);
                close[last] = bar.close;
                [body_colors[last], wick_colors[last], border_colors[last]] = colors;
                continue;
            }
            previous_slot = Some(slot);
            times.push(slot as f64);
            open.push(bar.open);
            high.push(bar.high);
            low.push(bar.low);
            close.push(bar.close);
            body_colors.push(colors[0]);
            wick_colors.push(colors[1]);
            border_colors.push(colors[2]);
        }
        let desired_kind = if ohlc_bars {
            SeriesKind::Bar
        } else {
            SeriesKind::Candlestick
        };
        let existing = self.external_study_outputs.get(&key).map(|state| {
            (
                state.series_id,
                state.output_visible,
                state.study_visible,
                state.presentation,
            )
        });
        let (series_id, output_visible, study_visible, saved_presentation) = if let Some(existing) =
            existing
        {
            if self.series_entry(existing.0).map(|entry| entry.kind) != Some(desired_kind) {
                self.convert_series_kind(existing.0, desired_kind);
            }
            self.set_series_data_styled(
                existing.0,
                &times,
                &open,
                &high,
                &low,
                &close,
                [Some(body_colors), Some(wick_colors), Some(border_colors)],
            )
            .map_err(|_| ExternalStudyError::InstallationRejected)?;
            existing
        } else {
            if self.external_study_outputs.len() >= MAX_EXTERNAL_STUDY_OUTPUTS {
                return Err(ExternalStudyError::CapacityExceeded);
            }
            let study_visible = self.external_study_visible(study_id).unwrap_or(true);
            let chrome = self.indicator_chrome;
            let source_price_format = self.series_entry(0).map(|series| {
                (
                    series.price_format.kind,
                    series.price_format.precision,
                    series.price_format.min_move,
                )
            });
            let series_id = self.add_series(desired_kind);
            if self
                .set_series_data_styled(
                    series_id,
                    &times,
                    &open,
                    &high,
                    &low,
                    &close,
                    [Some(body_colors), Some(wick_colors), Some(border_colors)],
                )
                .is_err()
            {
                let _ = self.remove_series(series_id);
                return Err(ExternalStudyError::InstallationRejected);
            }
            if let Some(series) = self.series_entry_mut(series_id) {
                series.title = title.to_owned();
                series.title_visible = chrome.name_labels_visible;
                series.last_value_visible = chrome.value_labels_visible;
                series.price_line_visible = chrome.price_lines_visible;
                if let Some((kind, precision, min_move)) = source_price_format {
                    series.price_format.kind = kind;
                    series.price_format.precision = precision;
                    series.price_format.min_move = min_move;
                }
            }
            let mut created_pane = None;
            let pane_index = match pane {
                ExternalStudyPaneTarget::Price => 0,
                ExternalStudyPaneTarget::Dedicated { group } => {
                    let pane_key = (study_id, group);
                    if let Some(index) = self
                        .external_study_panes
                        .get(&pane_key)
                        .and_then(|pane_id| self.pane_index_for_id(*pane_id))
                    {
                        index
                    } else {
                        self.external_study_panes.remove(&pane_key);
                        let Some(index) = self.add_pane(false) else {
                            let _ = self.remove_series(series_id);
                            return Err(ExternalStudyError::InstallationRejected);
                        };
                        self.panes[index].stretch_factor = self.separate_pane_stretch();
                        let Some(pane_id) = self.pane_stable_id(index) else {
                            let _ = self.remove_series(series_id);
                            let _ = self.remove_pane(index);
                            return Err(ExternalStudyError::InstallationRejected);
                        };
                        created_pane = Some((pane_key, pane_id, index));
                        index
                    }
                }
            };
            if !self.try_set_series_pane_and_scale(series_id, pane_index, None, scale_id(scale)) {
                let _ = self.remove_series(series_id);
                if let Some((_, _, index)) = created_pane {
                    let _ = self.remove_pane(index);
                }
                return Err(ExternalStudyError::InstallationRejected);
            }
            if let Some((pane_key, pane_id, _)) = created_pane {
                self.external_study_panes.insert(pane_key, pane_id);
            }
            self.set_series_visible(series_id, study_visible);
            (series_id, true, study_visible, None)
        };
        if let Some(series) = self.series_entry_mut(series_id) {
            series.title = title.to_owned();
        }
        if let Some(pres) = saved_presentation {
            apply_output_presentation_refinements(self, series_id, pres);
        }
        self.external_study_outputs.insert(
            key,
            ExternalStudyOutputState {
                series_id,
                generation,
                settings_available: true,
                legend_label: None,
                input_requirements: ExternalStudyInputRequirements::BARS,
                output_visible,
                study_visible,
                momentum_histogram: false,
                presentation: saved_presentation,
            },
        );
        Ok(true)
    }
    fn install_new_external_study_series(
        &mut self,
        study_id: u64,
        output_index: usize,
        descriptor: ExternalStudyOutputDescriptor<'_>,
        columns: &PreparedColumns,
    ) -> Result<SeriesId, ExternalStudyError> {
        let source_price_format = self.series_entry(0).map(|series| {
            (
                series.price_format.kind,
                series.price_format.precision,
                series.price_format.min_move,
            )
        });
        let chrome = self.indicator_chrome;
        let series_id = self.add_series(series_kind(descriptor.plot));
        if let Err(error) = set_series_data(self, series_id, columns) {
            let _ = self.remove_series(series_id);
            return Err(error);
        }
        if let Some(series) = self.series_entry_mut(series_id) {
            series.title = descriptor.title.to_owned();
            series.title_visible = chrome.name_labels_visible;
            series.last_value_visible = chrome.value_labels_visible;
            series.price_line_visible = chrome.price_lines_visible;
            series.line_color = Some(default_output_color(output_index));
            series.line_width = Some(DEFAULT_EXTERNAL_STUDY_LINE_WIDTH);
            if let Some((kind, precision, min_move)) = source_price_format {
                series.price_format.kind = kind;
                series.price_format.precision = precision;
                series.price_format.min_move = min_move;
            }
        }
        self.adopt_scale_price_format(series_id);
        let mut created_pane = None;
        let pane_index = match descriptor.pane {
            ExternalStudyPaneTarget::Price => 0,
            ExternalStudyPaneTarget::Dedicated { group } => {
                let pane_key = (study_id, group);
                if let Some(index) = self
                    .external_study_panes
                    .get(&pane_key)
                    .and_then(|pane_id| self.pane_index_for_id(*pane_id))
                {
                    index
                } else {
                    self.external_study_panes.remove(&pane_key);
                    let Some(index) = self.add_pane(false) else {
                        let _ = self.remove_series(series_id);
                        return Err(ExternalStudyError::InstallationRejected);
                    };
                    self.panes[index].stretch_factor = self.separate_pane_stretch();
                    let Some(pane_id) = self.pane_stable_id(index) else {
                        let _ = self.remove_series(series_id);
                        let _ = self.remove_pane(index);
                        return Err(ExternalStudyError::InstallationRejected);
                    };
                    created_pane = Some((pane_key, pane_id, index));
                    index
                }
            }
        };
        if !self.try_set_series_pane_and_scale(
            series_id,
            pane_index,
            None,
            scale_id(descriptor.scale),
        ) {
            let _ = self.remove_series(series_id);
            if let Some((_, _, index)) = created_pane {
                let _ = self.remove_pane(index);
            }
            return Err(ExternalStudyError::InstallationRejected);
        }
        if let Some((key, pane_id, _)) = created_pane {
            self.external_study_panes.insert(key, pane_id);
        }
        Ok(series_id)
    }

    #[must_use]
    pub fn external_study_output_info(
        &self,
        study_id: u64,
        output_index: usize,
    ) -> Option<ExternalStudyOutputInfo> {
        let state = self.external_study_outputs.get(&(study_id, output_index))?;
        self.series_entry(state.series_id)?;
        Some(output_info(study_id, output_index, state))
    }

    #[must_use]
    pub fn external_study_outputs(&self) -> Vec<ExternalStudyOutputInfo> {
        self.external_study_outputs
            .iter()
            .filter_map(|(&(study_id, output_index), state)| {
                self.series_entry(state.series_id)
                    .map(|_| output_info(study_id, output_index, state))
            })
            .collect()
    }

    /// Whether the chart currently owns at least one live external study output.
    #[must_use]
    pub fn has_external_studies(&self) -> bool {
        self.external_study_outputs
            .values()
            .any(|state| self.series_entry(state.series_id).is_some())
    }

    /// The primary series' bars that external-study samples fold into, or `None` before any
    /// non-study series has bars. The primary is the first live series that no external study
    /// owns, so an output never buckets against itself or another study. Bars past the replay
    /// cutoff count, so stepping replay forward reveals study values that were already published.
    fn primary_buckets(&self) -> Option<PrimaryBuckets<'_>> {
        let primary = self.series.iter().find(|entry| {
            !entry.removed
                && !self
                    .external_study_outputs
                    .values()
                    .any(|state| state.series_id == entry.id)
        })?;
        let opens = self.data.series_all_times(primary.id)?;
        let &last = opens.last()?;
        let end = crate::frame::median_bar_interval(opens)
            .map(|interval| last.saturating_add(interval.ceil() as i64));
        Some(PrimaryBuckets { opens, end })
    }

    /// Return the runtime study that owns a live output series.
    #[must_use]
    pub fn external_study_for_series(&self, series_id: SeriesId) -> Option<u64> {
        self.external_study_outputs
            .iter()
            .find_map(|(&(study_id, _), state)| {
                (state.series_id == series_id && self.series_entry(series_id).is_some())
                    .then_some(study_id)
            })
    }

    pub(crate) fn external_study_series(&self, study_id: u64) -> Vec<SeriesId> {
        self.external_study_outputs
            .iter()
            .filter_map(|(&(candidate, _), state)| {
                (candidate == study_id && self.series_entry(state.series_id).is_some())
                    .then_some(state.series_id)
            })
            .collect()
    }

    /// The whole-study visibility toggle. Outputs hidden through their own style stay hidden
    /// while the study is shown.
    #[must_use]
    pub(crate) fn external_momentum_histogram_series(&self) -> Vec<SeriesId> {
        self.external_study_outputs
            .values()
            .filter(|state| state.momentum_histogram)
            .map(|state| state.series_id)
            .collect()
    }

    pub fn external_study_visible(&self, study_id: u64) -> Option<bool> {
        self.external_study_outputs
            .iter()
            .find_map(|(&(candidate, _), state)| {
                (candidate == study_id && self.series_entry(state.series_id).is_some())
                    .then_some(state.study_visible)
            })
    }

    pub fn set_external_study_visible(&mut self, study_id: u64, visible: bool) -> bool {
        let mut changed = false;
        let mut painted = Vec::new();
        for (&(candidate, _), state) in &mut self.external_study_outputs {
            if candidate == study_id {
                changed |= state.study_visible != visible;
                state.study_visible = visible;
                painted.push((state.series_id, visible && state.output_visible));
            }
        }
        for (id, visible) in painted {
            self.set_series_visible(id, visible);
        }
        changed
    }

    /// Current presentation of one output. `visible` is the output's own visibility,
    /// independent of the whole-study toggle, so a host can persist and restore it as is.
    #[must_use]
    pub fn external_study_output_style(
        &self,
        study_id: u64,
        output_index: usize,
    ) -> Option<IndicatorOutputStyle> {
        let state = self.external_study_outputs.get(&(study_id, output_index))?;
        let series = self.series_entry(state.series_id)?;
        Some(IndicatorOutputStyle {
            visible: state.output_visible,
            ..indicator_output_style(series)
        })
    }

    /// Replace one output's color, width, line style, and visibility. The style survives later
    /// data pushes and whole-study visibility toggles. An invalid width, line style, or color is
    /// rejected before anything changes.
    pub fn set_external_study_output_style(
        &mut self,
        study_id: u64,
        output_index: usize,
        style: IndicatorOutputStyle,
    ) -> bool {
        let key = (study_id, output_index);
        let Some(state) = self.external_study_outputs.get(&key) else {
            return false;
        };
        let (series_id, study_visible) = (state.series_id, state.study_visible);
        if !output_style_is_valid(&style) || self.series_entry(series_id).is_none() {
            return false;
        }
        let output_visible = style.visible;
        if let Some(state) = self.external_study_outputs.get_mut(&key) {
            state.output_visible = output_visible;
        }
        self.write_output_style(series_id, style, output_visible && study_visible)
    }

    /// Drop the bookkeeping of outputs whose series were removed directly, so the slot no longer
    /// counts toward capacity and a later push for that output installs it again instead of
    /// failing against a dead series.
    pub(crate) fn forget_removed_external_study_outputs(&mut self, removed: &[SeriesId]) {
        let before = self.external_study_outputs.len();
        self.external_study_outputs
            .retain(|_, state| !removed.contains(&state.series_id));
        if self.external_study_outputs.len() != before {
            let outputs = &self.external_study_outputs;
            self.external_study_panes.retain(|&(study_id, _), _| {
                outputs.keys().any(|&(candidate, _)| candidate == study_id)
            });
        }
    }

    /// Restore the chart-owned default color and width of every output. Visibility survives,
    /// matching the reset contract of every other series.
    pub(crate) fn reset_external_study_styles_to_defaults(&mut self) {
        let outputs = self
            .external_study_outputs
            .iter()
            .map(|(&(_, output_index), state)| (output_index, state.series_id))
            .collect::<Vec<_>>();
        for (output_index, series_id) in outputs {
            if let Some(series) = self.series_entry_mut(series_id) {
                series.line_color = Some(default_output_color(output_index));
                series.line_width = Some(DEFAULT_EXTERNAL_STUDY_LINE_WIDTH);
            }
        }
    }

    pub fn remove_external_studies(&mut self, study_ids: &[u64]) -> bool {
        if study_ids.is_empty() {
            return false;
        }
        let keys = self
            .external_study_outputs
            .keys()
            .copied()
            .filter(|(study_id, _)| study_ids.contains(study_id))
            .collect::<Vec<_>>();
        let removed_scenes = study_ids.iter().fold(false, |acc, id| {
            acc | self.external_study_scenes.remove(id).is_some()
                | self.external_study_overlays.remove(id).is_some()
        });
        if keys.is_empty() {
            if removed_scenes {
                self.invalidate_frame_all();
            }
            return removed_scenes;
        }
        for key in keys {
            if let Some(state) = self.external_study_outputs.remove(&key) {
                if self.selected_series() == Some(state.series_id) {
                    self.set_selected_series(None);
                }
                let _ = self.remove_series(state.series_id);
            }
        }
        self.external_study_panes
            .retain(|(study_id, _), _| !study_ids.contains(study_id));
        if removed_scenes {
            self.invalidate_frame_all();
        }
        true
    }

    /// Applies one transactional batch of compact scene deltas for `study_id`.
    ///
    /// Study-owned scene objects are bounded at [`MAX_EXTERNAL_STUDY_SCENE_OBJECTS`] per study
    /// and never interact with user drawing undo/redo/clear operations.
    pub fn apply_external_study_scene_deltas(
        &mut self,
        study_id: u64,
        deltas: &[ExternalStudySceneDelta],
    ) -> Result<bool, ExternalStudyError> {
        if deltas.is_empty() {
            return Ok(false);
        }
        for delta in deltas {
            match delta {
                ExternalStudySceneDelta::Create { object, .. }
                | ExternalStudySceneDelta::Update { object, .. } => {
                    validate_scene_object(object)?;
                }
                ExternalStudySceneDelta::Delete { .. } => {}
            }
        }
        let mut next = self
            .external_study_scenes
            .get(&study_id)
            .cloned()
            .unwrap_or_default();
        let mut changed = false;
        for delta in deltas {
            match delta {
                ExternalStudySceneDelta::Create { object_id, object }
                | ExternalStudySceneDelta::Update { object_id, object } => {
                    if !next.contains_key(object_id)
                        && next.len() >= MAX_EXTERNAL_STUDY_SCENE_OBJECTS
                    {
                        return Err(ExternalStudyError::CapacityExceeded);
                    }
                    if next.get(object_id) != Some(object) {
                        next.insert(*object_id, object.clone());
                        changed = true;
                    }
                }
                ExternalStudySceneDelta::Delete { object_id } => {
                    changed |= next.remove(object_id).is_some();
                }
            }
        }
        if changed {
            if next.is_empty() {
                self.external_study_scenes.remove(&study_id);
            } else {
                self.external_study_scenes.insert(study_id, next);
            }
            self.invalidate_frame_all();
        }
        Ok(changed)
    }

    /// Returns all currently committed study-owned scene objects for `study_id`.
    #[must_use]
    pub fn external_study_scene_objects(
        &self,
        study_id: u64,
    ) -> Vec<(u64, &ExternalStudySceneObject)> {
        self.external_study_scenes
            .get(&study_id)
            .map(|scene| scene.iter().map(|(&id, obj)| (id, obj)).collect())
            .unwrap_or_default()
    }

    /// Clears all study-owned scene objects for `study_id`.
    pub fn clear_external_study_scene(&mut self, study_id: u64) -> bool {
        let removed = self.external_study_scenes.remove(&study_id).is_some();
        if removed {
            self.invalidate_frame_all();
        }
        removed
    }

    /// Sets or clears study-owned background tints, horizontal levels, and fill-between-series
    /// bands for `study_id`.
    pub fn set_external_study_overlay(
        &mut self,
        study_id: u64,
        background_colors: Vec<(i64, u32)>,
        levels: Vec<ExternalStudyLevel>,
        fills: Vec<ExternalStudyFill>,
    ) -> Result<bool, ExternalStudyError> {
        if levels.len() > MAX_EXTERNAL_STUDY_LEVELS || fills.len() > MAX_EXTERNAL_STUDY_FILLS {
            return Err(ExternalStudyError::CapacityExceeded);
        }
        for level in &levels {
            if !level.value.is_finite() || level.value.abs() > MAX_SAFE_VALUE {
                return Err(ExternalStudyError::InvalidValue);
            }
            if level
                .title
                .as_ref()
                .is_some_and(|title| title.len() > MAX_EXTERNAL_STUDY_LEGEND_LABEL_BYTES)
            {
                return Err(ExternalStudyError::MetadataTooLong);
            }
        }
        if background_colors.is_empty() && levels.is_empty() && fills.is_empty() {
            let removed = self.external_study_overlays.remove(&study_id).is_some();
            if removed {
                self.invalidate_frame_all();
            }
            return Ok(removed);
        }
        let next = ExternalStudyOverlayState {
            background_colors,
            levels,
            fills,
        };
        if self.external_study_overlays.get(&study_id) == Some(&next) {
            return Ok(false);
        }
        self.external_study_overlays.insert(study_id, next);
        self.invalidate_frame_all();
        Ok(true)
    }

    pub(crate) fn apply_indicator_chrome_to_external_studies(
        &mut self,
        options: IndicatorChromeOptions,
    ) -> bool {
        let ids = self
            .external_study_outputs
            .values()
            .map(|state| state.series_id)
            .collect::<Vec<_>>();
        let mut changed = false;
        for id in ids {
            if let Some(series) = self.series_entry_mut(id) {
                changed |= series.title_visible != options.name_labels_visible
                    || series.last_value_visible != options.value_labels_visible
                    || series.price_line_visible != options.price_lines_visible;
                series.title_visible = options.name_labels_visible;
                series.last_value_visible = options.value_labels_visible;
                series.price_line_visible = options.price_lines_visible;
            }
        }
        changed
    }
}

fn output_info(
    study_id: u64,
    output_index: usize,
    state: &ExternalStudyOutputState,
) -> ExternalStudyOutputInfo {
    ExternalStudyOutputInfo {
        study_id,
        output_index,
        series_id: state.series_id,
        generation: state.generation,
        settings_available: state.settings_available,
        legend_label: state.legend_label.clone(),
        input_requirements: state.input_requirements,
    }
}

fn validate_descriptor(
    descriptor: ExternalStudyOutputDescriptor<'_>,
) -> Result<(), ExternalStudyError> {
    if descriptor.title.len() > MAX_EXTERNAL_STUDY_TITLE_BYTES
        || descriptor
            .legend_label
            .is_some_and(|label| label.len() > MAX_EXTERNAL_STUDY_LEGEND_LABEL_BYTES)
    {
        return Err(ExternalStudyError::MetadataTooLong);
    }
    if descriptor.threshold_region.is_some_and(|region| {
        !region.lower.is_finite()
            || !region.upper.is_finite()
            || region.lower >= region.upper
            || !matches!(
                descriptor.plot,
                ExternalStudyPlotKind::Line
                    | ExternalStudyPlotKind::LineWithBreaks
                    | ExternalStudyPlotKind::StepLine
                    | ExternalStudyPlotKind::Area
            )
    }) || (descriptor.point_style == ExternalStudyPointStyle::MomentumHistogram
        && !matches!(
            descriptor.plot,
            ExternalStudyPlotKind::Histogram | ExternalStudyPlotKind::Columns
        ))
    {
        return Err(ExternalStudyError::InvalidPresentation);
    }
    Ok(())
}

fn prepare_columns(
    timestamps_unix_nanos: &[i64],
    values: &[Option<f64>],
) -> Result<PreparedColumns, ExternalStudyError> {
    if timestamps_unix_nanos.len() != values.len() {
        return Err(ExternalStudyError::LengthMismatch);
    }
    let mut times = Vec::with_capacity(timestamps_unix_nanos.len());
    let mut scalar = Vec::with_capacity(values.len());
    let mut previous_second = None;
    for (&timestamp, value) in timestamps_unix_nanos.iter().zip(values) {
        if timestamp.rem_euclid(NANOS_PER_SECOND) != 0 {
            return Err(ExternalStudyError::UnsupportedTimestampPrecision);
        }
        let second = timestamp.div_euclid(NANOS_PER_SECOND);
        let time = second as f64;
        if validate_timestamp(time).is_err() || time as i64 != second {
            return Err(ExternalStudyError::UnsupportedTimestampPrecision);
        }
        if previous_second.is_some_and(|previous| previous >= second) {
            return Err(ExternalStudyError::NonIncreasingTimestamp);
        }
        previous_second = Some(second);
        times.push(time);
        scalar.push(match value {
            None => f64::NAN,
            Some(value) if value.is_finite() && value.abs() <= MAX_SAFE_VALUE => *value,
            Some(_) => return Err(ExternalStudyError::InvalidValue),
        });
    }
    Ok(PreparedColumns { times, scalar })
}

/// The primary series' bar opens that external-study samples fold into, so a study can never add
/// a slot to the primary time axis. `end` closes the newest bar one median bar interval after its
/// open; with a single bar it stays open-ended.
struct PrimaryBuckets<'a> {
    opens: &'a [i64],
    end: Option<i64>,
}

impl PrimaryBuckets<'_> {
    /// The open of the primary bar containing `second` (`open <= second < next open`), or `None`
    /// outside the primary range.
    fn bucket(&self, second: i64) -> Option<i64> {
        let index = self.opens.partition_point(|&open| open <= second);
        if index == 0 || (index == self.opens.len() && self.end.is_some_and(|end| second >= end)) {
            return None;
        }
        Some(self.opens[index - 1])
    }

    /// The slot of `second`: its containing primary bar, or `second` itself when there are no
    /// primary bars yet.
    fn slot(buckets: Option<&Self>, second: i64) -> Option<i64> {
        match buckets {
            Some(buckets) => buckets.bucket(second),
            None => Some(second),
        }
    }
}

/// Fold scalar samples into the primary bars that contain them. The newest valued sample of a
/// bar wins, matching a value read at the bar's close; a bar whose samples are all whitespace
/// stays whitespace. Samples outside the primary range are dropped.
fn fold_scalar_columns(columns: &PreparedColumns, buckets: &PrimaryBuckets<'_>) -> PreparedColumns {
    let mut times: Vec<f64> = Vec::with_capacity(columns.times.len());
    let mut scalar: Vec<f64> = Vec::with_capacity(columns.scalar.len());
    let mut previous_slot = None;
    for (&time, &value) in columns.times.iter().zip(&columns.scalar) {
        let Some(slot) = buckets.bucket(time as i64) else {
            continue;
        };
        if previous_slot == Some(slot) {
            if !value.is_nan()
                && let Some(last) = scalar.last_mut()
            {
                *last = value;
            }
            continue;
        }
        previous_slot = Some(slot);
        times.push(slot as f64);
        scalar.push(value);
    }
    PreparedColumns { times, scalar }
}

fn set_series_data(
    engine: &mut ChartEngine,
    series_id: SeriesId,
    columns: &PreparedColumns,
) -> Result<(), ExternalStudyError> {
    engine
        .set_series_data(
            series_id,
            &columns.times,
            &columns.scalar,
            &columns.scalar,
            &columns.scalar,
            &columns.scalar,
        )
        .map(|_| ())
        .map_err(|_| ExternalStudyError::InstallationRejected)
}

fn validate_bar_timestamp(timestamp_unix_nanos: i64) -> Result<(i64, f64), ExternalStudyError> {
    if timestamp_unix_nanos.rem_euclid(NANOS_PER_SECOND) != 0 {
        return Err(ExternalStudyError::UnsupportedTimestampPrecision);
    }
    let second = timestamp_unix_nanos.div_euclid(NANOS_PER_SECOND);
    let time = second as f64;
    if validate_timestamp(time).is_err() || time as i64 != second {
        return Err(ExternalStudyError::UnsupportedTimestampPrecision);
    }
    Ok((second, time))
}

fn default_output_color(output_index: usize) -> String {
    DEFAULT_EXTERNAL_STUDY_COLORS[output_index % DEFAULT_EXTERNAL_STUDY_COLORS.len()].to_owned()
}

/// Descriptor-driven presentation refreshed on every push. Color and width are set once at
/// creation and then belong to the host's style, so they are deliberately not touched here.
fn apply_presentation(
    engine: &mut ChartEngine,
    series_id: SeriesId,
    descriptor: ExternalStudyOutputDescriptor<'_>,
) {
    if let Some(series) = engine.series_entry_mut(series_id) {
        series.title = descriptor.title.to_owned();
        series.line_type = if descriptor.plot == ExternalStudyPlotKind::StepLine {
            aeris_charts_render::draw_list::LineType::WithSteps
        } else {
            aeris_charts_render::draw_list::LineType::Simple
        };
        match descriptor.plot {
            ExternalStudyPlotKind::Circles => {
                series.line_visible = false;
                series.point_markers = true;
                series.point_marker_shape = crate::PointMarkerShape::Circle;
                series.line_break_mode = crate::LineBreakMode::Continuous;
            }
            ExternalStudyPlotKind::Cross => {
                series.line_visible = false;
                series.point_markers = true;
                series.point_marker_shape = crate::PointMarkerShape::Cross;
                series.line_break_mode = crate::LineBreakMode::Continuous;
            }
            ExternalStudyPlotKind::LineWithBreaks => {
                series.line_visible = true;
                series.point_markers = false;
                series.line_break_mode = crate::LineBreakMode::OnSegmentBreak;
            }
            ExternalStudyPlotKind::Line
            | ExternalStudyPlotKind::StepLine
            | ExternalStudyPlotKind::Area => {
                series.line_visible = true;
                series.point_markers = false;
                series.line_break_mode = crate::LineBreakMode::Continuous;
            }
            ExternalStudyPlotKind::Histogram | ExternalStudyPlotKind::Columns => {
                series.line_visible = true;
                series.point_markers = false;
            }
        }
    }
    let threshold = descriptor
        .threshold_region
        .map(|region| SeriesThresholdRegion {
            lower: region.lower,
            upper: region.upper,
        });
    let _ = engine.set_series_threshold_region(series_id, threshold);
    if descriptor.point_style == ExternalStudyPointStyle::MomentumHistogram {
        let _ = engine.apply_momentum_histogram_colors(series_id);
    }
}

fn apply_output_presentation_refinements(
    engine: &mut ChartEngine,
    series_id: SeriesId,
    presentation: ExternalStudyOutputPresentation,
) {
    let _ = engine.set_series_bar_offset(series_id, presentation.bar_offset);
    if let Some(series) = engine.series_entry_mut(series_id) {
        if let Some(style) = presentation.line_style {
            series.line_style = match style {
                ExternalStudyLineStyle::Solid => 0,
                ExternalStudyLineStyle::Dotted => 1,
                ExternalStudyLineStyle::Dashed => 2,
            };
        }
        if let Some(base) = presentation.histbase
            && base.is_finite()
        {
            series.base = base;
        }
        if let Some(prec) = presentation.precision {
            let clamped = prec.min(8);
            series.price_format.precision = u32::from(clamped);
            series.price_format.min_move = 10_f64.powi(-i32::from(clamped));
            series.price_format.formatter = None;
        }
        if let Some(price_line_visible) = presentation.price_line_visible {
            series.price_line_visible = price_line_visible;
        }
        if let Some(last_value_visible) = presentation.last_value_visible {
            series.last_value_visible = last_value_visible;
        }
    }
}

fn validate_scene_object(object: &ExternalStudySceneObject) -> Result<(), ExternalStudyError> {
    let finite_price = |value: f64| value.is_finite() && value.abs() <= MAX_SAFE_VALUE;
    let valid_x = |raw_x: i64, anchor: ExternalStudyHorizontalAnchor| match anchor {
        ExternalStudyHorizontalAnchor::Time => true,
        ExternalStudyHorizontalAnchor::LeftEdgePx | ExternalStudyHorizontalAnchor::RightEdgePx => {
            raw_x.saturating_abs() <= MAX_EXTERNAL_STUDY_EDGE_MILLIPX
        }
    };
    match object {
        ExternalStudySceneObject::Line(line) => {
            if !finite_price(line.y1)
                || !finite_price(line.y2)
                || !valid_x(line.x1_unix_nanos, line.x_anchor)
                || !valid_x(line.x2_unix_nanos, line.x_anchor)
            {
                return Err(ExternalStudyError::InvalidValue);
            }
        }
        ExternalStudySceneObject::LineFill(_) => {}
        ExternalStudySceneObject::Box(rect) => {
            if !finite_price(rect.top)
                || !finite_price(rect.bottom)
                || !valid_x(rect.left_unix_nanos, rect.x_anchor)
                || !valid_x(rect.right_unix_nanos, rect.x_anchor)
            {
                return Err(ExternalStudyError::InvalidValue);
            }
            if rect
                .text_padding
                .is_some_and(|pad| !pad.is_finite() || pad < 0.0)
            {
                return Err(ExternalStudyError::InvalidValue);
            }
            if rect
                .text
                .as_ref()
                .is_some_and(|text| text.len() > MAX_EXTERNAL_STUDY_TITLE_BYTES)
            {
                return Err(ExternalStudyError::MetadataTooLong);
            }
        }
        ExternalStudySceneObject::Polyline(poly) => {
            if poly.points.len() > MAX_EXTERNAL_STUDY_POLYLINE_POINTS {
                return Err(ExternalStudyError::CapacityExceeded);
            }
            if poly
                .points
                .iter()
                .any(|&(x, y)| !finite_price(y) || !valid_x(x, poly.x_anchor))
            {
                return Err(ExternalStudyError::InvalidValue);
            }
        }
        ExternalStudySceneObject::Circle(circle) => {
            if !finite_price(circle.y)
                || !valid_x(circle.x_unix_nanos, circle.x_anchor)
                || !circle.radius_px.is_finite()
                || circle.radius_px < 0.0
                || circle.radius_px > 256.0
                || !circle.dx_px.is_finite()
                || !circle.dy_px.is_finite()
                || !circle.start_angle_rad.is_finite()
                || !circle.sweep_angle_rad.is_finite()
            {
                return Err(ExternalStudyError::InvalidValue);
            }
            if circle
                .text
                .as_ref()
                .is_some_and(|text| text.len() > MAX_EXTERNAL_STUDY_TITLE_BYTES)
            {
                return Err(ExternalStudyError::MetadataTooLong);
            }
        }
        ExternalStudySceneObject::Label(label) => {
            if !finite_price(label.y) || !valid_x(label.x_unix_nanos, label.x_anchor) {
                return Err(ExternalStudyError::InvalidValue);
            }
            if label.text.len() > MAX_EXTERNAL_STUDY_TITLE_BYTES {
                return Err(ExternalStudyError::MetadataTooLong);
            }
        }
        ExternalStudySceneObject::Table(table) => {
            if table.cells.len() > MAX_EXTERNAL_STUDY_TABLE_CELLS {
                return Err(ExternalStudyError::CapacityExceeded);
            }
            if table
                .cells
                .iter()
                .any(|cell| cell.text.len() > MAX_EXTERNAL_STUDY_LEGEND_LABEL_BYTES)
            {
                return Err(ExternalStudyError::MetadataTooLong);
            }
        }
    }
    Ok(())
}

const fn series_kind(plot: ExternalStudyPlotKind) -> SeriesKind {
    match plot {
        ExternalStudyPlotKind::Line
        | ExternalStudyPlotKind::LineWithBreaks
        | ExternalStudyPlotKind::StepLine
        | ExternalStudyPlotKind::Circles
        | ExternalStudyPlotKind::Cross => SeriesKind::Line,
        ExternalStudyPlotKind::Histogram | ExternalStudyPlotKind::Columns => SeriesKind::Histogram,
        ExternalStudyPlotKind::Area => SeriesKind::Area,
    }
}

const fn scale_id(scale: ExternalStudyScaleTarget) -> &'static str {
    match scale {
        ExternalStudyScaleTarget::Primary => "right",
        ExternalStudyScaleTarget::Left => "left",
        ExternalStudyScaleTarget::Overlay => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Color;

    fn descriptor<'a>(
        title: &'a str,
        pane: ExternalStudyPaneTarget,
    ) -> ExternalStudyOutputDescriptor<'a> {
        ExternalStudyOutputDescriptor {
            title,
            legend_label: None,
            plot: ExternalStudyPlotKind::Line,
            pane,
            scale: ExternalStudyScaleTarget::Primary,
            settings_available: true,
            threshold_region: None,
            point_style: ExternalStudyPointStyle::Uniform,
            input_requirements: ExternalStudyInputRequirements::BARS
                .with(ExternalStudyInputStream::Trades),
        }
    }

    #[test]
    fn external_study_transaction_owns_validation_generation_and_groups() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        let times = [1_000_000_000, 2_000_000_000];
        let values = [Some(1.0), Some(2.0)];
        let pane = ExternalStudyPaneTarget::Dedicated { group: 3 };
        assert_eq!(
            chart.install_external_study_output(
                7,
                0,
                descriptor("Signal", pane),
                1,
                &times,
                &values
            ),
            Ok(true)
        );
        assert_eq!(
            chart.install_external_study_output(
                7,
                1,
                descriptor("Average", pane),
                1,
                &times,
                &values
            ),
            Ok(true)
        );
        let outputs = chart.external_study_outputs();
        assert_eq!(outputs.len(), 2);
        assert!(chart.has_external_studies());
        assert_eq!(
            outputs[0].input_requirements,
            descriptor("", pane).input_requirements
        );
        let first = chart.series_entry(outputs[0].series_id).unwrap();
        let second = chart.series_entry(outputs[1].series_id).unwrap();
        assert_ne!(first.pane_index, 0);
        assert_eq!(first.pane_index, second.pane_index);
        assert_eq!(
            chart.external_study_for_series(outputs[1].series_id),
            Some(7)
        );
        chart.set_selected_series(Some(outputs[1].series_id));
        assert_eq!(chart.selected_series(), Some(outputs[1].series_id));
        assert_eq!(
            chart.selected_series_members().collect::<Vec<_>>(),
            outputs
                .iter()
                .map(|output| output.series_id)
                .collect::<Vec<_>>()
        );

        assert_eq!(
            chart.install_external_study_output(
                7,
                0,
                descriptor("Signal", pane),
                1,
                &times,
                &[Some(9.0), Some(9.0)]
            ),
            Ok(false),
            "a duplicate generation must not replace current data"
        );
        assert!(chart.set_external_study_visible(7, false));
        assert_eq!(chart.external_study_visible(7), Some(false));
        assert!(chart.remove_external_studies(&[7]));
        assert!(chart.external_study_outputs().is_empty());
        assert!(!chart.has_external_studies());
        assert_eq!(chart.external_study_for_series(outputs[0].series_id), None);
    }

    fn install_five_outputs(chart: &mut ChartEngine, study_id: u64, generation: u64) {
        for output_index in 0..5 {
            assert_eq!(
                chart.install_external_study_output(
                    study_id,
                    output_index,
                    descriptor("Five outputs", ExternalStudyPaneTarget::Price),
                    generation,
                    &[1_000_000_000, 2_000_000_000],
                    &[Some(1.0), Some(2.0)],
                ),
                Ok(true)
            );
        }
    }

    fn painted(chart: &ChartEngine, study_id: u64, output_index: usize) -> bool {
        let info = chart
            .external_study_output_info(study_id, output_index)
            .unwrap();
        chart.series_entry(info.series_id).unwrap().visible
    }

    #[test]
    fn external_study_output_style_survives_pushes_and_study_toggles() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        install_five_outputs(&mut chart, 9, 1);
        let defaults = chart.external_study_output_style(9, 2).unwrap();
        assert_eq!(
            defaults.line_color.as_deref(),
            Some(DEFAULT_EXTERNAL_STUDY_COLORS[2])
        );
        assert_eq!(defaults.line_width, Some(DEFAULT_EXTERNAL_STUDY_LINE_WIDTH));
        assert!(defaults.visible);

        let styled = IndicatorOutputStyle {
            line_color: Some("#ff00ff".to_owned()),
            line_width: Some(3.0),
            line_style: 2,
            ..defaults.clone()
        };
        assert!(chart.set_external_study_output_style(9, 2, styled.clone()));
        let hidden = IndicatorOutputStyle {
            visible: false,
            ..chart.external_study_output_style(9, 4).unwrap()
        };
        assert!(chart.set_external_study_output_style(9, 4, hidden));
        assert!(
            !chart.set_external_study_output_style(
                9,
                1,
                IndicatorOutputStyle {
                    line_width: Some(0.0),
                    ..defaults.clone()
                }
            ),
            "an invalid width is rejected"
        );
        assert!(!chart.set_external_study_output_style(9, 5, defaults.clone()));

        install_five_outputs(&mut chart, 9, 2);
        assert_eq!(
            chart.external_study_output_style(9, 2),
            Some(styled),
            "a data push keeps the host style"
        );
        assert!(!painted(&chart, 9, 4), "a hidden ribbon line stays hidden");
        assert!(painted(&chart, 9, 3));

        assert!(chart.set_external_study_visible(9, false));
        assert_eq!(chart.external_study_visible(9), Some(false));
        assert!((0..5).all(|index| !painted(&chart, 9, index)));
        assert!(chart.set_external_study_visible(9, true));
        assert!(
            !painted(&chart, 9, 4),
            "showing the study does not bring back a hidden line"
        );
        assert!((0..4).all(|index| painted(&chart, 9, index)));
        assert!(!chart.external_study_output_style(9, 4).unwrap().visible);
    }

    #[test]
    fn external_study_outputs_join_hidden_studies_and_reset_restores_defaults() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        let times = [1_000_000_000];
        let values = [Some(1.0)];
        let line = descriptor("Study", ExternalStudyPaneTarget::Price);
        assert_eq!(
            chart.install_external_study_output(4, 0, line, 1, &times, &values),
            Ok(true)
        );
        assert!(chart.set_external_study_visible(4, false));
        assert_eq!(
            chart.install_external_study_output(4, 1, line, 1, &times, &values),
            Ok(true)
        );
        assert!(
            !painted(&chart, 4, 1),
            "a late output joins its study hidden"
        );

        let style = IndicatorOutputStyle {
            line_color: Some("#123456".to_owned()),
            line_width: Some(1.0),
            visible: false,
            ..chart.external_study_output_style(4, 0).unwrap()
        };
        assert!(chart.set_external_study_output_style(4, 0, style));
        chart.reset_style_to_defaults();
        let reset = chart.external_study_output_style(4, 0).unwrap();
        assert_eq!(
            reset.line_color.as_deref(),
            Some(DEFAULT_EXTERNAL_STUDY_COLORS[0])
        );
        assert_eq!(reset.line_width, Some(DEFAULT_EXTERNAL_STUDY_LINE_WIDTH));
        assert!(!reset.visible, "a style reset keeps visibility");
    }

    #[test]
    fn removing_one_external_output_series_releases_its_slot() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        install_five_outputs(&mut chart, 11, 1);
        let removed = chart.external_study_output_info(11, 3).unwrap().series_id;
        assert!(chart.remove_series(removed));
        assert_eq!(chart.external_study_output_info(11, 3), None);
        assert_eq!(chart.external_study_outputs().len(), 4);
        assert_eq!(
            chart.install_external_study_output(
                11,
                2,
                descriptor("Five outputs", ExternalStudyPaneTarget::Price),
                2,
                &[1_000_000_000],
                &[Some(5.0)],
            ),
            Ok(true),
            "the remaining outputs keep updating"
        );
        assert_eq!(
            chart.install_external_study_output(
                11,
                3,
                descriptor("Five outputs", ExternalStudyPaneTarget::Price),
                2,
                &[1_000_000_000],
                &[Some(5.0)],
            ),
            Ok(true),
            "a later push installs the removed output again instead of failing"
        );
        assert_ne!(
            chart.external_study_output_info(11, 3).unwrap().series_id,
            removed
        );
    }

    #[test]
    fn invalid_external_study_input_is_atomic_and_chrome_is_retained() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        let chrome = IndicatorChromeOptions {
            name_labels_visible: false,
            value_labels_visible: false,
            price_lines_visible: false,
        };
        assert!(chart.set_indicator_chrome_options(chrome));
        assert_eq!(
            chart.install_external_study_output(
                8,
                0,
                descriptor("Bad", ExternalStudyPaneTarget::Price),
                1,
                &[1_000_000_001],
                &[Some(1.0)],
            ),
            Err(ExternalStudyError::UnsupportedTimestampPrecision)
        );
        assert!(chart.external_study_outputs().is_empty());

        assert_eq!(
            chart.install_external_study_output(
                8,
                0,
                descriptor("Good", ExternalStudyPaneTarget::Price),
                2,
                &[1_000_000_000],
                &[Some(1.0)],
            ),
            Ok(true)
        );
        let output = chart.external_study_outputs().pop().unwrap();
        let series = chart.series_entry(output.series_id).unwrap();
        assert!(!series.title_visible);
        assert!(!series.last_value_visible);
        assert!(!series.price_line_visible);
    }

    #[test]
    fn step_line_and_study_owned_scene_deltas_enforce_bounds_and_cleanup() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        let bars = [1.0, 2.0, 3.0];
        chart
            .set_series_data(0, &bars, &bars, &bars, &bars, &bars)
            .unwrap();
        chart.fit_content();

        let mut step_desc = descriptor("HTF Step", ExternalStudyPaneTarget::Price);
        step_desc.plot = ExternalStudyPlotKind::StepLine;
        assert_eq!(
            chart.install_external_study_output(
                42,
                0,
                step_desc,
                1,
                &[1_000_000_000, 2_000_000_000, 3_000_000_000],
                &[Some(1.0), Some(1.0), Some(2.0)],
            ),
            Ok(true)
        );
        let info = chart.external_study_output_info(42, 0).expect("installed");
        assert_eq!(
            chart.series_entry(info.series_id).map(|s| s.line_type),
            Some(aeris_charts_render::draw_list::LineType::WithSteps)
        );

        let line = ExternalStudySceneObject::Line(ExternalStudySceneLine {
            x1_unix_nanos: 1_000_000_000,
            y1: 1.0,
            x2_unix_nanos: 3_000_000_000,
            y2: 2.0,
            color_rgba: 0x335C_FFFF,
            width: 2,
            style: ExternalStudyLineStyle::Solid,
            extend_left: false,
            extend_right: true,
            x_anchor: ExternalStudyHorizontalAnchor::Time,
        });
        assert_eq!(
            chart.apply_external_study_scene_deltas(
                42,
                &[ExternalStudySceneDelta::Create {
                    object_id: 1,
                    object: line.clone(),
                }]
            ),
            Ok(true)
        );
        assert_eq!(chart.external_study_scene_objects(42), vec![(1, &line)]);
        assert!(chart.drawings().is_empty());

        let invalid = ExternalStudySceneObject::Label(ExternalStudySceneLabel {
            x_unix_nanos: 2_000_000_000,
            y: f64::NAN,
            text: "bad".to_string(),
            text_color_rgba: 0xFFFF_FFFF,
            background_color_rgba: None,
            placement: ExternalStudyLabelPlacement::Above,
            ..ExternalStudySceneLabel::default()
        });
        assert_eq!(
            chart.apply_external_study_scene_deltas(
                42,
                &[ExternalStudySceneDelta::Create {
                    object_id: 2,
                    object: invalid,
                }]
            ),
            Err(ExternalStudyError::InvalidValue)
        );
        assert_eq!(chart.external_study_scene_objects(42).len(), 1);

        let table = ExternalStudySceneObject::Table(ExternalStudySceneTable {
            position: ExternalStudyTablePosition::BottomRight,
            rows: 1,
            cols: 2,
            border_color_rgba: Some(0x3341_55FF),
            background_color_rgba: Some(0x0F17_2AE0),
            border_width: 1,
            cells: vec![
                ExternalStudySceneTableCell {
                    row: 0,
                    col: 0,
                    text: "HTF".to_string(),
                    text_color_rgba: Some(0xE2E8_F0FF),
                    background_color_rgba: None,
                    ..ExternalStudySceneTableCell::default()
                },
                ExternalStudySceneTableCell {
                    row: 0,
                    col: 1,
                    text: "BULL".to_string(),
                    text_color_rgba: Some(0x22C5_5EFF),
                    background_color_rgba: None,
                    ..ExternalStudySceneTableCell::default()
                },
            ],
        });
        assert_eq!(
            chart.apply_external_study_scene_deltas(
                42,
                &[ExternalStudySceneDelta::Create {
                    object_id: 3,
                    object: table,
                }]
            ),
            Ok(true)
        );
        let frame_with_scene = chart.build_frame();
        let has_table_text = frame_with_scene.panes[0].main.iter().any(|prim| {
            matches!(
                prim,
                aeris_charts_render::draw_list::Prim::Text { text, .. } if text == "BULL"
            )
        });
        assert!(has_table_text, "study scene table must emit Text prims");

        assert_eq!(
            chart.set_external_study_overlay(
                42,
                vec![(2_000_000_000, 0x22C5_5E30)],
                vec![ExternalStudyLevel {
                    value: 1.5,
                    color_rgba: 0xF59E_0BFF,
                    style: ExternalStudyLineStyle::Dashed,
                    title: Some("Mid".to_string()),
                }],
                Vec::new(),
            ),
            Ok(true)
        );
        chart.set_price_scale_visible_range_for(0, crate::PriceScaleTarget::Right, 0.5, 3.5);
        let frame_with_overlay = chart.build_frame();
        assert!(
            frame_with_overlay.panes[0]
                .main
                .iter()
                .any(|prim| matches!(prim, aeris_charts_render::draw_list::Prim::HLine { .. })),
            "study level must emit HLine prim"
        );
        assert!(frame_with_overlay.panes[0].main.iter().any(|prim| {
            matches!(
                prim,
                aeris_charts_render::draw_list::Prim::Text { text, .. } if text == "Mid"
            )
        }));

        assert!(chart.remove_external_studies(&[42]));
        assert!(chart.external_study_scene_objects(42).is_empty());
        let frame_after_remove = chart.build_frame();
        let still_has_table_text = frame_after_remove.panes[0].main.iter().any(|prim| {
            matches!(
                prim,
                aeris_charts_render::draw_list::Prim::Text { text, .. } if text == "BULL"
            )
        });
        assert!(
            !still_has_table_text,
            "removing study must clear emitted scene prims"
        );
    }

    #[test]
    fn dedicated_subpane_scenes_plot_modes_linefill_gradients_and_candles_render_isolated() {
        use aeris_charts_render::draw_list::Prim;

        let mut chart = ChartEngine::new(900.0, 600.0, 1.0);
        let bars = [1.0, 2.0, 3.0, 4.0];
        let prices = [100.0, 102.0, 101.0, 104.0];
        chart
            .set_series_data(0, &bars, &prices, &prices, &prices, &prices)
            .unwrap();
        chart.fit_content();

        let times = [1_000_000_000, 2_000_000_000, 3_000_000_000, 4_000_000_000];
        let sub_pane = ExternalStudyPaneTarget::Dedicated { group: 0 };

        // Install two sub-pane outputs (Circles + Cross) and verify discrete markers without lines.
        let mut circles_desc = descriptor("Sub Upper", sub_pane);
        circles_desc.plot = ExternalStudyPlotKind::Circles;
        assert_eq!(
            chart.install_external_study_output(
                77,
                0,
                circles_desc,
                1,
                &times,
                &[Some(70.0), Some(72.0), Some(75.0), Some(78.0)],
            ),
            Ok(true)
        );
        let mut cross_desc = descriptor("Sub Lower", sub_pane);
        cross_desc.plot = ExternalStudyPlotKind::Cross;
        assert_eq!(
            chart.install_external_study_output(
                77,
                1,
                cross_desc,
                1,
                &times,
                &[Some(30.0), Some(32.0), Some(28.0), Some(25.0)],
            ),
            Ok(true)
        );
        assert!(chart.set_external_study_output_presentation(
            77,
            0,
            ExternalStudyOutputPresentation {
                line_style: Some(ExternalStudyLineStyle::Dashed),
                bar_offset: 2,
                histbase: None,
                precision: Some(4),
                price_line_visible: Some(false),
                last_value_visible: Some(true),
            },
        ));
        let s0 = chart.external_study_output_info(77, 0).unwrap().series_id;
        let s1 = chart.external_study_output_info(77, 1).unwrap().series_id;
        let e0 = chart.series_entry(s0).unwrap();
        let e1 = chart.series_entry(s1).unwrap();
        assert_eq!(e0.pane_index, 1);
        assert!(!e0.line_visible && e0.point_markers);
        assert_eq!(e0.point_marker_shape, crate::PointMarkerShape::Circle);
        assert_eq!(e0.bar_offset, 2);
        assert_eq!(e0.price_format.precision, 4);
        assert!(!e1.line_visible && e1.point_markers);
        assert_eq!(e1.point_marker_shape, crate::PointMarkerShape::Cross);

        // Sub-pane overlay: gradient fill + hline + bg tint must land in pane 1, NOT pane 0.
        assert_eq!(
            chart.set_external_study_overlay(
                77,
                vec![(2_000_000_000, 0x22C5_5E30)],
                vec![ExternalStudyLevel {
                    value: 50.0,
                    color_rgba: 0x94A3_B8FF,
                    style: ExternalStudyLineStyle::Dotted,
                    title: Some("SubMid".to_string()),
                }],
                vec![ExternalStudyFill {
                    first_output_index: 0,
                    second_output_index: 1,
                    color_rgba: 0x38BD_F866,
                    bottom_color_rgba: Some(0x38BD_F808),
                    per_bar_colors: Vec::new(),
                }],
            ),
            Ok(true)
        );

        // Sub-pane scene: two lines + LineFill + extended labeled Box + vector CalloutUp + 2-col Table.
        assert_eq!(
            chart.apply_external_study_scene_deltas(
                77,
                &[
                    ExternalStudySceneDelta::Create {
                        object_id: 10,
                        object: ExternalStudySceneObject::Line(ExternalStudySceneLine {
                            x1_unix_nanos: 1_000_000_000,
                            y1: 65.0,
                            x2_unix_nanos: 4_000_000_000,
                            y2: 75.0,
                            color_rgba: 0x38BD_F8FF,
                            width: 2,
                            style: ExternalStudyLineStyle::Solid,
                            extend_left: false,
                            extend_right: false,
                            x_anchor: ExternalStudyHorizontalAnchor::Time,
                        }),
                    },
                    ExternalStudySceneDelta::Create {
                        object_id: 11,
                        object: ExternalStudySceneObject::Line(ExternalStudySceneLine {
                            x1_unix_nanos: 1_000_000_000,
                            y1: 35.0,
                            x2_unix_nanos: 4_000_000_000,
                            y2: 25.0,
                            color_rgba: 0xFB71_85FF,
                            width: 2,
                            style: ExternalStudyLineStyle::Dashed,
                            extend_left: false,
                            extend_right: false,
                            x_anchor: ExternalStudyHorizontalAnchor::Time,
                        }),
                    },
                    ExternalStudySceneDelta::Create {
                        object_id: 12,
                        object: ExternalStudySceneObject::LineFill(ExternalStudySceneLineFill {
                            first_object_id: 10,
                            second_object_id: 11,
                            color_rgba: 0x38BD_F833,
                        }),
                    },
                    ExternalStudySceneDelta::Create {
                        object_id: 13,
                        object: ExternalStudySceneObject::Box(ExternalStudySceneBox {
                            left_unix_nanos: 2_000_000_000,
                            top: 60.0,
                            right_unix_nanos: 3_000_000_000,
                            bottom: 40.0,
                            border_color_rgba: Some(0xFACC_15FF),
                            fill_color_rgba: Some(0xFACC_1522),
                            border_width: 1,
                            border_style: ExternalStudyLineStyle::Dashed,
                            extend_left: false,
                            extend_right: true,
                            text: Some("OB Zone".to_string()),
                            text_color_rgba: Some(0xFEF0_8AFF),
                            text_halign: ExternalStudyTextAlign::Right,
                            text_valign: ExternalStudyTextVAlign::Middle,
                            text_size: ExternalStudyTextSize::Small,
                            x_anchor: ExternalStudyHorizontalAnchor::Time,
                            ..ExternalStudySceneBox::default()
                        }),
                    },
                    ExternalStudySceneDelta::Create {
                        object_id: 14,
                        object: ExternalStudySceneObject::Label(ExternalStudySceneLabel {
                            x_unix_nanos: 3_000_000_000,
                            y: 30.0,
                            text: "Div".to_string(),
                            text_color_rgba: 0xFFFF_FFFF,
                            background_color_rgba: Some(0x10B9_81FF),
                            placement: ExternalStudyLabelPlacement::Below,
                            shape: ExternalStudyLabelShape::CalloutUp,
                            size: ExternalStudyTextSize::Normal,
                            x_anchor: ExternalStudyHorizontalAnchor::Time,
                        }),
                    },
                    ExternalStudySceneDelta::Create {
                        object_id: 15,
                        object: ExternalStudySceneObject::Table(ExternalStudySceneTable {
                            position: ExternalStudyTablePosition::TopRight,
                            rows: 2,
                            cols: 2,
                            border_color_rgba: Some(0x4755_69FF),
                            background_color_rgba: Some(0x0F17_2AE8),
                            border_width: 1,
                            cells: vec![
                                ExternalStudySceneTableCell {
                                    row: 0,
                                    col: 0,
                                    text: "OSC SUMMARY".to_string(),
                                    text_color_rgba: Some(0xF8FA_FCFF),
                                    background_color_rgba: Some(0x1E29_3BFF),
                                    align: Some(ExternalStudyTextAlign::Center),
                                    text_size: ExternalStudyTextSize::Small,
                                    bold: true,
                                    colspan: 2,
                                    rowspan: 1,
                                },
                                ExternalStudySceneTableCell {
                                    row: 1,
                                    col: 0,
                                    text: "RSI".to_string(),
                                    text_color_rgba: Some(0x94A3_B8FF),
                                    background_color_rgba: None,
                                    align: Some(ExternalStudyTextAlign::Left),
                                    text_size: ExternalStudyTextSize::Small,
                                    bold: false,
                                    colspan: 1,
                                    rowspan: 1,
                                },
                                ExternalStudySceneTableCell {
                                    row: 1,
                                    col: 1,
                                    text: "78.00".to_string(),
                                    text_color_rgba: Some(0x22C5_5EFF),
                                    background_color_rgba: None,
                                    align: Some(ExternalStudyTextAlign::Right),
                                    text_size: ExternalStudyTextSize::Small,
                                    bold: true,
                                    colspan: 1,
                                    rowspan: 1,
                                },
                            ],
                        }),
                    },
                ],
            ),
            Ok(true)
        );

        let mut frame = crate::ChartFrame::default();
        chart.prepare_financial_frame_with_measure(
            crate::host_layout::FinancialFrameRequest {
                width: 900.0,
                height: 600.0,
                dpr: 1.0,
                force_layout: true,
                allow_axis_shrink: true,
                force_frame: true,
                force_axis: true,
                layout_only: false,
                fit_content: true,
                frame: &mut frame,
                axis_frame: None,
                axis_primitives: None,
            },
            |text, _| text.len() as f64 * 6.5,
            |text, _| text.len() as f64 * 6.5,
        );
        assert_eq!(frame.panes.len(), 2);

        // Verify pane 0 did NOT receive sub-pane study scene texts/levels.
        assert!(
            !frame.panes[0]
                .main
                .iter()
                .any(|p| matches!(p, Prim::Text { text, .. } if text == "SubMid" || text == "OSC SUMMARY" || text == "OB Zone")),
            "sub-pane study scene and levels must never leak onto main price pane"
        );
        // Verify pane 1 received gradient fill, MeshFill (LineFill), Triangle (CalloutUp tip), box label, and merged bold table!
        let sub_prims = &frame.panes[1].main;
        assert!(
            sub_prims
                .iter()
                .any(|p| matches!(p, Prim::BandGradientFill { .. })),
            "gradient fill must emit BandGradientFill in owning sub-pane"
        );
        assert!(
            sub_prims.iter().any(|p| matches!(p, Prim::MeshFill { .. })),
            "LineFill must emit MeshFill in owning sub-pane"
        );
        assert!(
            sub_prims.iter().any(|p| matches!(p, Prim::Triangle { .. })),
            "CalloutUp must emit vector pointer Triangle"
        );
        assert!(
            sub_prims.iter().any(
                |p| matches!(p, Prim::Text { text, weight: 700, .. } if text == "OSC SUMMARY")
            ),
            "table header must emit bold merged Text in owning sub-pane"
        );
        assert!(
            sub_prims
                .iter()
                .any(|p| matches!(p, Prim::Text { text, .. } if text == "OB Zone")),
            "box text must emit in owning sub-pane"
        );

        // Custom OHLC candles study (`plotcandle`).
        assert_eq!(
            chart.set_external_study_candles(
                88,
                0,
                "Smoothed HA",
                ExternalStudyPaneTarget::Price,
                ExternalStudyScaleTarget::Primary,
                false,
                1,
                &[
                    ExternalStudyCandleBar {
                        timestamp_unix_nanos: 1_000_000_000,
                        open: 100.0,
                        high: 103.0,
                        low: 99.5,
                        close: 102.5,
                        body_color_rgba: Some(0x22C5_5EFF),
                        wick_color_rgba: Some(0x22C5_5EFF),
                        border_color_rgba: Some(0x16A3_4AFF),
                    },
                    ExternalStudyCandleBar {
                        timestamp_unix_nanos: 2_000_000_000,
                        open: 102.5,
                        high: 104.0,
                        low: 101.0,
                        close: 101.5,
                        body_color_rgba: Some(0xEF44_44FF),
                        wick_color_rgba: Some(0xEF44_44FF),
                        border_color_rgba: Some(0xDC26_26FF),
                    },
                ],
            ),
            Ok(true)
        );
        let candle_series = chart.external_study_output_info(88, 0).unwrap().series_id;
        assert_eq!(
            chart.series_entry(candle_series).unwrap().kind,
            SeriesKind::Candlestick
        );
    }

    #[test]
    fn viewport_edge_anchored_study_scene_objects_clamp_to_left_and_right_edges() {
        use aeris_charts_render::draw_list::Prim;

        let px = |v: f64| (v * EXTERNAL_STUDY_EDGE_PX_SCALE).round() as i64;
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        let bars = [1.0, 2.0, 3.0, 4.0];
        let prices = [100.0, 110.0, 120.0, 130.0];
        chart
            .set_series_data(0, &bars, &prices, &prices, &prices, &prices)
            .unwrap();
        chart.fit_content();
        chart.set_price_scale_visible_range_for(0, crate::PriceScaleTarget::Right, 95.0, 135.0);

        // Out-of-bounds edge coordinate must be rejected cleanly.
        assert_eq!(
            chart.apply_external_study_scene_deltas(
                99,
                &[ExternalStudySceneDelta::Create {
                    object_id: 1,
                    object: ExternalStudySceneObject::Box(ExternalStudySceneBox {
                        left_unix_nanos: 0,
                        top: 120.0,
                        right_unix_nanos: MAX_EXTERNAL_STUDY_EDGE_MILLIPX + 1,
                        bottom: 110.0,
                        x_anchor: ExternalStudyHorizontalAnchor::RightEdgePx,
                        ..ExternalStudySceneBox::default()
                    }),
                }],
            ),
            Err(ExternalStudyError::InvalidValue)
        );

        assert_eq!(
            chart.apply_external_study_scene_deltas(
                99,
                &[
                    // Right-edge clamped box: flush on right price axis, 60px wide.
                    ExternalStudySceneDelta::Create {
                        object_id: 1,
                        object: ExternalStudySceneObject::Box(ExternalStudySceneBox {
                            left_unix_nanos: px(0.0),
                            top: 120.0,
                            right_unix_nanos: px(60.0),
                            bottom: 110.0,
                            fill_color_rgba: Some(0x00E5_FFFF),
                            x_anchor: ExternalStudyHorizontalAnchor::RightEdgePx,
                            ..ExternalStudySceneBox::default()
                        }),
                    },
                    // Left-edge clamped box: flush on left edge, 45px wide.
                    ExternalStudySceneDelta::Create {
                        object_id: 2,
                        object: ExternalStudySceneObject::Box(ExternalStudySceneBox {
                            left_unix_nanos: px(0.0),
                            top: 125.0,
                            right_unix_nanos: px(45.0),
                            bottom: 115.0,
                            fill_color_rgba: Some(0xA855_F7FF),
                            x_anchor: ExternalStudyHorizontalAnchor::LeftEdgePx,
                            ..ExternalStudySceneBox::default()
                        }),
                    },
                    // Right-edge polyline outline (like a stepped volume profile contour).
                    ExternalStudySceneDelta::Create {
                        object_id: 3,
                        object: ExternalStudySceneObject::Polyline(ExternalStudyScenePolyline {
                            points: vec![(px(120.0), 105.0), (px(120.0), 115.0), (px(40.0), 115.0)],
                            closed: false,
                            line_color_rgba: 0xFFFF_FFFF,
                            fill_color_rgba: None,
                            width: 2,
                            style: ExternalStudyLineStyle::Solid,
                            x_anchor: ExternalStudyHorizontalAnchor::RightEdgePx,
                        }),
                    },
                    // Right-edge POC horizontal line extending left across the entire pane.
                    ExternalStudySceneDelta::Create {
                        object_id: 4,
                        object: ExternalStudySceneObject::Line(ExternalStudySceneLine {
                            x1_unix_nanos: px(0.0),
                            y1: 112.0,
                            x2_unix_nanos: px(80.0),
                            y2: 112.0,
                            color_rgba: 0xFACC_15FF,
                            width: 2,
                            style: ExternalStudyLineStyle::Solid,
                            extend_left: true,
                            extend_right: false,
                            x_anchor: ExternalStudyHorizontalAnchor::RightEdgePx,
                        }),
                    },
                    // Right-edge text-only label aligned left of anchor (so it stays inside pane).
                    ExternalStudySceneDelta::Create {
                        object_id: 5,
                        object: ExternalStudySceneObject::Label(ExternalStudySceneLabel {
                            x_unix_nanos: px(8.0),
                            y: 112.0,
                            text: "POC".to_string(),
                            text_color_rgba: 0xFACC_15FF,
                            background_color_rgba: None,
                            placement: ExternalStudyLabelPlacement::Left,
                            shape: ExternalStudyLabelShape::TextOnly,
                            size: ExternalStudyTextSize::Small,
                            x_anchor: ExternalStudyHorizontalAnchor::RightEdgePx,
                        }),
                    },
                ],
            ),
            Ok(true)
        );

        let pane_w = 800;
        let frame = chart.build_frame();
        let main = &frame.panes[0].main;
        let cyan = Color::rgba(0x00, 0xE5, 0xFF, 0xFF);
        let purple = Color::rgba(0xA8, 0x55, 0xF7, 0xFF);
        let yellow = Color::rgba(0xFA, 0xCC, 0x15, 0xFF);

        // Right-edge box: x = 740, w = 60 (flush at 800).
        let right_box = main
            .iter()
            .find_map(|p| match p {
                Prim::Rect { rect, color } if *color == cyan => Some(*rect),
                _ => None,
            })
            .expect("right-edge box prim");
        assert_eq!(right_box.x, pane_w - 60);
        assert_eq!(right_box.w, 60);

        // Left-edge box: x = 0, w = 45 (flush at 0).
        let left_box = main
            .iter()
            .find_map(|p| match p {
                Prim::Rect { rect, color } if *color == purple => Some(*rect),
                _ => None,
            })
            .expect("left-edge box prim");
        assert_eq!(left_box.x, 0);
        assert_eq!(left_box.w, 45);

        // Right-edge polyline vertices sit at 800 - 120 = 680 and 800 - 40 = 760.
        let poly_prim = main
            .iter()
            .find_map(|p| match p {
                Prim::Polyline {
                    first_point,
                    point_count,
                    color,
                    ..
                } if *color == Color::rgba(0xFF, 0xFF, 0xFF, 0xFF) && *point_count == 3 => {
                    Some(*first_point as usize)
                }
                _ => None,
            })
            .expect("right-edge polyline prim");
        assert!((frame.panes[0].points[poly_prim][0] - 680.0).abs() < 0.5);
        assert!((frame.panes[0].points[poly_prim + 2][0] - 760.0).abs() < 0.5);

        // Extended right-edge POC line runs from 0..=800.
        let poc_line = main
            .iter()
            .find_map(|p| match p {
                Prim::HLine { x0, x1, color, .. } if *color == yellow => Some((*x0, *x1)),
                _ => None,
            })
            .expect("right-edge extended POC HLine");
        assert_eq!(poc_line, (0, pane_w));

        // Right-edge label is positioned inward from right edge with Right text align.
        let label_x = main
            .iter()
            .find_map(|p| match p {
                Prim::Text { x, text, align, .. } if text == "POC" => Some((*x, *align)),
                _ => None,
            })
            .expect("right-edge POC label");
        assert!(label_x.0 < pane_w as f32 && label_x.0 > (pane_w - 20) as f32);
        assert_eq!(label_x.1, aeris_charts_render::draw_list::TextAlign::Right);

        // Scrolling horizontally must NOT move edge-anchored objects.
        chart.scroll_to_position(-5.0);
        let frame_scrolled = chart.build_frame();
        let right_box_scrolled = frame_scrolled.panes[0]
            .main
            .iter()
            .find_map(|p| match p {
                Prim::Rect { rect, color } if *color == cyan => Some(*rect),
                _ => None,
            })
            .expect("right-edge box after scroll");
        assert_eq!(right_box_scrolled.x, pane_w - 60);
        assert_eq!(right_box_scrolled.w, 60);

        // Resizing through the financial layout path keeps right-edge box flush against
        // the right price axis (new pane width) and left-edge box flush at x = 0.
        let mut frame_resized = crate::ChartFrame::default();
        chart.prepare_financial_frame_with_measure(
            crate::host_layout::FinancialFrameRequest {
                width: 1024.0,
                height: 500.0,
                dpr: 1.0,
                force_layout: true,
                allow_axis_shrink: true,
                force_frame: true,
                force_axis: true,
                layout_only: false,
                fit_content: false,
                frame: &mut frame_resized,
                axis_frame: None,
                axis_primitives: None,
            },
            |text, _| text.len() as f64 * 6.5,
            |text, _| text.len() as f64 * 6.5,
        );
        let new_pane_w = chart.pane_w.round() as i32;
        assert!(new_pane_w > 850 && new_pane_w < 1024);
        let right_box_resized = frame_resized.panes[0]
            .main
            .iter()
            .find_map(|p| match p {
                Prim::Rect { rect, color } if *color == cyan => Some(*rect),
                _ => None,
            })
            .expect("right-edge box after resize");
        assert_eq!(right_box_resized.x, new_pane_w - 60);
        assert_eq!(right_box_resized.w, 60);
        let left_box_resized = frame_resized.panes[0]
            .main
            .iter()
            .find_map(|p| match p {
                Prim::Rect { rect, color } if *color == purple => Some(*rect),
                _ => None,
            })
            .expect("left-edge box after resize");
        assert_eq!(left_box_resized.x, 0);
        assert_eq!(left_box_resized.w, 45);
    }

    #[test]
    fn box_text_overflow_clip_hide_and_auto_contrast_work() {
        use aeris_charts_render::draw_list::Prim;

        let mut chart = ChartEngine::new(800.0, 400.0, 1.0);
        let bars: Vec<f64> = (1..=20).map(|i| (i * 60) as f64).collect();
        let prices: Vec<f64> = (0..20).map(|i| 100.0 + i as f64).collect();
        chart
            .set_series_data(0, &bars, &prices, &prices, &prices, &prices)
            .unwrap();
        chart.fit_content();
        chart.set_price_scale_visible_range_for(0, crate::PriceScaleTarget::Right, 95.0, 125.0);
        chart.set_text_measure(Some(Box::new(|text: &str, size, _, _, _| {
            text.chars().count() as f64 * size * 0.6
        })));

        let px = |v: f64| (v * EXTERNAL_STUDY_EDGE_PX_SCALE).round() as i64;
        chart
            .apply_external_study_scene_deltas(
                77,
                &[
                    // 1. Narrow box with OVERFLOW_HIDE: text is wider than box -> hidden.
                    ExternalStudySceneDelta::Create {
                        object_id: 1,
                        object: ExternalStudySceneObject::Box(ExternalStudySceneBox {
                            left_unix_nanos: px(0.0),
                            top: 120.0,
                            right_unix_nanos: px(24.0),
                            bottom: 105.0,
                            fill_color_rgba: Some(0xFACC_15FF),
                            text: Some("WIDE_TEXT_12345".to_string()),
                            text_overflow: ExternalStudyTextOverflow::Hide,
                            text_padding: Some(4.0),
                            text_auto_contrast: true,
                            x_anchor: ExternalStudyHorizontalAnchor::RightEdgePx,
                            ..ExternalStudySceneBox::default()
                        }),
                    },
                    // 2. Wide enough box with OVERFLOW_HIDE + bright yellow fill -> emitted with black ink.
                    ExternalStudySceneDelta::Create {
                        object_id: 2,
                        object: ExternalStudySceneObject::Box(ExternalStudySceneBox {
                            left_unix_nanos: px(0.0),
                            top: 118.0,
                            right_unix_nanos: px(120.0),
                            bottom: 104.0,
                            fill_color_rgba: Some(0xFACC_15FF),
                            text: Some("FIT".to_string()),
                            text_color_rgba: Some(0xFFFF_FFFF),
                            text_overflow: ExternalStudyTextOverflow::Hide,
                            text_padding: Some(4.0),
                            text_auto_contrast: true,
                            x_anchor: ExternalStudyHorizontalAnchor::RightEdgePx,
                            ..ExternalStudySceneBox::default()
                        }),
                    },
                    // 3. Narrow box with OVERFLOW_CLIP + dark fill -> PushClip, Text (white ink), PopClip.
                    ExternalStudySceneDelta::Create {
                        object_id: 3,
                        object: ExternalStudySceneObject::Box(ExternalStudySceneBox {
                            left_unix_nanos: px(0.0),
                            top: 103.0,
                            right_unix_nanos: px(28.0),
                            bottom: 96.0,
                            fill_color_rgba: Some(0x0F17_2AFF),
                            text: Some("CLIPPED_LABEL".to_string()),
                            text_color_rgba: Some(0x0000_00FF),
                            text_overflow: ExternalStudyTextOverflow::Clip,
                            text_padding: Some(2.0),
                            text_auto_contrast: true,
                            x_anchor: ExternalStudyHorizontalAnchor::RightEdgePx,
                            ..ExternalStudySceneBox::default()
                        }),
                    },
                ],
            )
            .unwrap();

        let frame = chart.build_frame();
        let main = &frame.panes[0].main;
        assert!(
            !main
                .iter()
                .any(|p| matches!(p, Prim::Text { text, .. } if text == "WIDE_TEXT_12345")),
            "OVERFLOW_HIDE must suppress text wider than box"
        );
        let fit_color = main.iter().find_map(|p| match p {
            Prim::Text { text, color, .. } if text == "FIT" => Some(*color),
            _ => None,
        });
        assert_eq!(
            fit_color,
            Some(Color::rgb(0, 0, 0)),
            "auto contrast over bright yellow fill must pick black"
        );

        let clip_idx = main
            .iter()
            .position(|p| matches!(p, Prim::PushClip { rect } if rect.w == 28))
            .expect("OVERFLOW_CLIP must emit PushClip matching box bounds");
        let text_idx = main
            .iter()
            .position(|p| matches!(p, Prim::Text { text, .. } if text == "CLIPPED_LABEL"))
            .expect("OVERFLOW_CLIP must emit Text inside clip");
        let pop_idx = main
            .iter()
            .position(|p| matches!(p, Prim::PopClip))
            .expect("OVERFLOW_CLIP must balance PushClip with PopClip");
        assert!(clip_idx < text_idx && text_idx < pop_idx);
        if let Prim::Text { color, .. } = &main[text_idx] {
            assert_eq!(
                *color,
                Color::rgb(255, 255, 255),
                "auto contrast over dark navy fill must pick white"
            );
        }
    }

    #[test]
    fn study_circle_emits_sector_overflow_controls_and_auto_contrast() {
        use aeris_charts_render::draw_list::Prim;

        let mut chart = ChartEngine::new(800.0, 400.0, 1.0);
        let bars: Vec<f64> = (1..=20).map(|i| (i * 60) as f64).collect();
        let prices: Vec<f64> = (0..20).map(|i| 100.0 + i as f64).collect();
        chart
            .set_series_data(0, &bars, &prices, &prices, &prices, &prices)
            .unwrap();
        chart.fit_content();
        chart.set_price_scale_visible_range_for(0, crate::PriceScaleTarget::Right, 95.0, 125.0);
        chart.set_text_measure(Some(Box::new(|text: &str, size, _, _, _| {
            text.chars().count() as f64 * size * 0.6
        })));

        let px = |x: f64| (x * EXTERNAL_STUDY_EDGE_PX_SCALE).round() as i64;
        chart
            .apply_external_study_scene_deltas(
                78,
                &[
                    // 1. Small circle with OVERFLOW_HIDE -> text suppressed.
                    ExternalStudySceneDelta::Create {
                        object_id: 1,
                        object: ExternalStudySceneObject::Circle(ExternalStudySceneCircle {
                            x_unix_nanos: px(100.0),
                            y: 105.0,
                            radius_px: 8.0,
                            fill_color_rgba: Some(0x22C5_5EFF),
                            text: Some("WIDE_BUBBLE_LABEL".to_string()),
                            text_overflow: ExternalStudyTextOverflow::Hide,
                            x_anchor: ExternalStudyHorizontalAnchor::RightEdgePx,
                            ..ExternalStudySceneCircle::default()
                        }),
                    },
                    // 2. Large circle with OVERFLOW_HIDE + bright yellow fill -> emitted with black ink.
                    ExternalStudySceneDelta::Create {
                        object_id: 2,
                        object: ExternalStudySceneObject::Circle(ExternalStudySceneCircle {
                            x_unix_nanos: px(200.0),
                            y: 105.0,
                            radius_px: 40.0,
                            start_angle_rad: 0.0,
                            sweep_angle_rad: core::f64::consts::PI,
                            fill_color_rgba: Some(0xFACC_15FF),
                            text: Some("42".to_string()),
                            text_overflow: ExternalStudyTextOverflow::Hide,
                            text_auto_contrast: true,
                            x_anchor: ExternalStudyHorizontalAnchor::RightEdgePx,
                            ..ExternalStudySceneCircle::default()
                        }),
                    },
                    // 3. Circle with OVERFLOW_CLIP + dark fill -> PushClip, Text (white ink), PopClip.
                    ExternalStudySceneDelta::Create {
                        object_id: 3,
                        object: ExternalStudySceneObject::Circle(ExternalStudySceneCircle {
                            x_unix_nanos: px(300.0),
                            y: 105.0,
                            radius_px: 14.0,
                            fill_color_rgba: Some(0x0F17_2AFF),
                            text: Some("CLIP_ME".to_string()),
                            text_overflow: ExternalStudyTextOverflow::Clip,
                            text_auto_contrast: true,
                            x_anchor: ExternalStudyHorizontalAnchor::RightEdgePx,
                            ..ExternalStudySceneCircle::default()
                        }),
                    },
                ],
            )
            .unwrap();

        let frame = chart.build_frame();
        let main = &frame.panes[0].main;
        assert_eq!(
            main.iter()
                .filter(|p| matches!(p, Prim::CircleSector { .. }))
                .count(),
            3
        );
        assert!(
            !main
                .iter()
                .any(|p| matches!(p, Prim::Text { text, .. } if text == "WIDE_BUBBLE_LABEL"))
        );
        let fit_color = main.iter().find_map(|p| match p {
            Prim::Text { text, color, .. } if text == "42" => Some(*color),
            _ => None,
        });
        assert_eq!(fit_color, Some(Color::rgb(0, 0, 0)));

        let clip_idx = main
            .iter()
            .position(|p| matches!(p, Prim::PushClip { rect } if rect.w == 28 && rect.h == 28))
            .expect("OVERFLOW_CLIP on circle must emit PushClip matching diameter");
        let text_idx = main
            .iter()
            .position(|p| matches!(p, Prim::Text { text, .. } if text == "CLIP_ME"))
            .expect("OVERFLOW_CLIP must emit Text inside clip");
        let pop_idx = main
            .iter()
            .position(|p| matches!(p, Prim::PopClip))
            .expect("OVERFLOW_CLIP must balance PushClip with PopClip");
        assert!(clip_idx < text_idx && text_idx < pop_idx);
        if let Prim::Text { color, .. } = &main[text_idx] {
            assert_eq!(*color, Color::rgb(255, 255, 255));
        }
    }

    #[test]
    fn study_closed_concave_polyline_triangulates_with_ear_clipping() {
        use aeris_charts_render::draw_list::Prim;

        let mut chart = ChartEngine::new(800.0, 400.0, 1.0);
        let bars: Vec<f64> = (1..=20).map(|i| (i * 60) as f64).collect();
        let prices: Vec<f64> = (0..20).map(|i| 100.0 + i as f64).collect();
        chart
            .set_series_data(0, &bars, &prices, &prices, &prices, &prices)
            .unwrap();
        chart.fit_content();
        chart.set_price_scale_visible_range_for(0, crate::PriceScaleTarget::Right, 95.0, 125.0);

        let px = |x: f64| (x * EXTERNAL_STUDY_EDGE_PX_SCALE).round() as i64;
        // L-shaped concave 6-vertex polygon:
        // (10,110) -> (50,110) -> (50,104) -> (26,104) -> (26,96) -> (10,96)
        chart
            .apply_external_study_scene_deltas(
                79,
                &[ExternalStudySceneDelta::Create {
                    object_id: 1,
                    object: ExternalStudySceneObject::Polyline(ExternalStudyScenePolyline {
                        points: vec![
                            (px(10.0), 110.0),
                            (px(50.0), 110.0),
                            (px(50.0), 104.0),
                            (px(26.0), 104.0),
                            (px(26.0), 96.0),
                            (px(10.0), 96.0),
                        ],
                        closed: true,
                        line_color_rgba: 0x38BD_F8FF,
                        fill_color_rgba: Some(0x38BD_F844),
                        width: 2,
                        style: ExternalStudyLineStyle::Solid,
                        x_anchor: ExternalStudyHorizontalAnchor::RightEdgePx,
                    }),
                }],
            )
            .unwrap();

        let frame = chart.build_frame();
        let mesh = frame.panes[0]
            .main
            .iter()
            .find_map(|p| match p {
                Prim::MeshFill {
                    first_point,
                    point_count,
                    ..
                } => Some((*first_point as usize, *point_count as usize)),
                _ => None,
            })
            .expect("closed filled polyline must emit MeshFill");
        // 6 vertices -> 4 triangles -> 12 points.
        assert_eq!(mesh.1, 12);
        // Verify total signed triangle area equals the true L-shape area (not an overlapping fan).
        let pts = &frame.panes[0].points[mesh.0..mesh.0 + mesh.1];
        let mut tri_area_sum = 0.0_f64;
        for tri in pts.as_chunks::<3>().0 {
            let [a, b, c] = [tri[0], tri[1], tri[2]];
            let area = 0.5
                * (f64::from(b[0] - a[0]) * f64::from(c[1] - a[1])
                    - f64::from(b[1] - a[1]) * f64::from(c[0] - a[0]))
                .abs();
            tri_area_sum += area;
        }
        // Compute polygon shoelace area from the emitted closed polyline vertices.
        let poly_prim = frame.panes[0]
            .main
            .iter()
            .find_map(|p| match p {
                Prim::Polyline {
                    first_point,
                    point_count,
                    ..
                } => Some((*first_point as usize, *point_count as usize)),
                _ => None,
            })
            .unwrap();
        let ring = &frame.panes[0].points[poly_prim.0..poly_prim.0 + poly_prim.1 - 1];
        let mut poly_area = 0.0_f64;
        for i in 0..ring.len() {
            let a = ring[i];
            let b = ring[(i + 1) % ring.len()];
            poly_area += f64::from(a[0]) * f64::from(b[1]) - f64::from(b[0]) * f64::from(a[1]);
        }
        poly_area = 0.5 * poly_area.abs();
        assert!(
            (tri_area_sum - poly_area).abs() < 1.0,
            "ear-clipping triangle area ({tri_area_sum}) must match concave polygon area ({poly_area})"
        );
    }

    const DAY: i64 = 86_400;
    const WEEK: i64 = 7 * DAY;
    const NANOS: i64 = NANOS_PER_SECOND;

    /// Load `weeks` weekly primary bars and return their opens in seconds.
    fn weekly_primary(chart: &mut ChartEngine, weeks: i64) -> Vec<i64> {
        let opens: Vec<i64> = (0..weeks).map(|week| 1_700_006_400 + week * WEEK).collect();
        let times: Vec<f64> = opens.iter().map(|&open| open as f64).collect();
        let prices = vec![100.0; opens.len()];
        chart
            .set_series_data(0, &times, &prices, &prices, &prices, &prices)
            .unwrap();
        opens
    }

    fn study_rows(chart: &ChartEngine, study_id: u64) -> (Vec<i64>, [Vec<f64>; 4]) {
        let info = chart.external_study_output_info(study_id, 0).unwrap();
        let (times, columns) = chart.data.series_data(info.series_id).unwrap();
        (times.to_vec(), columns.map(<[f64]>::to_vec))
    }

    #[test]
    fn daily_scalar_samples_fold_into_weekly_primary_bars_without_adding_slots() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        let opens = weekly_primary(&mut chart, 4);
        // Daily samples from one day before the first bar to one day past the last bar's end.
        let days: Vec<i64> = (-1..=4 * 7).map(|day| opens[0] + day * DAY).collect();
        let timestamps: Vec<i64> = days.iter().map(|&day| day * NANOS).collect();
        let values: Vec<Option<f64>> = (0..days.len()).map(|index| Some(index as f64)).collect();
        let mut histogram = descriptor(
            "Open Interest",
            ExternalStudyPaneTarget::Dedicated { group: 0 },
        );
        histogram.plot = ExternalStudyPlotKind::Histogram;
        assert_eq!(
            chart.install_external_study_output(7, 0, histogram, 1, &timestamps, &values),
            Ok(true)
        );

        assert_eq!(chart.data.merged_times(), opens.as_slice());
        let (times, columns) = study_rows(&chart, 7);
        assert_eq!(times, opens);
        // Each weekly bar keeps its newest daily value (the seventh day of that week); the day
        // before the first bar and the day past the last bar are dropped.
        assert_eq!(columns[3], vec![7.0, 14.0, 21.0, 28.0]);
    }

    #[test]
    fn samples_at_a_bar_open_and_just_before_the_next_open_share_one_bar() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        let opens = weekly_primary(&mut chart, 3);
        let timestamps = [
            opens[0] * NANOS,
            (opens[1] - 1) * NANOS,
            opens[1] * NANOS,
            (opens[2] - 1) * NANOS,
        ];
        // Whitespace at the end of a bar never erases the value an earlier sample gave it.
        let values = [Some(1.0), Some(2.0), Some(3.0), None];
        let line = descriptor("Study", ExternalStudyPaneTarget::Dedicated { group: 0 });
        assert_eq!(
            chart.install_external_study_output(8, 0, line, 1, &timestamps, &values),
            Ok(true)
        );

        assert_eq!(chart.data.merged_times(), opens.as_slice());
        let (times, columns) = study_rows(&chart, 8);
        assert_eq!(times, opens[..2]);
        assert_eq!(columns[3], vec![2.0, 3.0]);
    }

    #[test]
    fn daily_study_candles_fold_ohlc_into_weekly_primary_bars() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        let opens = weekly_primary(&mut chart, 2);
        let bars: Vec<ExternalStudyCandleBar> = (0..14)
            .map(|day| {
                let base = 100.0 + day as f64;
                ExternalStudyCandleBar {
                    timestamp_unix_nanos: (opens[0] + day * DAY) * NANOS,
                    open: base,
                    high: base + 5.0 - (day % 3) as f64,
                    low: base - 5.0 + (day % 2) as f64,
                    close: base + 0.5,
                    body_color_rgba: Some(day as u32),
                    wick_color_rgba: None,
                    border_color_rgba: None,
                }
            })
            .collect();
        assert_eq!(
            chart.set_external_study_candles(
                9,
                0,
                "Open Interest",
                ExternalStudyPaneTarget::Dedicated { group: 0 },
                ExternalStudyScaleTarget::Primary,
                false,
                1,
                &bars,
            ),
            Ok(true)
        );

        assert_eq!(chart.data.merged_times(), opens.as_slice());
        let (times, [open, high, low, close]) = study_rows(&chart, 9);
        assert_eq!(times, opens);
        for (week, days) in bars.chunks(7).enumerate() {
            assert_eq!(open[week], days[0].open);
            assert_eq!(
                high[week],
                days.iter().map(|bar| bar.high).fold(f64::MIN, f64::max)
            );
            assert_eq!(
                low[week],
                days.iter().map(|bar| bar.low).fold(f64::MAX, f64::min)
            );
            assert_eq!(close[week], days[6].close);
        }
    }

    #[test]
    fn studies_published_during_replay_keep_bars_past_the_cutoff() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        let opens = weekly_primary(&mut chart, 3);
        assert!(chart.data.set_time_cutoff(Some(opens[0])));
        let timestamps: Vec<i64> = opens.iter().map(|&open| (open + DAY) * NANOS).collect();
        let line = descriptor("Study", ExternalStudyPaneTarget::Dedicated { group: 0 });
        assert_eq!(
            chart.install_external_study_output(
                10,
                0,
                line,
                1,
                &timestamps,
                &[Some(1.0), Some(2.0), Some(3.0)],
            ),
            Ok(true)
        );
        assert!(chart.data.set_time_cutoff(None));

        assert_eq!(chart.data.merged_times(), opens.as_slice());
        assert_eq!(study_rows(&chart, 10).0, opens);
    }
}
