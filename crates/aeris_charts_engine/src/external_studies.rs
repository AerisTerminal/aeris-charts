//! Engine-owned projection of host-computed scalar studies.
//!
//! A host owns provider subscriptions and computes values. The chart engine owns validation,
//! generation fencing, series/pane lifecycle, presentation, and group operations.

use crate::indicators::{indicator_output_style, output_style_is_valid};
use crate::{
    ChartEngine, Color, IndicatorChromeOptions, IndicatorOutputStyle, MarketTone, PriceFormatKind,
    SeriesId, SeriesKind, SeriesThresholdRegion,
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

const OPTIONS_VOLUME_OUTPUTS: [(crate::text::Phrase, MarketTone); 2] = [
    (crate::text::legend::CALLS, MarketTone::Up),
    (crate::text::legend::PUTS, MarketTone::Down),
];
const OPTIONS_VOLUME_PRECISION: u32 = 1;
const OPEN_INTEREST_PRECISION: u32 = 1;
const LIQUIDATION_PRECISION: u32 = 1;
const LIQUIDATION_OUTPUTS: [(crate::text::Phrase, MarketTone); 2] = [
    (crate::text::legend::SHORTS, MarketTone::Up),
    (crate::text::legend::LONGS, MarketTone::Down),
];

/// One bar-aligned liquidation volume sample supplied to [`ChartEngine::set_liquidations`] or
/// [`ChartEngine::update_liquidations`].
///
/// Both `long_volume` (liquidated long positions) and `short_volume` (liquidated short positions)
/// must be finite and non-negative. Zero leaves that side empty on the bar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LiquidationBar {
    pub timestamp_unix_nanos: i64,
    pub long_volume: f64,
    pub short_volume: f64,
}

/// How an engine-owned Liquidations study renders its sub-pane histogram series.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum LiquidationStyle {
    /// Short liquidations rise above zero (forced buys, bullish hue) and long liquidations fall
    /// below zero (forced sells, bearish hue).
    #[default]
    Split,
    /// Long and short liquidations stack upward from zero so total bar height equals combined
    /// liquidations while keeping both sides visually distinct.
    Stacked,
    /// Single net liquidation delta column (`short - long`) colored by sign around zero.
    Net,
}

/// Presentation options of an engine-owned Liquidations study. Unset colors follow the active
/// chart theme: bullish/up for short liquidations (forced buys) and bearish/down for long
/// liquidations (forced sells).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct LiquidationOptions {
    pub style: LiquidationStyle,
    pub long_color: Option<Color>,
    pub short_color: Option<Color>,
}

/// One bar-aligned Open Interest sample supplied to [`ChartEngine::set_open_interest`] or
/// [`ChartEngine::update_open_interest`].
///
/// When `open` is `None`, the engine derives continuous candlestick opens from the prior bar's
/// close (falling back to `close` on the first bar). Optional `high` and `low` supply intra-bar
/// sub-period extremes; the engine always enforces `low <= open.min(close)` and
/// `high >= open.max(close)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OpenInterestBar {
    pub timestamp_unix_nanos: i64,
    pub open: Option<f64>,
    pub high: Option<f64>,
    pub low: Option<f64>,
    pub close: f64,
}

/// How an engine-owned Open Interest study renders its sub-pane series.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum OpenInterestStyle {
    Candles,
    Bars,
    #[default]
    Line,
    Area,
}

impl OpenInterestStyle {
    pub(crate) const fn series_kind(self) -> SeriesKind {
        match self {
            Self::Candles => SeriesKind::Candlestick,
            Self::Bars => SeriesKind::Bar,
            Self::Line => SeriesKind::Line,
            Self::Area => SeriesKind::Area,
        }
    }
}

/// Presentation options of an engine-owned Open Interest study. Unset colors follow the active
/// chart theme: bullish/bearish for candles and bars, and the chart's default line color for
/// line and area.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct OpenInterestOptions {
    pub style: OpenInterestStyle,
    pub line_color: Option<Color>,
    pub up_color: Option<Color>,
    pub down_color: Option<Color>,
}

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
    pub(crate) options_volume: bool,
    pub(crate) open_interest: bool,
    open_interest_options: OpenInterestOptions,
    pub(crate) liquidations: bool,
    liquidation_options: LiquidationOptions,
    /// `(bar_second, high_bits, low_bits)` of the newest forming open-interest bar so repeated
    /// snapshots and live updates preserve intra-bar extremes.
    forming_wick: Option<(i64, u64, u64)>,
    /// Running sums of the newest bar of a summed study (Liquidations, options volume).
    forming_sum: Option<FormingSum>,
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

struct PreparedOhlcColumns {
    times: Vec<f64>,
    open: Vec<f64>,
    high: Vec<f64>,
    low: Vec<f64>,
    close: Vec<f64>,
    forming_wick: Option<(i64, u64, u64)>,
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
        if self.is_options_volume_study(study_id)
            || self.is_open_interest_study(study_id)
            || self.is_liquidation_study(study_id)
        {
            return Err(ExternalStudyError::InstallationRejected);
        }
        self.install_output(
            study_id,
            output_index,
            descriptor,
            generation,
            timestamps_unix_nanos,
            values,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)] // the public transaction plus its study-kind flag
    fn install_output(
        &mut self,
        study_id: u64,
        output_index: usize,
        descriptor: ExternalStudyOutputDescriptor<'_>,
        generation: u64,
        timestamps_unix_nanos: &[i64],
        values: &[Option<f64>],
        options_volume: bool,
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
                options_volume,
                open_interest: false,
                open_interest_options: OpenInterestOptions::default(),
                liquidations: false,
                liquidation_options: LiquidationOptions::default(),
                forming_wick: None,
                forming_sum: None,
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
        if self.is_options_volume_study(study_id)
            || self.is_open_interest_study(study_id)
            || self.is_liquidation_study(study_id)
        {
            return Err(ExternalStudyError::InstallationRejected);
        }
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
        let mut previous_second = None;
        for bar in bars {
            let (second, time) = validate_open_interest_timestamp(bar.timestamp_unix_nanos)?;
            if previous_second.is_some_and(|prev| prev >= second) {
                return Err(ExternalStudyError::NonIncreasingTimestamp);
            }
            previous_second = Some(second);
            for value in [bar.open, bar.high, bar.low, bar.close] {
                if !value.is_finite() || value.abs() > MAX_SAFE_VALUE {
                    return Err(ExternalStudyError::InvalidValue);
                }
            }
            times.push(time);
            open.push(bar.open);
            high.push(bar.high);
            low.push(bar.low);
            close.push(bar.close);
            body_colors.push(bar.body_color_rgba.unwrap_or(0));
            wick_colors.push(bar.wick_color_rgba.unwrap_or(0));
            border_colors.push(bar.border_color_rgba.unwrap_or(0));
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
                options_volume: false,
                open_interest: false,
                open_interest_options: OpenInterestOptions::default(),
                liquidations: false,
                liquidation_options: LiquidationOptions::default(),
                forming_wick: None,
                forming_sum: None,
            },
        );
        Ok(true)
    }

    /// Install or replace the options-volume study `study_id` from host-supplied per-bar call and
    /// put volume. The engine draws it as one compact separate pane: call columns rise above zero
    /// in the painted bullish color and put columns fall below it in the bearish color, both
    /// following theme switches until a host style pins a color. Volumes must be non-negative;
    /// `None` leaves that bar empty. The study then behaves as any external study for
    /// visibility, output styles, selection, legend, and removal (`remove_external_studies`).
    /// Returns `Ok(false)` for a stale `generation`; a rejected push changes nothing.
    pub fn set_options_volume(
        &mut self,
        study_id: u64,
        generation: u64,
        timestamps_unix_nanos: &[i64],
        calls: &[Option<f64>],
        puts: &[Option<f64>],
    ) -> Result<bool, ExternalStudyError> {
        let existing = self.options_volume_series(study_id);
        if existing.is_none()
            && self.external_study_visible(study_id).is_some()
            && !self.is_options_volume_study(study_id)
        {
            return Err(ExternalStudyError::InstallationRejected);
        }
        if calls.len() != timestamps_unix_nanos.len() || puts.len() != timestamps_unix_nanos.len() {
            return Err(ExternalStudyError::LengthMismatch);
        }
        let calls = calls
            .iter()
            .map(|&value| options_volume_value(value))
            .collect::<Result<Vec<_>, _>>()?;
        let puts = puts
            .iter()
            .map(|&value| options_volume_value(value).map(|value| value.map(|value| -value)))
            .collect::<Result<Vec<_>, _>>()?;
        // Timestamps are checked once up front so the second output cannot fail after the first
        // one changed.
        prepare_columns(timestamps_unix_nanos, &calls)?;
        if self
            .external_study_outputs
            .get(&(study_id, 0))
            .is_some_and(|state| state.generation >= generation)
        {
            return Ok(false);
        }
        if existing.is_none()
            && self.external_study_outputs.len() + OPTIONS_VOLUME_OUTPUTS.len()
                > MAX_EXTERNAL_STUDY_OUTPUTS
        {
            return Err(ExternalStudyError::CapacityExceeded);
        }
        // Sum every sample into the primary bar that contains it so options volume can never
        // add a slot to the primary time axis.
        let (rows, forming_sum) = fold_sums(
            timestamps_unix_nanos
                .iter()
                .zip(calls.iter().zip(&puts))
                .map(|(&timestamp, (call, put))| {
                    (
                        timestamp.div_euclid(NANOS_PER_SECOND),
                        [call.unwrap_or(f64::NAN), put.unwrap_or(f64::NAN)],
                    )
                }),
            self.primary_buckets().as_ref(),
        )?;
        let timestamps = rows
            .iter()
            .map(|&(slot, _)| slot * NANOS_PER_SECOND)
            .collect::<Vec<_>>();
        let present = |value: f64| (!value.is_nan()).then_some(value);
        let calls = rows
            .iter()
            .map(|&(_, [call, _])| present(call))
            .collect::<Vec<_>>();
        let puts = rows
            .iter()
            .map(|&(_, [_, put])| present(put))
            .collect::<Vec<_>>();
        let language = self.language;
        for (output_index, ((title, _), values)) in OPTIONS_VOLUME_OUTPUTS
            .iter()
            .zip([&calls, &puts])
            .enumerate()
        {
            if let Err(error) = self.install_output(
                study_id,
                output_index,
                options_volume_descriptor(language, *title),
                generation,
                &timestamps,
                values,
                true,
            ) {
                if existing.is_none() {
                    self.remove_external_studies(&[study_id]);
                }
                return Err(error);
            }
        }
        if existing.is_none()
            && let Some(series) = self.options_volume_series(study_id)
        {
            for (id, (_, tone)) in series.into_iter().zip(OPTIONS_VOLUME_OUTPUTS) {
                if let Some(entry) = self.series_entry_mut(id) {
                    entry.market_tone = Some(tone);
                    entry.line_color = None;
                    entry.price_format.kind = PriceFormatKind::Volume;
                    entry.price_format.precision = OPTIONS_VOLUME_PRECISION;
                    entry.price_format.formatter = None;
                }
                self.invalidate_frame_series(id);
            }
        }
        for output_index in 0..OPTIONS_VOLUME_OUTPUTS.len() {
            if let Some(state) = self
                .external_study_outputs
                .get_mut(&(study_id, output_index))
            {
                state.forming_sum = forming_sum;
            }
        }
        Ok(true)
    }

    /// Append or replace the newest bar of an options-volume study, the streaming counterpart of
    /// [`Self::set_options_volume`]. The bar must not be older than the study's newest bar.
    pub fn update_options_volume(
        &mut self,
        study_id: u64,
        generation: u64,
        timestamp_unix_nanos: i64,
        calls: f64,
        puts: f64,
    ) -> Result<bool, ExternalStudyError> {
        let series = self
            .options_volume_series(study_id)
            .ok_or(ExternalStudyError::InstallationRejected)?;
        let (Some(calls), Some(puts)) = (
            options_volume_value(Some(calls))?,
            options_volume_value(Some(puts))?,
        ) else {
            return Err(ExternalStudyError::InvalidValue);
        };
        prepare_columns(&[timestamp_unix_nanos], &[Some(calls)])?;
        let raw_second = timestamp_unix_nanos.div_euclid(NANOS_PER_SECOND);
        if self
            .external_study_outputs
            .get(&(study_id, 0))
            .is_some_and(|state| state.generation >= generation)
        {
            return Ok(false);
        }
        // The sample sums into the primary bar that contains it; one outside the primary range
        // is dropped and changes nothing.
        let Some(second) = PrimaryBuckets::slot(self.primary_buckets().as_ref(), raw_second) else {
            return Ok(false);
        };
        let time = second as f64;
        let newest = self
            .data
            .series_data(series[0])
            .and_then(|(times, _)| times.last().copied());
        if newest.is_some_and(|newest| newest > second) {
            return Err(ExternalStudyError::NonIncreasingTimestamp);
        }
        let previous_sum = self
            .external_study_outputs
            .get(&(study_id, 0))
            .and_then(|state| state.forming_sum);
        let forming = FormingSum::push(previous_sum, second, raw_second, [calls, -puts])?;
        for (id, value) in series.into_iter().zip(forming.total()) {
            if !self.update_series_bar(id, time, [value; 4]) {
                return Err(ExternalStudyError::InstallationRejected);
            }
        }
        for output_index in 0..OPTIONS_VOLUME_OUTPUTS.len() {
            if let Some(state) = self
                .external_study_outputs
                .get_mut(&(study_id, output_index))
            {
                state.generation = generation;
                state.forming_sum = Some(forming);
            }
        }
        Ok(true)
    }

    /// The call and put series of a live options-volume study.
    #[must_use]
    pub fn options_volume_series(&self, study_id: u64) -> Option<[SeriesId; 2]> {
        let series = |output_index| {
            self.external_study_outputs
                .get(&(study_id, output_index))
                .filter(|state| state.options_volume)
                .map(|state| state.series_id)
                .filter(|&id| self.series_entry(id).is_some())
        };
        Some([series(0)?, series(1)?])
    }

    /// The primary series' bars that host-fed market-data studies fold into, or `None` before
    /// the primary series has data.
    fn primary_buckets(&self) -> Option<PrimaryBuckets<'_>> {
        let (opens, _) = self.data.series_data(0)?;
        let &last = opens.last()?;
        let end = crate::frame::median_bar_interval(opens)
            .map(|interval| last.saturating_add(interval.ceil() as i64));
        Some(PrimaryBuckets { opens, end })
    }

    pub(crate) fn is_options_volume_study(&self, study_id: u64) -> bool {
        self.external_study_outputs
            .iter()
            .any(|(&(candidate, _), state)| candidate == study_id && state.options_volume)
    }

    /// Install or replace the Open Interest study `study_id` from host-supplied bar-aligned
    /// samples, keeping its current [`OpenInterestOptions`] (or defaulting to
    /// [`OpenInterestStyle::Candles`] when newly created).
    pub fn set_open_interest(
        &mut self,
        study_id: u64,
        generation: u64,
        bars: &[OpenInterestBar],
    ) -> Result<bool, ExternalStudyError> {
        let options = self.open_interest_options(study_id).unwrap_or_default();
        self.set_open_interest_with_options(study_id, generation, bars, options)
    }

    /// Install or replace the Open Interest study `study_id` with explicit presentation `options`
    /// (candles, OHLC bars, line, or filled area plus optional custom colors). The engine derives
    /// continuous OHLC candles (inheriting each bar's open from the previous bar's close when
    /// `open` is `None`), preserves intra-bar high/low wicks on the newest forming bar across
    /// refreshes, folds samples into the primary bars that contain them (dropping those outside
    /// the primary range without losing the first bar's open), and formats the right axis as volume in
    /// one dedicated pane.
    ///
    /// The study behaves as any external study for visibility, indicator chrome, selection,
    /// localized legend, language updates, and removal (`remove_external_studies`).
    /// Returns `Ok(false)` for a stale `generation`; a rejected push changes nothing.
    pub fn set_open_interest_with_options(
        &mut self,
        study_id: u64,
        generation: u64,
        bars: &[OpenInterestBar],
        options: OpenInterestOptions,
    ) -> Result<bool, ExternalStudyError> {
        let existing = self.open_interest_series(study_id);
        if existing.is_none()
            && self.external_study_visible(study_id).is_some()
            && !self.is_open_interest_study(study_id)
        {
            return Err(ExternalStudyError::InstallationRejected);
        }
        let key = (study_id, 0);
        if self
            .external_study_outputs
            .get(&key)
            .is_some_and(|state| state.generation >= generation)
        {
            return Ok(false);
        }
        let existing_forming_wick = self
            .external_study_outputs
            .get(&key)
            .and_then(|state| state.forming_wick);
        // Fold every sample into the primary bar that contains it so Open Interest can never add
        // a slot to the primary time axis (or prepend whitespace columns before the first bar).
        let prepared = prepare_open_interest_columns(
            bars,
            self.primary_buckets().as_ref(),
            existing_forming_wick,
        )?;
        let next_forming_wick = prepared.forming_wick;
        let (series_id, output_visible, study_visible) = if let Some(series_id) = existing {
            let previous_style = self
                .external_study_outputs
                .get(&key)
                .map(|state| state.open_interest_options.style);
            if previous_style != Some(options.style) {
                self.convert_series_kind(series_id, options.style.series_kind());
            }
            self.set_series_data(
                series_id,
                &prepared.times,
                &prepared.open,
                &prepared.high,
                &prepared.low,
                &prepared.close,
            )
            .map_err(|_| ExternalStudyError::InstallationRejected)?;
            let state = self
                .external_study_outputs
                .get(&key)
                .map(|state| (state.output_visible, state.study_visible))
                .unwrap_or((true, true));
            (series_id, state.0, state.1)
        } else {
            if self.external_study_outputs.len() >= MAX_EXTERNAL_STUDY_OUTPUTS {
                return Err(ExternalStudyError::CapacityExceeded);
            }
            let study_visible = self.external_study_visible(study_id).unwrap_or(true);
            let series_id = self.install_new_open_interest_series(study_id, &prepared, options)?;
            self.set_series_visible(series_id, study_visible);
            (series_id, true, study_visible)
        };
        let title = crate::text::legend::OPEN_INTEREST
            .text(self.language)
            .to_owned();
        if let Some(series) = self.series_entry_mut(series_id) {
            series.title = title;
        }
        self.apply_open_interest_colors(series_id, options);
        self.external_study_outputs.insert(
            key,
            ExternalStudyOutputState {
                series_id,
                generation,
                settings_available: true,
                legend_label: None,
                input_requirements: ExternalStudyInputRequirements::NONE,
                output_visible,
                study_visible,
                momentum_histogram: false,
                presentation: None,
                options_volume: false,
                open_interest: true,
                open_interest_options: options,
                liquidations: false,
                liquidation_options: LiquidationOptions::default(),
                forming_wick: next_forming_wick,
                forming_sum: None,
            },
        );
        Ok(true)
    }

    /// Reconfigure an existing Open Interest study's style (candles, bars, line, area) and colors
    /// in place, preserving its pane and bar history.
    pub fn set_open_interest_options(
        &mut self,
        study_id: u64,
        options: OpenInterestOptions,
    ) -> bool {
        let Some(series_id) = self.open_interest_series(study_id) else {
            return false;
        };
        let key = (study_id, 0);
        let Some(previous) = self
            .external_study_outputs
            .get(&key)
            .map(|state| state.open_interest_options)
        else {
            return false;
        };
        if previous == options {
            return false;
        }
        if let Some(state) = self.external_study_outputs.get_mut(&key) {
            state.open_interest_options = options;
        }
        if previous.style != options.style {
            self.convert_series_kind(series_id, options.style.series_kind());
        }
        self.apply_open_interest_colors(series_id, options);
        true
    }

    /// Current presentation options of a live Open Interest study.
    #[must_use]
    pub fn open_interest_options(&self, study_id: u64) -> Option<OpenInterestOptions> {
        self.external_study_outputs
            .get(&(study_id, 0))
            .filter(|state| state.open_interest && self.series_entry(state.series_id).is_some())
            .map(|state| state.open_interest_options)
    }

    fn apply_open_interest_colors(&mut self, series_id: SeriesId, options: OpenInterestOptions) {
        if let Some(entry) = self.series_entry_mut(series_id) {
            entry.line_color = options.line_color.map(|color| color.to_css());
            entry.up_color = options.up_color.map(|color| color.to_css());
            entry.down_color = options.down_color.map(|color| color.to_css());
        }
        self.invalidate_frame_series(series_id);
    }

    /// Append or replace the newest bar of an Open Interest candlestick study, the streaming
    /// counterpart of [`Self::set_open_interest`]. The bar must not be older than the study's
    /// newest bar; updates to the forming bar accumulate its intra-bar high/low wicks.
    pub fn update_open_interest(
        &mut self,
        study_id: u64,
        generation: u64,
        bar: OpenInterestBar,
    ) -> Result<bool, ExternalStudyError> {
        let series_id = self
            .open_interest_series(study_id)
            .ok_or(ExternalStudyError::InstallationRejected)?;
        let key = (study_id, 0);
        if self
            .external_study_outputs
            .get(&key)
            .is_some_and(|state| state.generation >= generation)
        {
            return Ok(false);
        }
        let (raw_second, _) = validate_open_interest_timestamp(bar.timestamp_unix_nanos)?;
        let close = open_interest_value(bar.close)?;
        let explicit_open = bar.open.map(open_interest_value).transpose()?;
        let explicit_high = bar.high.map(open_interest_value).transpose()?;
        let explicit_low = bar.low.map(open_interest_value).transpose()?;
        // The sample folds into the primary bar that contains it; one outside the primary range
        // is dropped and changes nothing.
        let Some(second) = PrimaryBuckets::slot(self.primary_buckets().as_ref(), raw_second) else {
            return Ok(false);
        };
        let time = second as f64;
        let last = self.series_data(series_id).pop();
        if let Some(ref previous) = last
            && previous.time > second
        {
            return Err(ExternalStudyError::NonIncreasingTimestamp);
        }
        let (open, high, low) = match last {
            Some(previous) if previous.time == second => {
                // A later sample inside the bar keeps the bar's open; only a bar-aligned sample
                // may restate it.
                let open = if raw_second == second {
                    explicit_open.unwrap_or(previous.open)
                } else {
                    previous.open
                };
                let high = open
                    .max(close)
                    .max(explicit_high.unwrap_or(close))
                    .max(previous.high);
                let low = open
                    .min(close)
                    .min(explicit_low.unwrap_or(close))
                    .min(previous.low);
                (open, high, low)
            }
            Some(previous) => {
                let open = explicit_open.unwrap_or(previous.close);
                let high = open.max(close).max(explicit_high.unwrap_or(close));
                let low = open.min(close).min(explicit_low.unwrap_or(close));
                (open, high, low)
            }
            None => {
                let open = explicit_open.unwrap_or(close);
                let high = open.max(close).max(explicit_high.unwrap_or(close));
                let low = open.min(close).min(explicit_low.unwrap_or(close));
                (open, high, low)
            }
        };
        if !self.update_series_bar(series_id, time, [open, high, low, close]) {
            return Err(ExternalStudyError::InstallationRejected);
        }
        if let Some(state) = self.external_study_outputs.get_mut(&key) {
            state.generation = generation;
            state.forming_wick = Some((second, high.to_bits(), low.to_bits()));
        }
        Ok(true)
    }

    /// The candlestick series id of a live Open Interest study.
    #[must_use]
    pub fn open_interest_series(&self, study_id: u64) -> Option<SeriesId> {
        self.external_study_outputs
            .get(&(study_id, 0))
            .filter(|state| state.open_interest)
            .map(|state| state.series_id)
            .filter(|&id| self.series_entry(id).is_some())
    }

    pub(crate) fn is_open_interest_study(&self, study_id: u64) -> bool {
        self.external_study_outputs
            .iter()
            .any(|(&(candidate, _), state)| candidate == study_id && state.open_interest)
    }

    /// Install or replace the Liquidations study `study_id` from host-supplied bar-aligned
    /// long and short liquidation volumes, keeping its current [`LiquidationOptions`] (or
    /// defaulting to [`LiquidationStyle::Split`] when newly created).
    pub fn set_liquidations(
        &mut self,
        study_id: u64,
        generation: u64,
        bars: &[LiquidationBar],
    ) -> Result<bool, ExternalStudyError> {
        let options = self.liquidation_options(study_id).unwrap_or_default();
        self.set_liquidations_with_options(study_id, generation, bars, options)
    }

    /// Install or replace the Liquidations study `study_id` with explicit presentation `options`
    /// (`Split`, `Stacked`, or `Net` plus optional long/short colors). Both `long_volume` and
    /// `short_volume` must be finite and non-negative. The engine sums samples into the primary
    /// bars that contain them (dropping those outside its range), formats the right axis as volume in one dedicated pane, and exposes
    /// localized legend values with settings enabled.
    ///
    /// Returns `Ok(false)` for a stale `generation`; a rejected push changes nothing.
    pub fn set_liquidations_with_options(
        &mut self,
        study_id: u64,
        generation: u64,
        bars: &[LiquidationBar],
        options: LiquidationOptions,
    ) -> Result<bool, ExternalStudyError> {
        let existing = self.liquidation_series(study_id);
        if existing.is_none()
            && self.external_study_visible(study_id).is_some()
            && !self.is_liquidation_study(study_id)
        {
            return Err(ExternalStudyError::InstallationRejected);
        }
        if self
            .external_study_outputs
            .get(&(study_id, 0))
            .is_some_and(|state| state.generation >= generation)
        {
            return Ok(false);
        }
        // Sum every sample into the primary bar that contains it so Liquidations can never add a
        // slot to the primary time axis.
        let (prepared, next_forming_sum) =
            prepare_liquidation_columns(bars, options.style, self.primary_buckets().as_ref())?;
        let primary_cols = PreparedColumns {
            times: prepared.times.clone(),
            scalar: prepared.primary,
        };
        let secondary_cols = PreparedColumns {
            times: prepared.times,
            scalar: prepared.secondary,
        };
        let language = self.language;
        let (series_ids, output_visibles, study_visible) = if let Some(series_ids) = existing {
            set_series_data(self, series_ids[0], &primary_cols)?;
            set_series_data(self, series_ids[1], &secondary_cols)?;
            let out0 = self
                .external_study_outputs
                .get(&(study_id, 0))
                .map(|state| (state.output_visible, state.study_visible))
                .unwrap_or((true, true));
            let out1 = self
                .external_study_outputs
                .get(&(study_id, 1))
                .map(|state| state.output_visible)
                .unwrap_or(true);
            (series_ids, [out0.0, out1], out0.1)
        } else {
            if self.external_study_outputs.len() + LIQUIDATION_OUTPUTS.len()
                > MAX_EXTERNAL_STUDY_OUTPUTS
            {
                return Err(ExternalStudyError::CapacityExceeded);
            }
            let study_visible = self.external_study_visible(study_id).unwrap_or(true);
            let s0 = self.install_new_liquidation_series(
                study_id,
                LIQUIDATION_OUTPUTS[0].0.text(language),
                &primary_cols,
            )?;
            let s1 = match self.install_new_liquidation_series(
                study_id,
                LIQUIDATION_OUTPUTS[1].0.text(language),
                &secondary_cols,
            ) {
                Ok(id) => id,
                Err(error) => {
                    let _ = self.remove_series(s0);
                    self.external_study_panes.remove(&(study_id, 0));
                    return Err(error);
                }
            };
            ([s0, s1], [true, true], study_visible)
        };
        for (index, (id, (phrase, _))) in
            series_ids.into_iter().zip(LIQUIDATION_OUTPUTS).enumerate()
        {
            let label = phrase.text(language).to_owned();
            if let Some(series) = self.series_entry_mut(id) {
                series.title = label.clone();
            }
            self.external_study_outputs.insert(
                (study_id, index),
                ExternalStudyOutputState {
                    series_id: id,
                    generation,
                    settings_available: true,
                    legend_label: Some(label),
                    input_requirements: ExternalStudyInputRequirements::NONE,
                    output_visible: output_visibles[index],
                    study_visible,
                    momentum_histogram: false,
                    presentation: None,
                    options_volume: false,
                    open_interest: false,
                    open_interest_options: OpenInterestOptions::default(),
                    liquidations: true,
                    liquidation_options: options,
                    forming_wick: None,
                    forming_sum: next_forming_sum,
                },
            );
        }
        self.apply_liquidation_presentation(series_ids, options, study_visible, output_visibles);
        Ok(true)
    }

    /// Reconfigure an existing Liquidations study's style (`Split`, `Stacked`, `Net`) and colors
    /// in place, preserving its pane and bar history.
    pub fn set_liquidation_options(&mut self, study_id: u64, options: LiquidationOptions) -> bool {
        let Some(series_ids) = self.liquidation_series(study_id) else {
            return false;
        };
        let Some(previous) = self.liquidation_options(study_id) else {
            return false;
        };
        if previous == options {
            return false;
        }
        if previous.style != options.style {
            let merged = merge_liquidation_series(
                &self.series_data(series_ids[0]),
                &self.series_data(series_ids[1]),
                previous.style,
                options.style,
            );
            let primary_cols = PreparedColumns {
                times: merged.times.clone(),
                scalar: merged.primary,
            };
            let secondary_cols = PreparedColumns {
                times: merged.times,
                scalar: merged.secondary,
            };
            if set_series_data(self, series_ids[0], &primary_cols).is_err()
                || set_series_data(self, series_ids[1], &secondary_cols).is_err()
            {
                return false;
            }
        }
        let mut study_visible = true;
        let mut output_visibles = [true, true];
        for (index, slot) in output_visibles.iter_mut().enumerate() {
            if let Some(state) = self.external_study_outputs.get_mut(&(study_id, index)) {
                state.liquidation_options = options;
                if index == 0 {
                    study_visible = state.study_visible;
                }
                *slot = state.output_visible;
            }
        }
        self.apply_liquidation_presentation(series_ids, options, study_visible, output_visibles);
        true
    }

    /// Current presentation options of a live Liquidations study.
    #[must_use]
    pub fn liquidation_options(&self, study_id: u64) -> Option<LiquidationOptions> {
        self.external_study_outputs
            .get(&(study_id, 0))
            .filter(|state| state.liquidations && self.series_entry(state.series_id).is_some())
            .map(|state| state.liquidation_options)
    }

    /// Append or replace the newest bar of a Liquidations study, the streaming counterpart of
    /// [`Self::set_liquidations`]. The bar must not be older than the study's newest bar.
    pub fn update_liquidations(
        &mut self,
        study_id: u64,
        generation: u64,
        bar: LiquidationBar,
    ) -> Result<bool, ExternalStudyError> {
        let series_ids = self
            .liquidation_series(study_id)
            .ok_or(ExternalStudyError::InstallationRejected)?;
        if self
            .external_study_outputs
            .get(&(study_id, 0))
            .is_some_and(|state| state.generation >= generation)
        {
            return Ok(false);
        }
        let (raw_second, _) = validate_open_interest_timestamp(bar.timestamp_unix_nanos)?;
        let long_volume = open_interest_value(bar.long_volume)?;
        let short_volume = open_interest_value(bar.short_volume)?;
        // The sample sums into the primary bar that contains it; one outside the primary range
        // is dropped and changes nothing.
        let Some(second) = PrimaryBuckets::slot(self.primary_buckets().as_ref(), raw_second) else {
            return Ok(false);
        };
        let time = second as f64;
        let newest = series_ids
            .into_iter()
            .filter_map(|id| {
                self.data
                    .series_data(id)
                    .and_then(|(times, _)| times.last().copied())
            })
            .max();
        if newest.is_some_and(|newest| newest > second) {
            return Err(ExternalStudyError::NonIncreasingTimestamp);
        }
        let options = self.liquidation_options(study_id).unwrap_or_default();
        let previous_sum = self
            .external_study_outputs
            .get(&(study_id, 0))
            .and_then(|state| state.forming_sum);
        let forming = FormingSum::push(
            previous_sum,
            second,
            raw_second,
            [long_volume, short_volume],
        )?;
        let [long_total, short_total] = forming.total();
        let (primary, secondary) = encode_liquidation_pair(options.style, short_total, long_total);
        for (id, value) in series_ids.into_iter().zip([primary, secondary]) {
            if !self.update_series_bar(id, time, [value; 4]) {
                return Err(ExternalStudyError::InstallationRejected);
            }
        }
        for output_index in 0..LIQUIDATION_OUTPUTS.len() {
            if let Some(state) = self
                .external_study_outputs
                .get_mut(&(study_id, output_index))
            {
                state.generation = generation;
                state.forming_sum = Some(forming);
            }
        }
        Ok(true)
    }

    /// The primary and secondary histogram series ids of a live Liquidations study.
    #[must_use]
    pub fn liquidation_series(&self, study_id: u64) -> Option<[SeriesId; 2]> {
        let series = |output_index| {
            self.external_study_outputs
                .get(&(study_id, output_index))
                .filter(|state| state.liquidations)
                .map(|state| state.series_id)
                .filter(|&id| self.series_entry(id).is_some())
        };
        Some([series(0)?, series(1)?])
    }

    pub(crate) fn is_liquidation_study(&self, study_id: u64) -> bool {
        self.external_study_outputs
            .iter()
            .any(|(&(candidate, _), state)| candidate == study_id && state.liquidations)
    }

    /// Decode `(short_volume, long_volume)` for a live Liquidations study at `logical_index`
    /// (or at its newest non-whitespace bar when `logical_index` is `None`).
    pub(crate) fn liquidation_bar_values_at(
        &self,
        study_id: u64,
        logical_index: Option<i64>,
    ) -> Option<(f64, f64)> {
        let [s0, s1] = self.liquidation_series(study_id)?;
        let options = self.liquidation_options(study_id)?;
        let p0 = self.data.plot(s0);
        let p1 = self.data.plot(s1);
        let target_index = match logical_index {
            Some(index) => index,
            None => {
                let i0 = p0
                    .last_non_whitespace_row(aeris_charts_core::TimePointIndex::MAX)
                    .and_then(|row| p0.index_at(row));
                let i1 = p1
                    .last_non_whitespace_row(aeris_charts_core::TimePointIndex::MAX)
                    .and_then(|row| p1.index_at(row));
                match (i0, i1) {
                    (Some(a), Some(b)) => a.max(b),
                    (Some(a), None) => a,
                    (None, Some(b)) => b,
                    (None, None) => return None,
                }
            }
        };
        let r0 = p0
            .search(
                target_index,
                aeris_charts_core::model::plot_list::MismatchDirection::None,
            )
            .filter(|&row| !p0.is_whitespace_row(row));
        let r1 = p1
            .search(
                target_index,
                aeris_charts_core::model::plot_list::MismatchDirection::None,
            )
            .filter(|&row| !p1.is_whitespace_row(row));
        if r0.is_none() && r1.is_none() {
            return None;
        }
        let v0 = r0.map_or(f64::NAN, |row| {
            p0.value_at(
                row,
                aeris_charts_core::model::plot_list::PlotValueIndex::Close,
            )
        });
        let v1 = r1.map_or(f64::NAN, |row| {
            p1.value_at(
                row,
                aeris_charts_core::model::plot_list::PlotValueIndex::Close,
            )
        });
        Some(decode_liquidation_pair(options.style, v0, v1))
    }

    fn apply_liquidation_presentation(
        &mut self,
        series_ids: [SeriesId; 2],
        options: LiquidationOptions,
        study_visible: bool,
        output_visibles: [bool; 2],
    ) {
        if let Some(entry) = self.series_entry_mut(series_ids[0]) {
            match options.style {
                LiquidationStyle::Split | LiquidationStyle::Stacked => {
                    entry.delta_histogram = false;
                    entry.market_tone = Some(MarketTone::Up);
                    entry.line_color = options.short_color.map(|color| color.to_css());
                    entry.up_color = None;
                    entry.down_color = None;
                }
                LiquidationStyle::Net => {
                    entry.delta_histogram = true;
                    entry.market_tone = None;
                    entry.line_color = None;
                    entry.up_color = options.short_color.map(|color| color.to_css());
                    entry.down_color = options.long_color.map(|color| color.to_css());
                }
            }
        }
        if let Some(entry) = self.series_entry_mut(series_ids[1]) {
            entry.delta_histogram = false;
            entry.market_tone = Some(MarketTone::Down);
            entry.line_color = options.long_color.map(|color| color.to_css());
            entry.up_color = None;
            entry.down_color = None;
        }
        self.set_series_visible(series_ids[0], study_visible && output_visibles[0]);
        self.set_series_visible(
            series_ids[1],
            options.style != LiquidationStyle::Net && study_visible && output_visibles[1],
        );
        self.invalidate_frame_series(series_ids[0]);
        self.invalidate_frame_series(series_ids[1]);
    }

    fn install_new_liquidation_series(
        &mut self,
        study_id: u64,
        title: &str,
        columns: &PreparedColumns,
    ) -> Result<SeriesId, ExternalStudyError> {
        let chrome = self.indicator_chrome;
        let series_id = self.add_series(SeriesKind::Histogram);
        if let Err(error) = set_series_data(self, series_id, columns) {
            let _ = self.remove_series(series_id);
            return Err(error);
        }
        if let Some(series) = self.series_entry_mut(series_id) {
            series.title = title.to_owned();
            series.title_visible = chrome.name_labels_visible;
            series.last_value_visible = chrome.value_labels_visible;
            series.price_line_visible = chrome.price_lines_visible;
            series.price_format.kind = PriceFormatKind::Volume;
            series.price_format.precision = LIQUIDATION_PRECISION;
            series.price_format.formatter = None;
        }
        let pane_key = (study_id, 0);
        let mut created_pane = None;
        let pane_index = if let Some(index) = self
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
        };
        if !self.try_set_series_pane_and_scale(series_id, pane_index, None, "right") {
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

    fn install_new_open_interest_series(
        &mut self,
        study_id: u64,
        columns: &PreparedOhlcColumns,
        options: OpenInterestOptions,
    ) -> Result<SeriesId, ExternalStudyError> {
        let chrome = self.indicator_chrome;
        let series_id = self.add_series(options.style.series_kind());
        if self
            .set_series_data(
                series_id,
                &columns.times,
                &columns.open,
                &columns.high,
                &columns.low,
                &columns.close,
            )
            .is_err()
        {
            let _ = self.remove_series(series_id);
            return Err(ExternalStudyError::InstallationRejected);
        }
        let title = crate::text::legend::OPEN_INTEREST
            .text(self.language)
            .to_owned();
        if let Some(series) = self.series_entry_mut(series_id) {
            series.title = title;
            series.title_visible = chrome.name_labels_visible;
            series.last_value_visible = chrome.value_labels_visible;
            series.price_line_visible = chrome.price_lines_visible;
            series.line_color = options.line_color.map(|color| color.to_css());
            series.up_color = options.up_color.map(|color| color.to_css());
            series.down_color = options.down_color.map(|color| color.to_css());
            series.price_format.kind = PriceFormatKind::Volume;
            series.price_format.precision = OPEN_INTEREST_PRECISION;
            series.price_format.formatter = None;
        }
        let pane_key = (study_id, 0);
        let mut created_pane = None;
        let pane_index = if let Some(index) = self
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
        };
        if !self.try_set_series_pane_and_scale(series_id, pane_index, None, "right") {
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
        for (&(candidate, output_index), state) in &mut self.external_study_outputs {
            if candidate == study_id {
                changed |= state.study_visible != visible;
                state.study_visible = visible;
                let net_hidden_secondary = state.liquidations
                    && output_index == 1
                    && state.liquidation_options.style == LiquidationStyle::Net;
                painted.push((
                    state.series_id,
                    !net_hidden_secondary && visible && state.output_visible,
                ));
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
            .map(|(&(_, output_index), state)| {
                (
                    output_index,
                    state.series_id,
                    state.open_interest || state.liquidations,
                )
            })
            .collect::<Vec<_>>();
        for (output_index, series_id, is_specialized) in outputs {
            if let Some(series) = self.series_entry_mut(series_id) {
                series.line_color = (!is_specialized && series.market_tone.is_none())
                    .then(|| default_output_color(output_index));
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

fn options_volume_descriptor(
    language: crate::ChartLanguage,
    title: crate::text::Phrase,
) -> ExternalStudyOutputDescriptor<'static> {
    let title = title.text(language);
    ExternalStudyOutputDescriptor {
        title,
        legend_label: Some(title),
        plot: ExternalStudyPlotKind::Histogram,
        pane: ExternalStudyPaneTarget::Dedicated { group: 0 },
        scale: ExternalStudyScaleTarget::Primary,
        settings_available: false,
        threshold_region: None,
        point_style: ExternalStudyPointStyle::Uniform,
        input_requirements: ExternalStudyInputRequirements::NONE,
    }
}

/// A host options volume: `None` stays an empty bar; a value must be a finite, non-negative
/// count within the scalar range.
fn options_volume_value(value: Option<f64>) -> Result<Option<f64>, ExternalStudyError> {
    match value {
        Some(value) if !(value.is_finite() && (0.0..=MAX_SAFE_VALUE).contains(&value)) => {
            Err(ExternalStudyError::InvalidValue)
        }
        value => Ok(value),
    }
}

fn open_interest_value(value: f64) -> Result<f64, ExternalStudyError> {
    if value.is_finite() && (0.0..=MAX_SAFE_VALUE).contains(&value) {
        Ok(value)
    } else {
        Err(ExternalStudyError::InvalidValue)
    }
}

fn validate_open_interest_timestamp(
    timestamp_unix_nanos: i64,
) -> Result<(i64, f64), ExternalStudyError> {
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

/// The primary series' bar opens that host-fed market-data studies (Open Interest, Liquidations,
/// options volume) fold their samples into, so such a study can never add a slot to the primary
/// time axis. A sample belongs to the bar with `bar_open <= t < next_bar_open`; the newest bar
/// ends one median bar interval after its open. Samples outside the primary range are dropped.
struct PrimaryBuckets<'a> {
    opens: &'a [i64],
    end: Option<i64>,
}

impl PrimaryBuckets<'_> {
    fn bucket(&self, second: i64) -> Option<i64> {
        let index = self.opens.partition_point(|&open| open <= second);
        if index == 0 {
            return None;
        }
        if index == self.opens.len() && self.end.is_some_and(|end| second >= end) {
            return None;
        }
        Some(self.opens[index - 1])
    }

    /// The slot of `second`: its containing primary bar, or `second` itself when there are no
    /// primary bars to protect.
    fn slot(buckets: Option<&Self>, second: i64) -> Option<i64> {
        match buckets {
            Some(buckets) => buckets.bucket(second),
            None => Some(second),
        }
    }
}

/// Running sums of the newest bar of a summed study (Liquidations, options volume), so a
/// streaming sample either replaces the previous sample (same timestamp) or adds to the bar
/// (a later timestamp inside the same primary bar). `base` holds the samples before `last`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct FormingSum {
    slot: i64,
    last_raw: i64,
    base: [f64; 2],
    last: [f64; 2],
}

impl FormingSum {
    fn total(self) -> [f64; 2] {
        [
            nan_sum(self.base[0], self.last[0]),
            nan_sum(self.base[1], self.last[1]),
        ]
    }

    /// Fold one sample at `raw` (already mapped to `slot`) into the running bar, or start a new
    /// bar. Errors when `raw` goes backwards inside the bar.
    fn push(
        previous: Option<Self>,
        slot: i64,
        raw: i64,
        values: [f64; 2],
    ) -> Result<Self, ExternalStudyError> {
        match previous {
            Some(previous) if previous.slot == slot => match raw.cmp(&previous.last_raw) {
                std::cmp::Ordering::Equal => Ok(Self {
                    last: values,
                    ..previous
                }),
                std::cmp::Ordering::Greater => Ok(Self {
                    slot,
                    last_raw: raw,
                    base: previous.total(),
                    last: values,
                }),
                std::cmp::Ordering::Less => Err(ExternalStudyError::NonIncreasingTimestamp),
            },
            _ => Ok(Self {
                slot,
                last_raw: raw,
                base: [f64::NAN; 2],
                last: values,
            }),
        }
    }
}

/// Sum where NaN means "no value": NaN only when both sides are NaN.
fn nan_sum(a: f64, b: f64) -> f64 {
    match (a.is_nan(), b.is_nan()) {
        (true, _) => b,
        (false, true) => a,
        (false, false) => a + b,
    }
}

struct PreparedLiquidationColumns {
    times: Vec<f64>,
    primary: Vec<f64>,
    secondary: Vec<f64>,
}

fn encode_liquidation_pair(style: LiquidationStyle, short: f64, long: f64) -> (f64, f64) {
    match style {
        LiquidationStyle::Split => (
            if short > 0.0 { short } else { f64::NAN },
            if long > 0.0 { -long } else { f64::NAN },
        ),
        LiquidationStyle::Stacked => (
            if short > 0.0 { short + long } else { f64::NAN },
            if long > 0.0 { long } else { f64::NAN },
        ),
        LiquidationStyle::Net => (
            if short > 0.0 || long > 0.0 {
                short - long
            } else {
                f64::NAN
            },
            if long > 0.0 { long } else { f64::NAN },
        ),
    }
}

fn decode_liquidation_pair(style: LiquidationStyle, s0: f64, s1: f64) -> (f64, f64) {
    match style {
        LiquidationStyle::Split => (
            if s0.is_finite() { s0.max(0.0) } else { 0.0 },
            if s1.is_finite() { (-s1).max(0.0) } else { 0.0 },
        ),
        LiquidationStyle::Stacked => {
            let long = if s1.is_finite() { s1.max(0.0) } else { 0.0 };
            let short = if s0.is_finite() {
                (s0 - long).max(0.0)
            } else {
                0.0
            };
            (short, long)
        }
        LiquidationStyle::Net => {
            let long = if s1.is_finite() { s1.max(0.0) } else { 0.0 };
            let short = if s0.is_finite() {
                (s0 + long).max(0.0)
            } else {
                0.0
            };
            (short, long)
        }
    }
}

/// One summed bar: its primary bar open and the two totals.
type SummedRow = (i64, [f64; 2]);

/// Sum strictly increasing `(second, [a, b])` samples into the primary bars that contain them,
/// dropping samples outside the primary range. Returns one `(slot, totals)` row per bar plus the
/// running state of the newest bar for later streaming updates.
fn fold_sums(
    samples: impl IntoIterator<Item = (i64, [f64; 2])>,
    buckets: Option<&PrimaryBuckets<'_>>,
) -> Result<(Vec<SummedRow>, Option<FormingSum>), ExternalStudyError> {
    let samples = samples.into_iter();
    let mut rows: Vec<SummedRow> = Vec::with_capacity(samples.size_hint().0);
    let mut forming: Option<FormingSum> = None;
    for (second, values) in samples {
        let Some(slot) = PrimaryBuckets::slot(buckets, second) else {
            continue;
        };
        let next = FormingSum::push(forming, slot, second, values)?;
        match rows.last_mut() {
            Some(row) if row.0 == slot => row.1 = next.total(),
            _ => rows.push((slot, next.total())),
        }
        forming = Some(next);
    }
    Ok((rows, forming))
}

/// Validate Liquidations samples, sum them into the primary bars that contain them, and encode
/// the totals for `style`. Also returns the newest bar's running sums (`[long, short]`).
fn prepare_liquidation_columns(
    bars: &[LiquidationBar],
    style: LiquidationStyle,
    buckets: Option<&PrimaryBuckets<'_>>,
) -> Result<(PreparedLiquidationColumns, Option<FormingSum>), ExternalStudyError> {
    let mut samples = Vec::with_capacity(bars.len());
    let mut previous_second: Option<i64> = None;
    for bar in bars {
        let (second, _) = validate_open_interest_timestamp(bar.timestamp_unix_nanos)?;
        if previous_second.is_some_and(|prev| prev >= second) {
            return Err(ExternalStudyError::NonIncreasingTimestamp);
        }
        previous_second = Some(second);
        let long = open_interest_value(bar.long_volume)?;
        let short = open_interest_value(bar.short_volume)?;
        samples.push((second, [long, short]));
    }
    let (rows, forming) = fold_sums(samples, buckets)?;
    let mut times = Vec::with_capacity(rows.len());
    let mut primary = Vec::with_capacity(rows.len());
    let mut secondary = Vec::with_capacity(rows.len());
    for (slot, [long, short]) in rows {
        let (p, s) = encode_liquidation_pair(style, short, long);
        times.push(slot as f64);
        primary.push(p);
        secondary.push(s);
    }
    Ok((
        PreparedLiquidationColumns {
            times,
            primary,
            secondary,
        },
        forming,
    ))
}

fn merge_liquidation_series(
    primary_points: &[crate::SeriesDataPoint],
    secondary_points: &[crate::SeriesDataPoint],
    from_style: LiquidationStyle,
    to_style: LiquidationStyle,
) -> PreparedLiquidationColumns {
    let capacity = primary_points.len().max(secondary_points.len());
    let mut times = Vec::with_capacity(capacity);
    let mut primary = Vec::with_capacity(capacity);
    let mut secondary = Vec::with_capacity(capacity);
    let (mut i, mut j) = (0usize, 0usize);
    while i < primary_points.len() || j < secondary_points.len() {
        let (time, v0, v1) = match (primary_points.get(i), secondary_points.get(j)) {
            (Some(a), Some(b)) if a.time == b.time => {
                i += 1;
                j += 1;
                (a.time, a.close, b.close)
            }
            (Some(a), Some(b)) if a.time < b.time => {
                i += 1;
                (a.time, a.close, f64::NAN)
            }
            (Some(a), None) => {
                i += 1;
                (a.time, a.close, f64::NAN)
            }
            (_, Some(b)) => {
                j += 1;
                (b.time, f64::NAN, b.close)
            }
            (None, None) => break,
        };
        let (short, long) = decode_liquidation_pair(from_style, v0, v1);
        let (p, s) = encode_liquidation_pair(to_style, short, long);
        times.push(time as f64);
        primary.push(p);
        secondary.push(s);
    }
    PreparedLiquidationColumns {
        times,
        primary,
        secondary,
    }
}

/// Validate Open Interest samples and fold them into the primary bars that contain them: open
/// from the first sample (its own open, or the previous sample's close), max high, min low, last
/// close. Samples outside the primary range are dropped but still carry their close forward as
/// the next bar's continuous open.
fn prepare_open_interest_columns(
    bars: &[OpenInterestBar],
    buckets: Option<&PrimaryBuckets<'_>>,
    previous_forming_wick: Option<(i64, u64, u64)>,
) -> Result<PreparedOhlcColumns, ExternalStudyError> {
    let mut seconds = Vec::with_capacity(bars.len());
    let mut times = Vec::with_capacity(bars.len());
    let mut open = Vec::with_capacity(bars.len());
    let mut high: Vec<f64> = Vec::with_capacity(bars.len());
    let mut low: Vec<f64> = Vec::with_capacity(bars.len());
    let mut close = Vec::with_capacity(bars.len());
    let mut previous_second: Option<i64> = None;
    let mut previous_close: Option<f64> = None;

    for bar in bars {
        let (second, _) = validate_open_interest_timestamp(bar.timestamp_unix_nanos)?;
        if previous_second.is_some_and(|prev| prev >= second) {
            return Err(ExternalStudyError::NonIncreasingTimestamp);
        }
        previous_second = Some(second);
        let c = open_interest_value(bar.close)?;
        let o = match bar.open {
            Some(value) => open_interest_value(value)?,
            None => previous_close.unwrap_or(c),
        };
        let raw_h = match bar.high {
            Some(value) => open_interest_value(value)?,
            None => c,
        };
        let raw_l = match bar.low {
            Some(value) => open_interest_value(value)?,
            None => c,
        };
        let h = o.max(c).max(raw_h);
        let l = o.min(c).min(raw_l);
        previous_close = Some(c);
        let Some(slot) = PrimaryBuckets::slot(buckets, second) else {
            continue;
        };
        if seconds.last() == Some(&slot) {
            let last = seconds.len() - 1;
            high[last] = high[last].max(h);
            low[last] = low[last].min(l);
            close[last] = c;
            continue;
        }
        seconds.push(slot);
        times.push(slot as f64);
        open.push(o);
        high.push(h);
        low.push(l);
        close.push(c);
    }

    let forming_wick = if let Some(&last_sec) = seconds.last()
        && let (Some(last_high), Some(last_low)) = (high.last_mut(), low.last_mut())
    {
        if let Some((prev_sec, prev_high_bits, prev_low_bits)) = previous_forming_wick
            && prev_sec == last_sec
        {
            *last_high = last_high.max(f64::from_bits(prev_high_bits));
            *last_low = last_low.min(f64::from_bits(prev_low_bits));
        }
        Some((last_sec, last_high.to_bits(), last_low.to_bits()))
    } else {
        None
    };

    Ok(PreparedOhlcColumns {
        times,
        open,
        high,
        low,
        close,
        forming_wick,
    })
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
    fn options_volume_is_one_compact_pane_of_theme_signed_volume_columns() {
        use crate::{ChartTheme, FinancialLegendRequest};
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        let bars = [1.0, 2.0, 3.0];
        chart
            .set_series_data(0, &bars, &bars, &bars, &bars, &bars)
            .unwrap();
        chart.fit_content();
        let times = [1_000_000_000, 2_000_000_000, 3_000_000_000];
        assert_eq!(
            chart.set_options_volume(
                9,
                1,
                &times,
                &[Some(1500.0), Some(0.0), Some(30.0)],
                &[Some(1100.0), Some(20.0), Some(5.0)],
            ),
            Ok(true)
        );
        let [calls, puts] = chart.options_volume_series(9).unwrap();
        let closes = |chart: &ChartEngine, id| chart.data.series_data(id).unwrap().1[3].to_vec();
        assert_eq!(closes(&chart, calls), [1500.0, 0.0, 30.0]);
        assert_eq!(closes(&chart, puts), [-1100.0, -20.0, -5.0]);
        assert_eq!(chart.panes.len(), 2, "both outputs share one separate pane");
        assert_eq!(chart.panes[1].stretch_factor, chart.separate_pane_stretch());
        for (id, title) in [(calls, "Calls"), (puts, "Puts")] {
            let series = chart.series_entry(id).unwrap();
            assert_eq!(
                (series.kind, series.pane_index, series.title.as_str()),
                (SeriesKind::Histogram, 1, title)
            );
            assert_eq!(series.price_format.kind, PriceFormatKind::Volume);
        }

        let stroke = |chart: &ChartEngine, id| {
            crate::frame::series_stroke_color(
                chart.series_entry(id).unwrap(),
                chart.market_colors(),
                chart.surface_theme(),
            )
        };
        for theme in [ChartTheme::Dark, ChartTheme::Light] {
            chart.set_theme(theme);
            let market = chart.market_colors();
            assert_eq!(
                (stroke(&chart, calls), stroke(&chart, puts)),
                (market.up, market.down)
            );
        }
        let legend = chart.financial_legend(FinancialLegendRequest {
            logical_index: None,
            primary_title: "BTC",
            show_primary_ohlc: false,
            primary_values_series: None,
            leading_series: &[],
            trailing_series: &[],
        });
        let row = legend
            .iter()
            .find(|row| row.identity == crate::FinancialLegendIdentity::ExternalStudy(9))
            .unwrap();
        assert_eq!(
            row.title,
            crate::text::legend::OPTIONS_VOLUME.text(crate::ChartLanguage::English)
        );
        let market = chart.market_colors();
        assert_eq!(
            row.values
                .iter()
                .map(|value| value.color.clone())
                .collect::<Vec<_>>(),
            [Some(market.up.to_css()), Some(market.down.to_css())]
        );

        // A host style pins a color; the style reset hands the side's color back.
        let pinned = IndicatorOutputStyle {
            line_color: Some("#123456".into()),
            ..chart.external_study_output_style(9, 0).unwrap()
        };
        assert!(chart.set_external_study_output_style(9, 0, pinned));
        assert_eq!(stroke(&chart, calls), crate::Color::rgb(0x12, 0x34, 0x56));
        chart.reset_external_study_styles_to_defaults();
        assert_eq!(stroke(&chart, calls), chart.market_colors().up);

        assert_eq!(
            chart.update_options_volume(9, 2, 3_000_000_000, 40.0, 60.0),
            Ok(true)
        );
        // A new study bar needs its primary bar first: studies never add primary slots.
        assert!(chart.update_series_bar(0, 4.0, [4.0; 4]));
        assert_eq!(
            chart.update_options_volume(9, 3, 4_000_000_000, 7.0, 8.0),
            Ok(true)
        );
        assert_eq!(closes(&chart, calls), [1500.0, 0.0, 40.0, 7.0]);
        assert_eq!(closes(&chart, puts), [-1100.0, -20.0, -60.0, -8.0]);
        assert_eq!(
            chart.update_options_volume(9, 3, 5_000_000_000, 1.0, 1.0),
            Ok(false)
        );
        assert_eq!(
            chart.update_options_volume(9, 4, 2_000_000_000, 1.0, 1.0),
            Err(ExternalStudyError::NonIncreasingTimestamp)
        );
        assert_eq!(
            chart.update_options_volume(9, 4, 5_000_000_000, -1.0, 1.0),
            Err(ExternalStudyError::InvalidValue)
        );
        assert_eq!(
            chart.set_options_volume(9, 4, &times, &[Some(1.0); 3], &[Some(-1.0); 3]),
            Err(ExternalStudyError::InvalidValue)
        );
        assert_eq!(
            closes(&chart, calls).len(),
            4,
            "a rejected push changes nothing"
        );
        assert_eq!(
            chart.install_external_study_output(
                9,
                2,
                descriptor("Other", ExternalStudyPaneTarget::Price),
                9,
                &times,
                &[Some(1.0); 3]
            ),
            Err(ExternalStudyError::InstallationRejected)
        );
        chart
            .install_external_study_output(
                7,
                0,
                descriptor("Signal", ExternalStudyPaneTarget::Price),
                1,
                &times,
                &[Some(1.0); 3],
            )
            .unwrap();
        assert_eq!(
            chart.set_options_volume(7, 2, &times, &[Some(1.0); 3], &[Some(1.0); 3]),
            Err(ExternalStudyError::InstallationRejected),
            "another study's id is never taken over"
        );

        assert!(chart.remove_external_studies(&[9]));
        assert_eq!(chart.options_volume_series(9), None);
        assert_eq!(chart.panes.len(), 1, "removal releases the pane");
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

    #[test]
    fn dedicated_external_study_pane_matches_engine_study_pane_height() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        let times = [1_000_000_000, 2_000_000_000];
        let values = [Some(1.0), Some(2.0)];
        chart
            .set_series_data(
                0,
                &[1.0, 2.0],
                &[1.0, 2.0],
                &[1.0, 2.0],
                &[1.0, 2.0],
                &[1.0, 2.0],
            )
            .unwrap();
        chart.panes[0].stretch_factor = 2.0;
        let rsi = chart.add_rsi(0, 2).unwrap();
        let rsi_pane = chart.series_entry(rsi).unwrap().pane_index;
        assert_eq!(
            chart.install_external_study_output(
                5,
                0,
                descriptor("Signal", ExternalStudyPaneTarget::Dedicated { group: 0 }),
                1,
                &times,
                &values,
            ),
            Ok(true)
        );
        let external = chart.external_study_outputs()[0].series_id;
        let external_pane = chart.series_entry(external).unwrap().pane_index;
        assert_ne!(external_pane, rsi_pane);
        assert_eq!(
            chart.panes[rsi_pane].stretch_factor,
            2.0 * crate::SEPARATE_INDICATOR_PANE_STRETCH
        );
        assert_eq!(
            chart.panes[external_pane].stretch_factor,
            chart.panes[rsi_pane].stretch_factor
        );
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
    fn open_interest_is_one_candlestick_pane_with_continuous_ohlc_wicks_and_legend() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        // Primary series covers t = 2..=4; OI includes t = 1 so open[2] inherits close[1] while
        // leading t = 1 is trimmed to avoid prepending empty price whitespace.
        chart
            .set_series_data(
                0,
                &[2.0, 3.0, 4.0],
                &[100.0, 101.0, 102.0],
                &[103.0, 104.0, 105.0],
                &[99.0, 100.0, 101.0],
                &[101.0, 102.0, 103.0],
            )
            .unwrap();

        let bars = [
            OpenInterestBar {
                timestamp_unix_nanos: 1_000_000_000,
                open: None,
                high: Some(10_200.0),
                low: Some(9_800.0),
                close: 10_000.0,
            },
            OpenInterestBar {
                timestamp_unix_nanos: 2_000_000_000,
                open: None,
                high: Some(10_600.0),
                low: Some(9_950.0),
                close: 10_500.0,
            },
            OpenInterestBar {
                timestamp_unix_nanos: 3_000_000_000,
                open: None,
                high: Some(10_550.0),
                low: Some(10_100.0),
                close: 10_200.0,
            },
            OpenInterestBar {
                timestamp_unix_nanos: 4_000_000_000,
                open: None,
                high: Some(10_700.0),
                low: Some(10_150.0),
                close: 10_400.0,
            },
        ];

        assert_eq!(chart.set_open_interest(11, 1, &bars), Ok(true));
        let oi_id = chart
            .open_interest_series(11)
            .expect("open interest series");
        let entry = chart.series_entry(oi_id).expect("series entry");
        assert_eq!(entry.kind, SeriesKind::Line);
        assert_eq!(entry.price_format.kind, PriceFormatKind::Volume);
        assert_eq!(entry.pane_index, 1);
        assert_eq!(chart.panes.len(), 2);

        // Switch to Candles to verify OHLC derivation and candlestick legend readout.
        assert!(chart.set_open_interest_options(
            11,
            OpenInterestOptions {
                style: OpenInterestStyle::Candles,
                ..OpenInterestOptions::default()
            },
        ));
        assert_eq!(
            chart.series_entry(oi_id).unwrap().kind,
            SeriesKind::Candlestick
        );

        // Leading t=1 was trimmed, yet t=2 inherited open=10_000.0 from t=1's close.
        let points = chart.series_data(oi_id);
        assert_eq!(points.len(), 3);
        assert_eq!(points[0].time, 2);
        assert_eq!(points[0].open, 10_000.0);
        assert_eq!(points[0].high, 10_600.0);
        assert_eq!(points[0].low, 9_950.0);
        assert_eq!(points[0].close, 10_500.0);

        // Refreshing the forming bar (t=4) preserves earlier intra-bar high/low wicks.
        let mut refreshed = bars;
        refreshed[3].high = Some(10_450.0);
        refreshed[3].low = Some(10_350.0);
        refreshed[3].close = 10_420.0;
        assert_eq!(chart.set_open_interest(11, 2, &refreshed), Ok(true));
        let last = chart.series_data(oi_id).pop().unwrap();
        assert_eq!(last.open, 10_200.0);
        assert_eq!(last.high, 10_700.0);
        assert_eq!(last.low, 10_150.0);
        assert_eq!(last.close, 10_420.0);

        // Streaming update_open_interest expands the forming bar wick and opens new bars from prior close.
        assert_eq!(
            chart.update_open_interest(
                11,
                3,
                OpenInterestBar {
                    timestamp_unix_nanos: 4_000_000_000,
                    open: None,
                    high: Some(10_850.0),
                    low: None,
                    close: 10_600.0,
                }
            ),
            Ok(true)
        );
        let last = chart.series_data(oi_id).pop().unwrap();
        assert_eq!(last.high, 10_850.0);
        assert_eq!(last.low, 10_150.0);
        assert_eq!(last.close, 10_600.0);

        // A new study bar needs its primary bar first: studies never add primary slots.
        assert!(chart.update_series_bar(0, 5.0, [103.0, 104.0, 102.0, 103.5]));
        assert_eq!(
            chart.update_open_interest(
                11,
                4,
                OpenInterestBar {
                    timestamp_unix_nanos: 5_000_000_000,
                    open: None,
                    high: None,
                    low: None,
                    close: 10_300.0,
                }
            ),
            Ok(true)
        );
        let newest = chart.series_data(oi_id).pop().unwrap();
        assert_eq!(newest.open, 10_600.0);
        assert_eq!(newest.close, 10_300.0);

        // Financial legend exposes localized title + OHLC values tinted by candle direction.
        let legend = chart.financial_legend(crate::FinancialLegendRequest {
            logical_index: None,
            primary_title: "BTC",
            show_primary_ohlc: true,
            primary_values_series: None,
            leading_series: &[],
            trailing_series: &[],
        });
        let row = legend
            .iter()
            .find(|row| row.identity == crate::FinancialLegendIdentity::ExternalStudy(11))
            .expect("open interest legend row");
        assert_eq!(
            row.title,
            crate::text::legend::OPEN_INTEREST.text(crate::ChartLanguage::English)
        );
        assert_eq!(row.tone, crate::FinancialLegendTone::Bearish);
        assert_eq!(row.values.len(), 4);
        assert!(row.values[0].text.starts_with("O "));
        assert!(row.values[1].text.starts_with("H "));
        assert!(row.values[2].text.starts_with("L "));
        assert!(row.values[3].text.starts_with("C "));
        let expected_down = chart.market_colors().down.to_css();
        assert!(
            row.values
                .iter()
                .all(|v| v.color.as_deref() == Some(expected_down.as_str()))
        );

        // Language switch re-titles the engine-owned Open Interest series automatically.
        chart.set_language(crate::ChartLanguage::Japanese);
        assert_eq!(
            chart.series_entry(oi_id).unwrap().title,
            crate::text::legend::OPEN_INTEREST.text(crate::ChartLanguage::Japanese)
        );
        chart.set_language(crate::ChartLanguage::English);

        // Switching styles (Bars, Line, Area, Candles) and custom colors reconfigures in place.
        assert!(row.settings_available);
        for (style, expected_kind) in [
            (OpenInterestStyle::Bars, SeriesKind::Bar),
            (OpenInterestStyle::Line, SeriesKind::Line),
            (OpenInterestStyle::Area, SeriesKind::Area),
            (OpenInterestStyle::Candles, SeriesKind::Candlestick),
        ] {
            let options = OpenInterestOptions {
                style,
                line_color: Some(Color::rgb(0x29, 0x62, 0xFF)),
                up_color: Some(Color::rgb(0x00, 0xC8, 0x53)),
                down_color: Some(Color::rgb(0xFF, 0x17, 0x44)),
            };
            assert!(chart.set_open_interest_options(11, options));
            assert_eq!(chart.open_interest_series(11), Some(oi_id));
            assert_eq!(chart.series_entry(oi_id).unwrap().kind, expected_kind);
            assert_eq!(chart.open_interest_options(11), Some(options));
            let mode_legend = chart.financial_legend(crate::FinancialLegendRequest {
                logical_index: None,
                primary_title: "BTC",
                show_primary_ohlc: true,
                primary_values_series: None,
                leading_series: &[],
                trailing_series: &[],
            });
            let mode_row = mode_legend
                .iter()
                .find(|r| r.identity == crate::FinancialLegendIdentity::ExternalStudy(11))
                .expect("oi legend row");
            if matches!(style, OpenInterestStyle::Candles | OpenInterestStyle::Bars) {
                assert_eq!(mode_row.values.len(), 4);
            } else {
                assert_eq!(mode_row.values.len(), 1);
            }
        }

        // Stale generation, invalid values, and study-id hijacking are rejected cleanly.
        assert_eq!(chart.set_open_interest(11, 4, &bars), Ok(false));
        assert_eq!(
            chart.update_open_interest(
                11,
                5,
                OpenInterestBar {
                    timestamp_unix_nanos: 3_000_000_000,
                    open: None,
                    high: None,
                    low: None,
                    close: 10_000.0,
                }
            ),
            Err(ExternalStudyError::NonIncreasingTimestamp)
        );
        assert_eq!(
            chart.update_open_interest(
                11,
                5,
                OpenInterestBar {
                    timestamp_unix_nanos: 5_000_000_000,
                    open: None,
                    high: None,
                    low: None,
                    close: -5.0,
                }
            ),
            Err(ExternalStudyError::InvalidValue)
        );
        assert_eq!(
            chart.install_external_study_output(
                11,
                0,
                descriptor("Hijack", ExternalStudyPaneTarget::Price),
                9,
                &[1_000_000_000],
                &[Some(1.0)],
            ),
            Err(ExternalStudyError::InstallationRejected)
        );

        // Visibility and removal follow the external-study lifecycle and release the pane.
        assert!(chart.set_external_study_visible(11, false));
        assert_eq!(chart.series_visible(oi_id), Some(false));
        assert!(chart.remove_external_studies(&[11]));
        assert_eq!(chart.open_interest_series(11), None);
        assert_eq!(chart.panes.len(), 1);
    }

    #[test]
    fn liquidations_study_supports_styles_colors_updates_legend_and_lifecycle() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        chart
            .set_series_data(
                0,
                &[2.0, 3.0, 4.0],
                &[100.0, 101.0, 102.0],
                &[102.0, 103.0, 104.0],
                &[99.0, 100.0, 101.0],
                &[101.0, 102.0, 103.0],
            )
            .unwrap();

        let bars = [
            // Older than the primary series: trimmed automatically.
            LiquidationBar {
                timestamp_unix_nanos: 1_000_000_000,
                long_volume: 50_000.0,
                short_volume: 10_000.0,
            },
            LiquidationBar {
                timestamp_unix_nanos: 2_000_000_000,
                long_volume: 250_000.0,
                short_volume: 0.0,
            },
            LiquidationBar {
                timestamp_unix_nanos: 3_000_000_000,
                long_volume: 100_000.0,
                short_volume: 400_000.0,
            },
            LiquidationBar {
                timestamp_unix_nanos: 4_000_000_000,
                long_volume: 600_000.0,
                short_volume: 150_000.0,
            },
        ];

        assert_eq!(chart.set_liquidations(12, 1, &bars), Ok(true));
        let [s0, s1] = chart.liquidation_series(12).expect("liquidation series");
        assert_eq!(chart.panes.len(), 2);
        assert_eq!(chart.series_entry(s0).unwrap().kind, SeriesKind::Histogram);
        assert_eq!(chart.series_entry(s1).unwrap().kind, SeriesKind::Histogram);
        assert_eq!(
            chart.series_entry(s0).unwrap().pane_index,
            chart.series_entry(s1).unwrap().pane_index
        );
        assert_eq!(
            chart.series_entry(s0).unwrap().price_format.kind,
            PriceFormatKind::Volume
        );
        // Leading bar older than primary series was trimmed.
        assert_eq!(chart.series_data(s1).first().unwrap().time, 2);
        assert_eq!(chart.series_data(s1).first().unwrap().close, -250_000.0);

        // Live streaming bar update on newest timestamp.
        assert_eq!(
            chart.update_liquidations(
                12,
                2,
                LiquidationBar {
                    timestamp_unix_nanos: 4_000_000_000,
                    long_volume: 750_000.0,
                    short_volume: 200_000.0,
                }
            ),
            Ok(true)
        );
        assert_eq!(
            chart.liquidation_bar_values_at(12, None),
            Some((200_000.0, 750_000.0))
        );

        // Legend reports localized positive Short & Long values with settings enabled.
        let legend = chart.financial_legend(crate::FinancialLegendRequest {
            logical_index: None,
            primary_title: "BTC",
            show_primary_ohlc: true,
            primary_values_series: None,
            leading_series: &[],
            trailing_series: &[],
        });
        let row = legend
            .iter()
            .find(|r| r.identity == crate::FinancialLegendIdentity::ExternalStudy(12))
            .expect("liquidations legend row");
        assert_eq!(
            row.title,
            crate::text::legend::LIQUIDATIONS.text(crate::ChartLanguage::English)
        );
        assert!(row.settings_available);
        assert_eq!(row.values.len(), 2);
        assert!(row.values[0].text.starts_with("Short "));
        assert!(row.values[1].text.starts_with("Long "));
        assert!(!row.values[1].text.contains('-'));

        // Language switch re-titles the study outputs.
        chart.set_language(crate::ChartLanguage::German);
        assert_eq!(
            chart.series_entry(s0).unwrap().title,
            crate::text::legend::SHORTS.text(crate::ChartLanguage::German)
        );
        chart.set_language(crate::ChartLanguage::English);

        // Switching across Split, Stacked, and Net preserves exact decoded volumes in place.
        let custom_long = Color::rgb(0xFF, 0x33, 0x44);
        let custom_short = Color::rgb(0x00, 0xCC, 0x66);
        for style in [
            LiquidationStyle::Stacked,
            LiquidationStyle::Net,
            LiquidationStyle::Split,
        ] {
            let options = LiquidationOptions {
                style,
                long_color: Some(custom_long),
                short_color: Some(custom_short),
            };
            assert!(chart.set_liquidation_options(12, options));
            assert_eq!(chart.liquidation_options(12), Some(options));
            assert_eq!(
                chart.liquidation_bar_values_at(12, None),
                Some((200_000.0, 750_000.0))
            );
            assert_eq!(
                chart.series_visible(s1),
                Some(style != LiquidationStyle::Net)
            );
            let mode_legend = chart.financial_legend(crate::FinancialLegendRequest {
                logical_index: None,
                primary_title: "BTC",
                show_primary_ohlc: true,
                primary_values_series: None,
                leading_series: &[],
                trailing_series: &[],
            });
            let mode_row = mode_legend
                .iter()
                .find(|r| r.identity == crate::FinancialLegendIdentity::ExternalStudy(12))
                .expect("liquidations legend row");
            if style == LiquidationStyle::Net {
                assert_eq!(mode_row.values.len(), 1);
                assert!(mode_row.values[0].text.starts_with("Net "));
                assert_eq!(mode_row.values[0].color, Some(custom_long.to_css()));
            } else {
                assert_eq!(mode_row.values.len(), 2);
                assert_eq!(mode_row.values[0].color, Some(custom_short.to_css()));
                assert_eq!(mode_row.values[1].color, Some(custom_long.to_css()));
            }
        }

        // Visibility toggle in Net mode keeps the hidden helper series hidden.
        assert!(chart.set_liquidation_options(
            12,
            LiquidationOptions {
                style: LiquidationStyle::Net,
                long_color: None,
                short_color: None,
            }
        ));
        assert!(chart.set_external_study_visible(12, false));
        assert_eq!(chart.series_visible(s0), Some(false));
        assert_eq!(chart.series_visible(s1), Some(false));
        assert!(chart.set_external_study_visible(12, true));
        assert_eq!(chart.series_visible(s0), Some(true));
        assert_eq!(chart.series_visible(s1), Some(false));

        // Stale generation, negative volumes, and hijacking are rejected.
        assert_eq!(chart.set_liquidations(12, 2, &bars), Ok(false));
        assert_eq!(
            chart.update_liquidations(
                12,
                3,
                LiquidationBar {
                    timestamp_unix_nanos: 4_000_000_000,
                    long_volume: -1.0,
                    short_volume: 0.0,
                }
            ),
            Err(ExternalStudyError::InvalidValue)
        );
        assert_eq!(
            chart.install_external_study_output(
                12,
                0,
                descriptor("Hijack", ExternalStudyPaneTarget::Price),
                9,
                &[2_000_000_000],
                &[Some(1.0)],
            ),
            Err(ExternalStudyError::InstallationRejected)
        );

        assert!(chart.remove_external_studies(&[12]));
        assert_eq!(chart.liquidation_series(12), None);
        assert_eq!(chart.panes.len(), 1);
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

    const WEEK: i64 = 7 * 86_400;
    const MONDAY: i64 = 1_699_833_600; // 2023-11-13 00:00 UTC

    fn weekly_primary(chart: &mut ChartEngine, weeks: i64) -> Vec<i64> {
        let opens = (0..weeks)
            .map(|week| MONDAY + week * WEEK)
            .collect::<Vec<_>>();
        let times = opens.iter().map(|&open| open as f64).collect::<Vec<_>>();
        let values = vec![100.0; opens.len()];
        chart
            .set_series_data(0, &times, &values, &values, &values, &values)
            .unwrap();
        opens
    }

    #[test]
    fn daily_open_interest_folds_into_weekly_primary_bars_without_adding_slots() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        let opens = weekly_primary(&mut chart, 4);
        // Daily samples from one day before the first week to the end of the last week.
        let samples = (-1..28)
            .map(|day| OpenInterestBar {
                timestamp_unix_nanos: (MONDAY + day * 86_400) * NANOS_PER_SECOND,
                open: None,
                high: None,
                low: None,
                // A zig-zag so every week has a distinct high and low inside it.
                close: 1_000.0 + day as f64 + if day % 2 == 0 { 50.0 } else { -50.0 },
            })
            .collect::<Vec<_>>();
        assert_eq!(chart.set_open_interest(21, 1, &samples), Ok(true));
        assert_eq!(chart.data.merged_times(), opens.as_slice());

        let series = chart.open_interest_series(21).unwrap();
        let points = chart.series_data(series);
        assert_eq!(
            points.iter().map(|point| point.time).collect::<Vec<_>>(),
            opens
        );
        let close = |day: i64| 1_000.0 + day as f64 + if day % 2 == 0 { 50.0 } else { -50.0 };
        for (week, point) in points.iter().enumerate() {
            let days = (week as i64 * 7)..(week as i64 * 7 + 7);
            // The open continues from the previous sample's close (day -1 for the first week).
            assert_eq!(point.open, close(days.start - 1), "week {week} open");
            let closes = days.clone().map(close).collect::<Vec<_>>();
            let max = closes.iter().copied().fold(point.open, f64::max);
            let min = closes.iter().copied().fold(point.open, f64::min);
            assert_eq!((point.high, point.low), (max, min), "week {week} wicks");
            assert_eq!(point.close, close(days.end - 1), "week {week} close");
        }

        // A streamed daily sample inside the forming week folds into it and keeps its open.
        let forming = *points.last().unwrap();
        assert_eq!(
            chart.update_open_interest(
                21,
                2,
                OpenInterestBar {
                    timestamp_unix_nanos: (opens[3] + 6 * 86_400 + 3_600) * NANOS_PER_SECOND,
                    open: Some(1.0),
                    high: None,
                    low: None,
                    close: 5_000.0,
                },
            ),
            Ok(true)
        );
        let last = chart.series_data(series).pop().unwrap();
        assert_eq!(
            (last.time, last.open, last.high, last.close),
            (opens[3], forming.open, 5_000.0, 5_000.0)
        );
        // A sample past the newest primary bar is dropped rather than opening a slot.
        assert_eq!(
            chart.update_open_interest(
                21,
                3,
                OpenInterestBar {
                    timestamp_unix_nanos: (opens[3] + WEEK) * NANOS_PER_SECOND,
                    open: None,
                    high: None,
                    low: None,
                    close: 1.0,
                },
            ),
            Ok(false)
        );
        assert_eq!(chart.data.merged_times(), opens.as_slice());
    }

    #[test]
    fn liquidations_between_bar_opens_sum_into_the_containing_bar() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        let opens = weekly_primary(&mut chart, 3);
        let at = |second: i64, long_volume: f64, short_volume: f64| LiquidationBar {
            timestamp_unix_nanos: second * NANOS_PER_SECOND,
            long_volume,
            short_volume,
        };
        let bars = [
            at(MONDAY - 86_400, 99.0, 99.0), // before the primary range: dropped
            at(opens[0], 1.0, 2.0),
            at(opens[0] + 86_400, 3.0, 4.0),
            at(opens[1] - 1, 5.0, 6.0), // just before the next open: still week 0
            at(opens[1], 10.0, 20.0),
            at(opens[2] + 86_400, 7.0, 0.0),
            at(opens[2] + 2 * 86_400, 0.0, 8.0),
        ];
        assert_eq!(chart.set_liquidations(31, 1, &bars), Ok(true));
        assert_eq!(chart.data.merged_times(), opens.as_slice());
        let [shorts, longs] = chart.liquidation_series(31).unwrap();
        let closes = |chart: &ChartEngine, id| {
            chart
                .series_data(id)
                .iter()
                .map(|point| (point.time, point.close))
                .collect::<Vec<_>>()
        };
        // Split style: shorts rise above zero, longs fall below it.
        assert_eq!(
            closes(&chart, shorts),
            [(opens[0], 12.0), (opens[1], 20.0), (opens[2], 8.0)]
        );
        assert_eq!(
            closes(&chart, longs),
            [(opens[0], -9.0), (opens[1], -10.0), (opens[2], -7.0)]
        );

        // Streaming: restating the newest sample replaces it; a later sample adds to the bar.
        let update = |chart: &mut ChartEngine, generation, bar| {
            chart.update_liquidations(31, generation, bar)
        };
        assert_eq!(
            update(&mut chart, 2, at(opens[2] + 2 * 86_400, 1.0, 9.0)),
            Ok(true)
        );
        assert_eq!(closes(&chart, shorts).last(), Some(&(opens[2], 9.0)));
        assert_eq!(closes(&chart, longs).last(), Some(&(opens[2], -8.0)));
        assert_eq!(
            update(&mut chart, 3, at(opens[2] + 3 * 86_400, 2.0, 1.0)),
            Ok(true)
        );
        assert_eq!(closes(&chart, shorts).last(), Some(&(opens[2], 10.0)));
        assert_eq!(closes(&chart, longs).last(), Some(&(opens[2], -10.0)));
        assert_eq!(
            update(&mut chart, 4, at(opens[2] + 86_400, 1.0, 1.0)),
            Err(ExternalStudyError::NonIncreasingTimestamp),
            "a sample older than the bar's newest sample is rejected"
        );
        assert_eq!(chart.data.merged_times(), opens.as_slice());
    }

    #[test]
    fn samples_at_a_bar_open_and_just_before_the_next_open_share_one_bar() {
        let mut chart = ChartEngine::new(800.0, 500.0, 1.0);
        let opens = weekly_primary(&mut chart, 2);
        let times = [opens[0], opens[1] - 1].map(|second| second * NANOS_PER_SECOND);
        assert_eq!(
            chart.set_options_volume(41, 1, &times, &[Some(1.0), Some(2.0)], &[None, Some(3.0)]),
            Ok(true)
        );
        assert_eq!(chart.data.merged_times(), opens.as_slice());
        let [calls, puts] = chart.options_volume_series(41).unwrap();
        let rows = |id| {
            chart
                .series_data(id)
                .iter()
                .map(|point| (point.time, point.close))
                .collect::<Vec<_>>()
        };
        assert_eq!(rows(calls), [(opens[0], 3.0)]);
        assert_eq!(rows(puts), [(opens[0], -3.0)]);
    }
}
